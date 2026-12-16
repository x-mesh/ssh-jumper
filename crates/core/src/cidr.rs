use std::collections::HashSet;
use std::net::Ipv4Addr;

use ipnet::Ipv4Net;
use thiserror::Error;

use crate::i18n::{L10n, Localize};

pub const MAX_CIDRS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CidrError {
    #[error("빈 문자열입니다")]
    Empty,
    #[error("공백이나 제어 문자가 있습니다: {0:?}")]
    Whitespace(String),
    #[error("IPv6 대역은 지원하지 않습니다: {0}")]
    Ipv6(String),
    #[error("접두사(/n)가 없습니다: {0}")]
    MissingPrefix(String),
    #[error("IPv4 주소 형식이 아닙니다: {0}")]
    InvalidAddress(String),
    #[error("접두사 길이가 올바르지 않습니다(0~32): {0}")]
    InvalidPrefix(String),
    #[error("루프백 대역(127.0.0.0/8)은 사용할 수 없습니다: {0}")]
    Loopback(String),
    #[error("중복된 대역입니다: {0}")]
    Duplicate(Ipv4Net),
    #[error("대역은 프로필당 {MAX_CIDRS}개까지입니다: {0}개")]
    TooMany(usize),
}

impl Localize for CidrError {
    fn localize(&self) -> L10n {
        match self {
            CidrError::Empty => L10n::new("빈 문자열입니다", "The value is empty"),
            CidrError::Whitespace(v) => L10n::new(
                format!("공백이나 제어 문자가 있습니다: {v:?}"),
                format!("Contains whitespace or control characters: {v:?}"),
            ),
            CidrError::Ipv6(v) => L10n::new(
                format!("IPv6 대역은 지원하지 않습니다: {v}"),
                format!("IPv6 ranges are not supported: {v}"),
            ),
            CidrError::MissingPrefix(v) => L10n::new(
                format!("접두사(/n)가 없습니다: {v}"),
                format!("The prefix (/n) is missing: {v}"),
            ),
            CidrError::InvalidAddress(v) => L10n::new(
                format!("IPv4 주소 형식이 아닙니다: {v}"),
                format!("Not a valid IPv4 address: {v}"),
            ),
            CidrError::InvalidPrefix(v) => L10n::new(
                format!("접두사 길이가 올바르지 않습니다(0~32): {v}"),
                format!("Invalid prefix length (0-32): {v}"),
            ),
            CidrError::Loopback(v) => L10n::new(
                format!("루프백 대역(127.0.0.0/8)은 사용할 수 없습니다: {v}"),
                format!("Loopback ranges (127.0.0.0/8) cannot be used: {v}"),
            ),
            CidrError::Duplicate(net) => L10n::new(
                format!("중복된 대역입니다: {net}"),
                format!("Duplicate range: {net}"),
            ),
            CidrError::TooMany(n) => L10n::new(
                format!("대역은 프로필당 {MAX_CIDRS}개까지입니다: {n}개"),
                format!("A profile can have at most {MAX_CIDRS} ranges: got {n}"),
            ),
        }
    }
}

pub fn parse(input: &str) -> Result<Ipv4Net, CidrError> {
    if input.is_empty() {
        return Err(CidrError::Empty);
    }
    if input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(CidrError::Whitespace(input.to_string()));
    }
    if input.contains(':') {
        return Err(CidrError::Ipv6(input.to_string()));
    }
    let (addr, prefix) = input
        .split_once('/')
        .ok_or_else(|| CidrError::MissingPrefix(input.to_string()))?;
    let addr: Ipv4Addr = addr
        .parse()
        .map_err(|_| CidrError::InvalidAddress(input.to_string()))?;
    if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CidrError::InvalidPrefix(input.to_string()));
    }
    let prefix: u8 = prefix
        .parse()
        .map_err(|_| CidrError::InvalidPrefix(input.to_string()))?;
    let net = Ipv4Net::new(addr, prefix)
        .map_err(|_| CidrError::InvalidPrefix(input.to_string()))?
        .trunc();
    let loopback = Ipv4Net::new(Ipv4Addr::new(127, 0, 0, 0), 8).expect("valid prefix");
    if loopback.contains(&net) {
        return Err(CidrError::Loopback(input.to_string()));
    }
    Ok(net)
}

/// `outer`가 `inner`를 완전히 포함하는 쌍.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlap {
    pub outer: Ipv4Net,
    pub inner: Ipv4Net,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedSet {
    pub nets: Vec<Ipv4Net>,
    pub warnings: Vec<Overlap>,
}

pub fn validate_set<S: AsRef<str>>(inputs: &[S]) -> Result<ValidatedSet, CidrError> {
    if inputs.len() > MAX_CIDRS {
        return Err(CidrError::TooMany(inputs.len()));
    }
    let mut nets = Vec::with_capacity(inputs.len());
    let mut seen = HashSet::new();
    for input in inputs {
        let net = parse(input.as_ref())?;
        if !seen.insert(net) {
            return Err(CidrError::Duplicate(net));
        }
        nets.push(net);
    }
    let mut warnings = Vec::new();
    for (i, a) in nets.iter().enumerate() {
        for b in &nets[i + 1..] {
            if a.contains(b) {
                warnings.push(Overlap {
                    outer: *a,
                    inner: *b,
                });
            } else if b.contains(a) {
                warnings.push(Overlap {
                    outer: *b,
                    inner: *a,
                });
            }
        }
    }
    Ok(ValidatedSet { nets, warnings })
}
