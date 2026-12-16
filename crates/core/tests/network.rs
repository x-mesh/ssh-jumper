use std::net::Ipv4Addr;

use ssh_jumper_core::i18n::{Lang, Localize};
use ssh_jumper_core::network::*;
use ssh_jumper_core::notice;
use ssh_jumper_core::settings::{AutoConnectMode, TrustedNetwork};
use ssh_jumper_core::state::State;

const ROUTE_OK: &str = "   route to: default
destination: default
       mask: default
    gateway: 192.168.0.1
  interface: en0
      flags: <UP,GATEWAY,DONE,STATIC,PRCLONING,GLOBAL>
 recvpipe  sendpipe  ssthresh  rtt,msec    rttvar  hopcount      mtu     expire
       0         0         0         0         0         0      1500         0
";

#[test]
fn route_output_gives_gateway_and_interface() {
    let route = parse_default_route(ROUTE_OK).unwrap();
    assert_eq!(route, DefaultRoute { gateway: Ipv4Addr::new(192, 168, 0, 1), interface: "en0".into() });
}

#[test]
fn route_without_default_route_is_reported() {
    let out = "route: writing to routing socket: not in table\n";
    assert_eq!(parse_default_route(out), Err(NetworkError::NoDefaultRoute));
    let with_header = format!("   route to: default\n{out}");
    assert_eq!(parse_default_route(&with_header), Err(NetworkError::NoDefaultRoute));
}

#[test]
fn route_without_ipv4_gateway_is_reported() {
    // 점대점 VPN 인터페이스의 기본 경로에는 gateway 줄이 없다.
    let vpn = "   route to: default\ndestination: default\n       mask: default\n  interface: utun3\n      flags: <UP,DONE,STATIC,GLOBAL>\n";
    assert_eq!(parse_default_route(vpn), Err(NetworkError::NoGateway));
    let link = ROUTE_OK.replace("192.168.0.1", "link#14");
    assert_eq!(parse_default_route(&link), Err(NetworkError::NoGateway));
    let v6 = ROUTE_OK.replace("192.168.0.1", "fe80::1%en0");
    assert_eq!(parse_default_route(&v6), Err(NetworkError::NoGateway));
}

#[test]
fn unrelated_route_output_is_a_parse_error() {
    for out in ["", "usage: route [-dnqtv] command [[modifiers] args]\n"] {
        assert!(matches!(parse_default_route(out), Err(NetworkError::BadRoute(_))), "{out:?}");
    }
}

#[test]
fn arp_mac_is_normalized_to_two_digit_lowercase() {
    let gw = Ipv4Addr::new(192, 168, 0, 1);
    let out = "? (192.168.0.1) at a4:83:e7:1:2:3 on en0 ifscope [ethernet]\n";
    assert_eq!(parse_arp(out, gw, "en0").unwrap(), "a4:83:e7:01:02:03");
    let upper = "? (192.168.0.1) at A4:83:E7:AB:CD:EF on en0 ifscope [ethernet]\n";
    assert_eq!(parse_arp(upper, gw, "en0").unwrap(), "a4:83:e7:ab:cd:ef");
}

#[test]
fn arp_incomplete_or_missing_entry_is_mac_unknown() {
    let gw = Ipv4Addr::new(192, 168, 0, 1);
    let incomplete = "? (192.168.0.1) at (incomplete) on en0 ifscope [ethernet]\n";
    assert_eq!(parse_arp(incomplete, gw, "en0"), Err(NetworkError::MacUnknown(gw)));
    let none = "192.168.0.1 (192.168.0.1) -- no entry\n";
    assert_eq!(parse_arp(none, gw, "en0"), Err(NetworkError::MacUnknown(gw)));
}

#[test]
fn arp_for_another_host_or_garbage_is_a_parse_error() {
    let gw = Ipv4Addr::new(192, 168, 0, 1);
    for out in [
        "? (192.168.0.9) at a4:83:e7:1:2:3 on en0 ifscope [ethernet]\n",
        "? (192.168.0.1) at zz:83:e7:1:2:3 on en0 ifscope [ethernet]\n",
        "? (192.168.0.1) at a4:83:e7:1:2 on en0 ifscope [ethernet]\n",
        "",
    ] {
        assert!(matches!(parse_arp(out, gw, "en0"), Err(NetworkError::BadArp(_))), "{out:?}");
    }
}

#[test]
fn mac_normalization_rejects_bad_shapes() {
    assert_eq!(normalize_mac("0:0:0:0:0:0").as_deref(), Some("00:00:00:00:00:00"));
    for bad in ["", "a4:83:e7:01:02", "a4:83:e7:01:02:03:04", "a4:83:e7:01:02:033", "a4:83:e7::02:03", "g4:83:e7:01:02:03", "a4-83-e7-01-02-03"] {
        assert_eq!(normalize_mac(bad), None, "{bad}");
    }
}

