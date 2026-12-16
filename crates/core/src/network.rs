//! 지금 연결된 네트워크를 알아보는 지문(기본 게이트웨이 IP + MAC)과, 그 지문으로 자동 연결 여부를 정하는 규칙.
//!
//! 명령(`route`, `arp`)을 실행하는 일은 앱이 맡고, 여기서는 출력 문자열만 해석한다.

use std::net::Ipv4Addr;

use serde::Serialize;
use thiserror::Error;

use crate::i18n::{L10n, Localize};
use crate::settings::{AutoConnectMode, TrustedNetwork};
use crate::state::State;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CurrentNetwork {
    pub gateway_ip: String,
    pub gateway_mac: String,
    pub interface: String,
}

impl CurrentNetwork {
    /// 같은 네트워크인지. 인터페이스 이름은 보지 않는다.
    pub fn same_network(&self, other: &CurrentNetwork) -> bool {
        self.gateway_ip == other.gateway_ip && self.gateway_mac == other.gateway_mac
    }

    pub fn is_trusted(&self, trusted: &[TrustedNetwork]) -> bool {
        trusted
            .iter()
            .any(|t| t.gateway_ip == self.gateway_ip && t.gateway_mac == self.gateway_mac)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultRoute {
    pub gateway: Ipv4Addr,
    pub interface: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NetworkError {
    #[error("기본 경로가 없습니다")]
    NoDefaultRoute,
    #[error("기본 경로에 IPv4 게이트웨이가 없습니다")]
    NoGateway,
    #[error("route 출력을 해석하지 못했습니다: {0}")]
    BadRoute(String),
    #[error("게이트웨이 {0}의 MAC 주소를 아직 알 수 없습니다")]
    MacUnknown(Ipv4Addr),
    #[error("arp 출력을 해석하지 못했습니다: {0}")]
    BadArp(String),
    #[error("{command}를 실행하지 못했습니다: {reason}")]
    Command { command: &'static str, reason: String },
}

impl NetworkError {
    /// 오류가 아니라 지금 쓸 수 있는 네트워크가 없다는 뜻이다(연결 직후나 VPN 등).
    pub fn is_unavailable(&self) -> bool {
        matches!(self, NetworkError::NoDefaultRoute | NetworkError::NoGateway | NetworkError::MacUnknown(_))
    }
}

impl Localize for NetworkError {
    fn localize(&self) -> L10n {
        match self {
            NetworkError::NoDefaultRoute => L10n::new(self.to_string(), "There is no default route"),
            NetworkError::NoGateway => L10n::new(self.to_string(), "The default route has no IPv4 gateway"),
            NetworkError::BadRoute(out) => L10n::new(
                self.to_string(),
                format!("Could not parse the output of route: {out}"),
            ),
            NetworkError::MacUnknown(ip) => L10n::new(
                self.to_string(),
                format!("The MAC address of gateway {ip} is not known yet"),
            ),
            NetworkError::BadArp(out) => L10n::new(
                self.to_string(),
                format!("Could not parse the output of arp: {out}"),
            ),
            NetworkError::Command { command, reason } => L10n::new(
                self.to_string(),
                format!("Could not run {command}: {reason}"),
            ),
        }
    }
}

/// `route -n get default`의 출력(표준 출력과 표준 오류를 이은 것)에서 게이트웨이와 인터페이스를 읽는다.
pub fn parse_default_route(output: &str) -> Result<DefaultRoute, NetworkError> {
    if output.contains("not in table") {
        return Err(NetworkError::NoDefaultRoute);
    }
    let field = |name: &str| {
        output.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == name).then(|| value.trim())
        })
    };
    let interface = field("interface").filter(|i| !i.is_empty());
    // VPN처럼 점대점 인터페이스의 기본 경로는 gateway 줄이 없거나 `link#N`/IPv6 주소다.
    match (field("gateway"), interface) {
        (Some(gateway), Some(interface)) => gateway
            .parse::<Ipv4Addr>()
            .map(|gateway| DefaultRoute { gateway, interface: interface.to_string() })
            .map_err(|_| NetworkError::NoGateway),
        (None, Some(_)) => Err(NetworkError::NoGateway),
        _ => Err(NetworkError::BadRoute(output.trim().chars().take(120).collect())),
    }
}

/// `a4:83:e7:1:2:3`처럼 자리 수가 들쭉날쭉한 MAC을 소문자 두 자리(`a4:83:e7:01:02:03`)로 맞춘다.
pub fn normalize_mac(mac: &str) -> Option<String> {
    let parts: Vec<&str> = mac.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    let mut out = Vec::with_capacity(6);
    for part in parts {
        if part.is_empty() || part.len() > 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        out.push(format!("{:0>2}", part.to_ascii_lowercase()));
    }
    Some(out.join(":"))
}

/// `arp -n <게이트웨이>`의 출력에서 MAC을 읽는다.
/// `? (192.168.0.1) at a4:83:e7:1:2:3 on en0 ifscope [ethernet]` 형식이다.
/// 인터페이스마다 한 줄씩 나올 수 있다. 유선과 Wi-Fi가 같은 게이트웨이 IP의 다른 망에 붙어 있으면
/// MAC이 다르므로, 기본 경로가 쓰는 인터페이스의 줄을 먼저 고른다.
pub fn parse_arp(output: &str, gateway: Ipv4Addr, interface: &str) -> Result<String, NetworkError> {
    let bad = || NetworkError::BadArp(output.trim().chars().take(120).collect());
    let marker = format!("({gateway}) at ");
    let on_interface = format!(" on {interface} ");
    let mut candidates = output.lines().filter(|l| l.contains(&marker));
    let line = output
        .lines()
        .find(|l| l.contains(&marker) && format!("{l} ").contains(&on_interface))
        .or_else(|| candidates.next());
    let Some(line) = line else {
        // `192.168.0.1 (192.168.0.1) -- no entry`
        return if output.contains("no entry") { Err(NetworkError::MacUnknown(gateway)) } else { Err(bad()) };
    };
    let rest = line.split_once(&marker).map(|(_, rest)| rest).ok_or_else(bad)?;
    let token = rest.split_whitespace().next().ok_or_else(bad)?;
    if token == "(incomplete)" {
        return Err(NetworkError::MacUnknown(gateway));
    }
    normalize_mac(token).ok_or_else(bad)
}

pub fn fingerprint(route: &DefaultRoute, mac: String) -> CurrentNetwork {
    CurrentNetwork {
        gateway_ip: route.gateway.to_string(),
        gateway_mac: mac,
        interface: route.interface.clone(),
    }
}

/// 연결을 누가 시작했는지. 자동 연결로 시작한 연결만 자동으로 끊는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starter {
    Auto,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAction {
    Connect,
    Disconnect,
    None,
}

pub struct DecideInput<'a> {
    pub mode: AutoConnectMode,
    pub trusted: &'a [TrustedNetwork],
    /// 지금 알 수 있는 네트워크. 기본 경로가 없으면 `None`이다.
    pub current: Option<&'a CurrentNetwork>,
    /// 직전에 확인한 네트워크. 앱을 시작하고 처음 확인하는 때만 `None`이다.
    pub previous: Option<&'a CurrentNetwork>,
    pub state: &'a State,
    /// 지금(또는 마지막) 연결을 시작한 쪽. 사용자가 끊으면 `None`이 된다.
    pub started_by: Option<Starter>,
}

