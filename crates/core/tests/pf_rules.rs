use ipnet::Ipv4Net;
use ssh_jumper_core::pf_rules::*;

fn net(s: &str) -> Ipv4Net {
    s.parse().unwrap()
}

#[test]
fn renders_in_order() {
    let rules = render(
        &[net("10.0.0.0/8"), net("172.16.0.0/12")],
        12300,
        &[net("203.0.113.5/32"), net("10.0.5.0/24")],
    );
    let expected = "\
rdr pass on lo0 inet proto tcp from ! 127.0.0.1 to 10.0.0.0/8 -> 127.0.0.1 port 12300
rdr pass on lo0 inet proto tcp from ! 127.0.0.1 to 172.16.0.0/12 -> 127.0.0.1 port 12300
pass out quick inet proto tcp to 127.0.0.0/8
pass out quick inet proto tcp to 203.0.113.5/32
pass out quick inet proto tcp to 10.0.5.0/24
pass out quick route-to lo0 inet proto tcp to 10.0.0.0/8 keep state
pass out quick route-to lo0 inet proto tcp to 172.16.0.0/12 keep state
";
    assert_eq!(rules, expected);
}

#[test]
fn no_cidrs_renders_empty() {
    assert_eq!(render(&[], 12300, &[net("1.2.3.4/32")]), "");
}

#[test]
fn no_exclude_keeps_loopback_line() {
    let rules = render(&[net("10.0.0.0/8")], 2000, &[]);
    assert_eq!(rules.lines().count(), 3);
    assert!(rules.contains("pass out quick inet proto tcp to 127.0.0.0/8\n"));
}

#[test]
fn pfctl_args() {
    assert_eq!(ANCHOR, "com.apple/ssh-jumper");
    assert_eq!(
        load_args(),
        ["-a", "com.apple/ssh-jumper", "-f", "/dev/stdin"]
    );
    assert_eq!(flush_args(), ["-a", "com.apple/ssh-jumper", "-F", "all"]);
    assert_eq!(enable_args(), ["-E"]);
    assert_eq!(release_args(1234), ["-X", "1234"]);
    assert_eq!(lo_check_args(), ["-s", "Interfaces", "-i", "lo", "-v"]);
}

#[test]
fn parses_token() {
    let stderr = "No ALTQ support in kernel\nALTQ related functions disabled\npf enabled\nToken : 8362849302\n";
    assert_eq!(parse_token(stderr), Some(8362849302));
    assert_eq!(parse_token("pf already enabled\n"), None);
    assert_eq!(parse_token("Token : abc\n"), None);
    assert_eq!(parse_token("Token : \n"), None);
}

#[test]
fn detects_lo_skip() {
    assert!(lo_is_skipped("lo0:\n\tCleared:     2\n\tFlags: skip\n"));
    assert!(lo_is_skipped("lo0 (skip)\n"));
    assert!(!lo_is_skipped("lo0:\n\tCleared:     2\n"));
    assert!(!lo_is_skipped("lo0 skipper\n"));
}