#[test]
fn errors_localize_to_english() {
    let e = NetworkError::MacUnknown(Ipv4Addr::new(10, 0, 0, 1));
    assert_eq!(e.localize().get(Lang::En), "The MAC address of gateway 10.0.0.1 is not known yet");
    assert!(e.localize().get(Lang::Ko).contains("MAC"));
}

fn net(ip: &str, mac: &str) -> CurrentNetwork {
    CurrentNetwork { gateway_ip: ip.into(), gateway_mac: mac.into(), interface: "en0".into() }
}

fn trusted(ip: &str, mac: &str) -> TrustedNetwork {
    TrustedNetwork { gateway_ip: ip.into(), gateway_mac: mac.into(), label: format!("{ip} ({})", &mac[..8]) }
}

struct Case {
    name: &'static str,
    mode: AutoConnectMode,
    /// 신뢰 목록에 있는 네트워크를 현재로 삼는다.
    current_trusted: bool,
    has_current: bool,
    previous: Previous,
    state: State,
    started_by: Option<Starter>,
    want: AutoAction,
}

#[derive(Clone, Copy)]
enum Previous {
    /// 앱을 시작하고 처음 확인한다.
    First,
    Same,
    /// 다른 신뢰하지 않는 네트워크.
    OtherUntrusted,
    /// 신뢰하는 네트워크.
    OtherTrusted,
}

fn err() -> State {
    State::Error { message: ssh_jumper_core::i18n::L10n::raw("x") }
}

#[test]
fn decision_table() {
    use AutoAction::{Connect, Disconnect, None as Nothing};
    use AutoConnectMode::{Launch, Network, Off};
    use Previous::*;
    use Starter::{Auto, Manual};
    let reconnecting = State::Reconnecting { attempt: 1, max: 3 };
    let blocked = State::Blocked { message: ssh_jumper_core::i18n::L10n::raw("x") };
    #[rustfmt::skip]
    let cases = [
        Case { name: "꺼짐", mode: Off, current_trusted: false, has_current: true, previous: First, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "기본 경로 없음(network)", mode: Network, current_trusted: false, has_current: false, previous: First, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "기본 경로 없음(launch)", mode: Launch, current_trusted: false, has_current: false, previous: First, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "launch: 시작, 신뢰 안 함", mode: Launch, current_trusted: false, has_current: true, previous: First, state: State::Disconnected, started_by: None, want: Connect },
        Case { name: "launch: 시작, 신뢰함", mode: Launch, current_trusted: true, has_current: true, previous: First, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "launch: 시작 때 이미 연결됨", mode: Launch, current_trusted: false, has_current: true, previous: First, state: State::Connected, started_by: Some(Manual), want: Nothing },
        Case { name: "launch: 시작 뒤 네트워크가 바뀜", mode: Launch, current_trusted: false, has_current: true, previous: OtherTrusted, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "launch: 신뢰 네트워크로 옮겨도 끊지 않음", mode: Launch, current_trusted: true, has_current: true, previous: OtherUntrusted, state: State::Connected, started_by: Some(Auto), want: Nothing },
        Case { name: "network: 시작, 신뢰 안 함", mode: Network, current_trusted: false, has_current: true, previous: First, state: State::Disconnected, started_by: None, want: Connect },
        Case { name: "network: 시작, 신뢰함", mode: Network, current_trusted: true, has_current: true, previous: First, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "network: 바뀜, 신뢰 안 함, 끊김", mode: Network, current_trusted: false, has_current: true, previous: OtherTrusted, state: State::Disconnected, started_by: None, want: Connect },
        Case { name: "network: 바뀜, 신뢰 안 함, 오류 상태", mode: Network, current_trusted: false, has_current: true, previous: OtherUntrusted, state: err(), started_by: Some(Auto), want: Connect },
        Case { name: "network: 같은 네트워크, 신뢰 안 함, 끊김(직접 끊었거나 실패)", mode: Network, current_trusted: false, has_current: true, previous: Same, state: State::Disconnected, started_by: None, want: Nothing },
        Case { name: "network: 바뀜, 신뢰 안 함, 이미 직접 연결됨", mode: Network, current_trusted: false, has_current: true, previous: OtherTrusted, state: State::Connected, started_by: Some(Manual), want: Nothing },
        Case { name: "network: 바뀜, 신뢰 안 함, 자동 연결 중", mode: Network, current_trusted: false, has_current: true, previous: OtherUntrusted, state: State::Connecting, started_by: Some(Auto), want: Nothing },
        Case { name: "network: 신뢰 네트워크로 바뀜, 자동 연결됨", mode: Network, current_trusted: true, has_current: true, previous: OtherUntrusted, state: State::Connected, started_by: Some(Auto), want: Disconnect },
        Case { name: "network: 신뢰 네트워크로 바뀜, 재연결 중(자동)", mode: Network, current_trusted: true, has_current: true, previous: OtherUntrusted, state: reconnecting, started_by: Some(Auto), want: Disconnect },
        Case { name: "network: 신뢰 네트워크로 바뀜, 차단 중(자동)", mode: Network, current_trusted: true, has_current: true, previous: OtherUntrusted, state: blocked, started_by: Some(Auto), want: Disconnect },
        Case { name: "network: 신뢰 네트워크로 바뀜, 직접 연결함", mode: Network, current_trusted: true, has_current: true, previous: OtherUntrusted, state: State::Connected, started_by: Some(Manual), want: Nothing },
        Case { name: "network: 신뢰 네트워크로 바뀜, 이미 끊김", mode: Network, current_trusted: true, has_current: true, previous: OtherUntrusted, state: State::Disconnected, started_by: Some(Auto), want: Nothing },
        Case { name: "network: 같은 신뢰 네트워크, 자동 연결됨", mode: Network, current_trusted: true, has_current: true, previous: Same, state: State::Connected, started_by: Some(Auto), want: Nothing },
    ];

    let list = [trusted("10.9.0.1", "aa:bb:cc:dd:ee:01")];
    let in_list = net("10.9.0.1", "aa:bb:cc:dd:ee:01");
    let outside = net("192.168.0.1", "a4:83:e7:01:02:03");
    for case in cases {
        let current = if case.current_trusted { &in_list } else { &outside };
        let previous = match case.previous {
            First => None,
            Same => Some(current),
            OtherUntrusted => Some(&net("172.16.0.1", "11:22:33:44:55:66")),
            OtherTrusted => Some(&in_list),
        };
        // 신뢰하는 현재 네트워크에서 `OtherTrusted`를 쓰면 같은 네트워크가 되므로 피한다.
        if case.current_trusted && matches!(case.previous, OtherTrusted) {
            panic!("{}: 사례가 잘못되었습니다", case.name);
        }
        let got = decide(&DecideInput {
            mode: case.mode,
            trusted: &list,
            current: case.has_current.then_some(current),
            previous,
            state: &case.state,
            started_by: case.started_by,
        });
        assert_eq!(got, case.want, "{}", case.name);
    }
}