/// 자동 연결로 할 일. 네트워크가 바뀐 순간(앱 시작 포함)에만 연결하거나 끊는다. 같은 네트워크에서는
/// 연결이 실패하거나 사용자가 취소하거나 직접 끊어도 다시 시도하지 않으므로, "직접 끊으면 네트워크가
/// 바뀔 때까지 자동 연결하지 않는다"는 규칙이 따로 상태를 두지 않아도 지켜진다.
pub fn decide(input: &DecideInput) -> AutoAction {
    let Some(current) = input.current else {
        return AutoAction::None;
    };
    let first = input.previous.is_none();
    let changed = input.previous.is_none_or(|p| !p.same_network(current));
    let trusted = current.is_trusted(input.trusted);
    let idle = matches!(input.state, State::Disconnected | State::Error { .. });
    match input.mode {
        AutoConnectMode::Off => AutoAction::None,
        AutoConnectMode::Launch => {
            if first && idle && !trusted {
                AutoAction::Connect
            } else {
                AutoAction::None
            }
        }
        AutoConnectMode::Network => {
            if !changed {
                return AutoAction::None;
            }
            if trusted {
                if input.state.is_active() && input.started_by == Some(Starter::Auto) {
                    AutoAction::Disconnect
                } else {
                    AutoAction::None
                }
            } else if idle {
                AutoAction::Connect
            } else {
                AutoAction::None
            }
        }
    }
}
