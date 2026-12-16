//! 원격 호스트의 라우팅 표(`ip -4 route` 또는 BSD `netstat -rn`)를 읽어 대역 후보로 바꾼다.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use ipnet::Ipv4Net;
use serde::Serialize;

/// Linux는 `ip`, BSD와 macOS는 `netstat`으로 읽는다. ssh는 명령을 원격 로그인 셸에 넘기므로,
/// fish처럼 `||`와 `2>/dev/null`을 다르게 읽는 셸에서도 같게 동작하도록 `sh -c`로 감싼다.
pub const REMOTE_ROUTES_COMMAND: &str =
    "sh -c 'ip -4 route show 2>/dev/null || netstat -rn -f inet 2>/dev/null || netstat -rn'";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteCandidate {
    pub cidr: String,
    /// 나가는 인터페이스(eth0, en0 등).
    pub dev: Option<String>,
    /// 게이트웨이를 거치면 그 주소. 직접 연결된 대역이면 None.
    pub via: Option<String>,
}

const SKIP_TYPES: &[&str] = &[
    "blackhole", "unreachable", "prohibit", "throw", "local", "broadcast", "multicast", "nat", "anycast",
];

/// 터널로 보낼 의미가 없는 대역: 기본 경로, 루프백, 링크 로컬, 멀티캐스트 이상, 호스트 경로.
fn useful(net: &Ipv4Net) -> bool {
    let first = net.network().octets()[0];
    net.prefix_len() > 0
        && net.prefix_len() < 32
        && first != 127
        && first < 224
        && !Ipv4Net::new(Ipv4Addr::new(169, 254, 0, 0), 16).unwrap().contains(net)
}

/// BSD 표기: `10.8/16`, `192.168.0`(옥텟 수로 길이 추정), `10.0.0.0/24`.
fn parse_bsd_dest(text: &str) -> Option<Ipv4Net> {
    let (addr, prefix) = match text.split_once('/') {
        Some((a, p)) => (a, Some(p.parse::<u8>().ok()?)),
        None => (text, None),
    };
    let parts: Vec<u8> = addr.split('.').map(|p| p.parse::<u8>().ok()).collect::<Option<_>>()?;
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    octets[..parts.len()].copy_from_slice(&parts);
    let prefix = prefix.unwrap_or(8 * parts.len() as u8);
    Ipv4Net::new(Ipv4Addr::from(octets), prefix).ok().map(|n| n.trunc())
}

fn parse_linux(tokens: &[&str]) -> Option<RouteCandidate> {
    let (first, rest) = tokens.split_first()?;
    let (dest, rest) = if *first == "unicast" { rest.split_first()? } else { (first, rest) };
    if *dest == "default" || SKIP_TYPES.contains(dest) {
        return None;
    }
    let net = dest
        .parse::<Ipv4Net>()
        .map(|n| n.trunc())
        .or_else(|_| dest.parse::<Ipv4Addr>().map(Ipv4Net::from))
        .ok()?;
    let after = |key: &str| rest.windows(2).find(|w| w[0] == key).map(|w| w[1].to_string());
    useful(&net).then(|| RouteCandidate {
        cidr: net.to_string(),
        dev: after("dev"),
        via: after("via"),
    })
}

fn parse_bsd(tokens: &[&str]) -> Option<RouteCandidate> {
    if tokens.len() < 4 || tokens[0] == "default" {
        return None;
    }
    let net = parse_bsd_dest(tokens[0])?;
    if tokens[2].contains('H') {
        return None;
    }
    let gateway = tokens[1];
    let via = (!gateway.starts_with("link#") && gateway.parse::<Ipv4Addr>().is_ok())
        .then(|| gateway.to_string());
    useful(&net).then(|| RouteCandidate {
        cidr: net.to_string(),
        dev: Some(tokens[3].to_string()),
        via,
    })
}

/// 두 형식을 줄마다 판별한다. 중복은 처음 것만 남기고 주소 순으로 정렬한다.
pub fn parse_routes(text: &str) -> Vec<RouteCandidate> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let linux = tokens.iter().any(|t| *t == "dev" || *t == "via" || *t == "scope");
        let candidate = if linux { parse_linux(&tokens) } else { parse_bsd(&tokens) };
        if let Some(c) = candidate {
            let net: Ipv4Net = c.cidr.parse().expect("위에서 만든 대역");
            out.entry((net.network(), net.prefix_len())).or_insert(c);
        }
    }
    out.into_values().collect()
}