#[test]
fn trust_needs_both_ip_and_mac_to_match() {
    let list = [trusted("10.9.0.1", "aa:bb:cc:dd:ee:01")];
    assert!(net("10.9.0.1", "aa:bb:cc:dd:ee:01").is_trusted(&list));
    assert!(!net("10.9.0.1", "aa:bb:cc:dd:ee:02").is_trusted(&list), "같은 IP의 다른 공유기");
    assert!(!net("10.9.0.2", "aa:bb:cc:dd:ee:01").is_trusted(&list));
}

#[test]
fn interface_change_alone_is_not_a_network_change() {
    let mut wifi = net("10.9.0.1", "aa:bb:cc:dd:ee:01");
    let wired = net("10.9.0.1", "aa:bb:cc:dd:ee:01");
    wifi.interface = "en1".into();
    assert!(wifi.same_network(&wired));
}

#[test]
fn auto_connect_notices() {
    let n = notice::auto_connect("jw", Lang::Ko);
    assert_eq!(n.title, "자동 연결: jw");
    assert_eq!(notice::auto_disconnect(Lang::Ko).title, "신뢰 네트워크라 연결을 끊었습니다");
    assert_eq!(notice::auto_connect("jw", Lang::En).title, "Auto-connect: jw");
}

#[test]
fn arp_prefers_the_default_route_interface() {
    let gw: std::net::Ipv4Addr = "192.168.1.1".parse().unwrap();
    let out = "\
? (192.168.1.1) at 11:22:33:44:55:66 on en1 ifscope [ethernet]
? (192.168.1.1) at a4:83:e7:1:2:3 on en0 ifscope [ethernet]
";
    assert_eq!(parse_arp(out, gw, "en0").unwrap(), "a4:83:e7:01:02:03");
    assert_eq!(parse_arp(out, gw, "en1").unwrap(), "11:22:33:44:55:66");
    // 기본 경로 인터페이스의 줄이 없으면 첫 줄을 쓴다.
    assert_eq!(parse_arp(out, gw, "en7").unwrap(), "11:22:33:44:55:66");
    // en1이 en10의 접두어로 잘못 맞지 않아야 한다.
    let ten = "? (192.168.1.1) at 11:22:33:44:55:66 on en10 ifscope [ethernet]\n? (192.168.1.1) at a4:83:e7:1:2:3 on en1 ifscope [ethernet]\n";
    assert_eq!(parse_arp(ten, gw, "en1").unwrap(), "a4:83:e7:01:02:03");
}
