use ssh_jumper_core::profile::SshConfig;
use ssh_jumper_core::routes::{RouteCandidate, parse_routes};
use ssh_jumper_core::ssh_args::{build, remote_command_args};

fn c(cidr: &str, dev: Option<&str>, via: Option<&str>) -> RouteCandidate {
    RouteCandidate {
        cidr: cidr.into(),
        dev: dev.map(Into::into),
        via: via.map(Into::into),
    }
}

#[test]
fn parses_linux_ip_route() {
    let text = "\
default via 10.0.0.1 dev eth0 proto dhcp metric 100
10.0.0.0/24 dev eth0 proto kernel scope link src 10.0.0.5
10.20.0.0/16 via 10.0.0.1 dev eth0
172.17.0.0/16 dev docker0 proto kernel scope link src 172.17.0.1 linkdown
169.254.0.0/16 dev eth0 scope link metric 1000
10.9.9.9 via 10.0.0.1 dev eth0
blackhole 10.99.0.0/16
unicast 192.168.50.0/24 via 10.0.0.1 dev eth1
";
    assert_eq!(
        parse_routes(text),
        vec![
            c("10.0.0.0/24", Some("eth0"), None),
            c("10.20.0.0/16", Some("eth0"), Some("10.0.0.1")),
            c("172.17.0.0/16", Some("docker0"), None),
            c("192.168.50.0/24", Some("eth1"), Some("10.0.0.1")),
        ]
    );
}

#[test]
fn parses_bsd_netstat() {
    let text = "\
Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            192.168.0.1        UGScg                 en0
127                127.0.0.1          UCS                   lo0
169.254            link#11            UCS                   en0      !
192.168.0          link#11            UCS                   en0      !
192.168.0.1/32     link#11            UCS                   en0      !
192.168.0.7        a4:83:e7:1:2:3     UHLWIi                en0   1180
10.8/16            192.168.0.254      UGSc                  en0
224.0.0/4          link#11            UmCS                  en0      !
";
    assert_eq!(
        parse_routes(text),
        vec![
            c("10.8.0.0/16", Some("en0"), Some("192.168.0.254")),
            c("192.168.0.0/24", Some("en0"), None),
        ]
    );
}

#[test]
fn empty_or_garbage_gives_nothing() {
    assert!(parse_routes("").is_empty());
    assert!(parse_routes("bash: ip: command not found\nsh: netstat: not found\n").is_empty());
}

fn ssh() -> SshConfig {
    SshConfig {
        host: "jw".into(),
        user: "me".into(),
        port: 2222,
        identity_file: None,
        jump: vec!["bastion".into()],
        config_file: None,
    }
}

#[test]
fn remote_command_shares_connection_options_without_tunnel() {
    let args = remote_command_args(&ssh(), "uname").unwrap();
    assert!(!args.iter().any(|a| a == "-N" || a == "-D"));
    assert_eq!(&args[args.len() - 3..], ["--", "jw", "uname"]);
    for opt in ["BatchMode=yes", "ConnectTimeout=10"] {
        assert!(args.iter().any(|a| a == opt), "{opt}");
    }
    assert!(args.windows(2).any(|w| w == ["-J", "bastion"]));
    let tunnel = build(&ssh(), &[], 1).unwrap();
    assert_eq!(tunnel[0], "-N");
    let mut bad = ssh();
    bad.host = "-oProxyCommand=x".into();
    assert!(remote_command_args(&bad, "uname").is_err());
}

#[test]
fn remote_command_runs_under_sh_regardless_of_login_shell() {
    use ssh_jumper_core::routes::REMOTE_ROUTES_COMMAND;
    let inner = REMOTE_ROUTES_COMMAND
        .strip_prefix("sh -c '")
        .and_then(|c| c.strip_suffix('\''))
        .expect("sh -c '...' 형태여야 합니다");
    assert!(!inner.contains('\''), "안쪽 명령에 작은따옴표가 있으면 감싸기가 깨집니다");
    assert!(inner.contains("ip -4 route") && inner.contains("netstat -rn"));
}
