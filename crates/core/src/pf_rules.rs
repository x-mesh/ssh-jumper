use std::fmt::Write;

use ipnet::Ipv4Net;

pub const ANCHOR: &str = "com.apple/ssh-jumper";

/// `cidrs`가 비어 있으면 빈 문자열을 돌려준다. 입력이 타입으로 제한되어 규칙 문자열을 주입할 수 없다.
/// `exclude`(ssh 첫 홉 주소와 사용자가 뺀 대역)는 route-to보다 먼저 통과시켜 터널로 가지 않게 한다.
pub fn render(cidrs: &[Ipv4Net], listen_port: u16, exclude: &[Ipv4Net]) -> String {
    if cidrs.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for cidr in cidrs {
        writeln!(
            out,
            "rdr pass on lo0 inet proto tcp from ! 127.0.0.1 to {cidr} -> 127.0.0.1 port {listen_port}"
        )
        .expect("String 쓰기는 실패하지 않는다");
    }
    out.push_str("pass out quick inet proto tcp to 127.0.0.0/8\n");
    for net in exclude {
        writeln!(out, "pass out quick inet proto tcp to {net}")
            .expect("String 쓰기는 실패하지 않는다");
    }
    for cidr in cidrs {
        writeln!(
            out,
            "pass out quick route-to lo0 inet proto tcp to {cidr} keep state"
        )
        .expect("String 쓰기는 실패하지 않는다");
    }
    out
}

// 인자 형태는 sshuttle 2.0.0 methods/pf.py(Darwin)와 같다.

pub fn load_args() -> Vec<String> {
    vec!["-a".into(), ANCHOR.into(), "-f".into(), "/dev/stdin".into()]
}

pub fn flush_args() -> Vec<String> {
    vec!["-a".into(), ANCHOR.into(), "-F".into(), "all".into()]
}

pub fn enable_args() -> Vec<String> {
    vec!["-E".into()]
}

pub fn release_args(token: u64) -> Vec<String> {
    vec!["-X".into(), token.to_string()]
}

pub fn lo_check_args() -> Vec<String> {
    ["-s", "Interfaces", "-i", "lo", "-v"]
        .map(String::from)
        .to_vec()
}

/// 규칙이 아직 동작하는지 볼 때 읽는 pf 상태. 인자는 고정 값뿐이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PfShow {
    Info,
    MainNat,
    MainRules,
    AnchorNat,
}

pub fn show_args(what: PfShow) -> Vec<String> {
    let args: &[&str] = match what {
        PfShow::Info => &["-s", "info"],
        PfShow::MainNat => &["-s", "nat"],
        PfShow::MainRules => &["-s", "rules"],
        PfShow::AnchorNat => &["-a", ANCHOR, "-s", "nat"],
    };
    args.iter().map(|a| a.to_string()).collect()
}

/// `pfctl -s info`의 `Status: Enabled …` 줄. 줄을 찾지 못하면 판단하지 않는다(`None`).
pub fn pf_enabled(info: &str) -> Option<bool> {
    info.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix("Status:")?.trim_start();
        if rest.starts_with("Enabled") {
            Some(true)
        } else if rest.starts_with("Disabled") {
            Some(false)
        } else {
            None
        }
    })
}

/// 메인 규칙의 `rdr-anchor`(nat)와 `anchor`(rules)가 우리 anchor까지 내려오는지 본다.
/// macOS 기본 `/etc/pf.conf`는 `com.apple/*`를 참조한다. 다른 프로그램이 메인 규칙을 통째로
/// 바꾸면 이 참조가 사라지고, 우리 anchor의 규칙은 남아 있어도 평가되지 않는다.
pub fn anchor_attached(main_nat: &str, main_rules: &str) -> bool {
    references(main_nat, "rdr-anchor") && references(main_rules, "anchor")
}

fn references(listing: &str, keyword: &str) -> bool {
    let parent = ANCHOR.rsplit_once('/').map(|(p, _)| p).unwrap_or(ANCHOR);
    let wildcard = format!("\"{parent}/*\"");
    let exact = format!("\"{ANCHOR}\"");
    listing.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some(keyword)
            && words.next().is_some_and(|name| name == wildcard || name == exact)
    })
}

/// 우리 anchor에 남은 리다이렉트 규칙 수. 대역 하나에 `rdr` 한 줄이다.
pub fn rdr_count(anchor_nat: &str) -> usize {
    anchor_nat
        .lines()
        .filter(|line| line.split_whitespace().next() == Some("rdr"))
        .count()
}

/// `pfctl -E`의 표준 오류에서 `Token : <숫자>`의 숫자를 뽑는다.
pub fn parse_token(stderr: &str) -> Option<u64> {
    stderr.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("Token")?.trim_start();
        let rest = rest.strip_prefix(':')?.trim();
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        rest.parse().ok()
    })
}

/// `pfctl -s Interfaces -i lo -v` 출력에 skip 플래그가 있는지 본다.
pub fn lo_is_skipped(output: &str) -> bool {
    output
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word == "skip")
}
