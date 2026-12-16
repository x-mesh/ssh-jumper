//! 도메인별 DNS(split DNS). `/etc/resolver/<도메인>` 파일의 내용과 검증, 릴레이가 쓰는 DNS 메시지 처리.
//!
//! 헬퍼는 요청에서 받은 도메인으로 파일 경로를 만들므로 [`validate_domain`]을 통과한 문자열만 쓴다.

use std::net::{Ipv4Addr, SocketAddrV4};

use thiserror::Error;

use crate::i18n::{L10n, Localize};

pub const MAX_DOMAINS: usize = 16;
pub const DEFAULT_DNS_PORT: u16 = 53;
pub const RESOLVER_MARKER: &str = "# managed by ssh-jumper; removed on disconnect";
/// EDNS0를 쓰지 않는 클라이언트의 UDP 응답 한도이자 허용하는 최솟값.
pub const MIN_UDP_PAYLOAD: usize = 512;
pub const MAX_UDP_PAYLOAD: usize = 4096;

const MAX_NAME_LEN: usize = 253;
const MAX_LABEL_LEN: usize = 63;
const HEADER_LEN: usize = 12;
const TYPE_OPT: u16 = 41;
const TYPE_A: u16 = 1;
const CLASS_IN: u16 = 1;
const MASK_RCODE: u16 = 0x000F;
/// 압축 포인터를 따라가는 횟수의 상한. 순환하는 포인터에서 멈추게 한다.
const MAX_POINTER_HOPS: usize = 16;
const FLAG_QR: u16 = 0x8000;
const FLAG_TC: u16 = 0x0200;
const FLAG_RD: u16 = 0x0100;
const MASK_OPCODE: u16 = 0x7800;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DnsError {
    #[error("도메인이 비어 있습니다")]
    EmptyDomain,
    #[error("도메인이 {MAX_NAME_LEN}자를 넘습니다: {0}자")]
    DomainTooLong(usize),
    #[error("도메인에 빈 레이블이 있습니다: {0}")]
    EmptyLabel(String),
    #[error("도메인의 레이블이 {MAX_LABEL_LEN}자를 넘습니다: {0}")]
    LabelTooLong(String),
    #[error("도메인에는 영문 소문자, 숫자, 하이픈만 쓸 수 있습니다: {0}")]
    InvalidChar(String),
    #[error("도메인의 레이블은 하이픈으로 시작하거나 끝날 수 없습니다: {0}")]
    HyphenEdge(String),
    #[error("mDNS가 쓰는 .local 도메인은 지정할 수 없습니다: {0}")]
    LocalDomain(String),
    #[error("DNS 서버 주소가 올바르지 않습니다(IPv4 또는 IPv4:포트): {0}")]
    InvalidServer(String),
    #[error("DNS 서버 포트는 0일 수 없습니다")]
    ZeroServerPort,
}

impl Localize for DnsError {
    fn localize(&self) -> L10n {
        match self {
            DnsError::EmptyDomain => L10n::new(self.to_string(), "The domain is empty"),
            DnsError::DomainTooLong(n) => L10n::new(
                self.to_string(),
                format!("The domain is longer than {MAX_NAME_LEN} characters: {n}"),
            ),
            DnsError::EmptyLabel(d) => L10n::new(
                self.to_string(),
                format!("The domain has an empty label: {d}"),
            ),
            DnsError::LabelTooLong(d) => L10n::new(
                self.to_string(),
                format!("A label in the domain is longer than {MAX_LABEL_LEN} characters: {d}"),
            ),
            DnsError::InvalidChar(d) => L10n::new(
                self.to_string(),
                format!("A domain can use only lowercase letters, digits and hyphens: {d}"),
            ),
            DnsError::HyphenEdge(d) => L10n::new(
                self.to_string(),
                format!("A label in the domain cannot start or end with a hyphen: {d}"),
            ),
            DnsError::LocalDomain(d) => L10n::new(
                self.to_string(),
                format!("The .local domain is used by mDNS and cannot be set: {d}"),
            ),
            DnsError::InvalidServer(s) => L10n::new(
                self.to_string(),
                format!("Invalid DNS server address (use IPv4 or IPv4:port): {s}"),
            ),
            DnsError::ZeroServerPort => L10n::new(self.to_string(), "The DNS server port cannot be 0"),
        }
    }
}

/// 소문자로 바꾼 도메인을 돌려준다. 끝의 점(`a.com.`)은 빈 레이블이라 거부한다.
pub fn validate_domain(text: &str) -> Result<String, DnsError> {
    if text.is_empty() {
        return Err(DnsError::EmptyDomain);
    }
    let name = text.to_ascii_lowercase();
    if name.len() > MAX_NAME_LEN {
        return Err(DnsError::DomainTooLong(name.len()));
    }
    for label in name.split('.') {
        if label.is_empty() {
            return Err(DnsError::EmptyLabel(name.clone()));
        }
        if label.len() > MAX_LABEL_LEN {
            return Err(DnsError::LabelTooLong(name.clone()));
        }
        if !label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err(DnsError::InvalidChar(name.clone()));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(DnsError::HyphenEdge(name.clone()));
        }
    }
    if name == "local" || name.ends_with(".local") {
        return Err(DnsError::LocalDomain(name));
    }
    Ok(name)
}

/// `10.0.0.2` 또는 `10.0.0.2:5353`. 포트를 생략하면 53이다.
pub fn parse_server(text: &str) -> Result<SocketAddrV4, DnsError> {
    let invalid = || DnsError::InvalidServer(text.to_string());
    let (host, port) = match text.split_once(':') {
        Some((host, port)) => {
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            (host, port.parse::<u16>().map_err(|_| invalid())?)
        }
        None => (text, DEFAULT_DNS_PORT),
    };
    let ip = host.parse::<Ipv4Addr>().map_err(|_| invalid())?;
    if port == 0 {
        return Err(DnsError::ZeroServerPort);
    }
    Ok(SocketAddrV4::new(ip, port))
}

/// `/etc/resolver/<도메인>` 파일의 전체 내용. 헬퍼는 이 함수가 만든 내용만 쓴다.
pub fn resolver_contents(port: u16) -> String {
    format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\nport {port}\n")
}

/// 첫 줄이 표식이면 이 앱이 만든 파일이다.
pub fn is_managed(contents: &str) -> bool {
    contents.lines().next() == Some(RESOLVER_MARKER)
}

fn be16(msg: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*msg.get(pos)?, *msg.get(pos + 1)?]))
}

/// 이름 필드 다음 위치. 압축 포인터는 따라가지 않고 두 바이트로 센다.
fn skip_name(msg: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *msg.get(pos)?;
        match len & 0xC0 {
            0 if len == 0 => return Some(pos + 1),
            0 => pos += 1 + usize::from(len),
            0xC0 => {
                msg.get(pos + 1)?;
                return Some(pos + 2);
            }
            _ => return None,
        }
    }
}

/// 첫 질문 항목이 끝나는 위치. 질문이 없으면 헤더 끝이다.
fn question_end(msg: &[u8]) -> Option<usize> {
    if msg.len() < HEADER_LEN {
        return None;
    }
    if be16(msg, 4)? == 0 {
        return Some(HEADER_LEN);
    }
    let end = skip_name(msg, HEADER_LEN)? + 4;
    (end <= msg.len()).then_some(end)
}

fn opt_payload_size(query: &[u8]) -> Option<u16> {
    let (qd, an, ns, ar) = (be16(query, 4)?, be16(query, 6)?, be16(query, 8)?, be16(query, 10)?);
    let mut pos = HEADER_LEN;
    for _ in 0..qd {
        pos = skip_name(query, pos)? + 4;
    }
    for i in 0..(u32::from(an) + u32::from(ns) + u32::from(ar)) {
        let fixed = skip_name(query, pos)?;
        let (kind, class, rdlen) = (be16(query, fixed)?, be16(query, fixed + 2)?, be16(query, fixed + 8)?);
        if i >= u32::from(an) + u32::from(ns) && kind == TYPE_OPT {
            return Some(class);
        }
        pos = fixed + 10 + usize::from(rdlen);
    }
    None
}

/// 클라이언트가 UDP로 받을 수 있는 응답의 최대 길이. EDNS0 OPT가 없으면 512다.
pub fn udp_payload_limit(query: &[u8]) -> usize {
    opt_payload_size(query).map_or(MIN_UDP_PAYLOAD, |size| {
        usize::from(size).clamp(MIN_UDP_PAYLOAD, MAX_UDP_PAYLOAD)
    })
}

/// 응답이 UDP 한도를 넘을 때 보내는 잘린(TC) 응답. 질문을 알아볼 수 없는 질의에는 `None`이다.
pub fn truncated_reply(query: &[u8]) -> Option<Vec<u8>> {
    let end = question_end(query)?;
    let qd = be16(query, 4)?.min(1);
    let flags_in = be16(query, 2)?;
    let flags = FLAG_QR | FLAG_TC | (flags_in & MASK_OPCODE) | (flags_in & FLAG_RD);
    let mut reply = Vec::with_capacity(end);
    reply.extend_from_slice(&query[..2]);
    reply.extend_from_slice(&flags.to_be_bytes());
    reply.extend_from_slice(&qd.to_be_bytes());
    reply.extend_from_slice(&[0; 6]);
    reply.extend_from_slice(&query[HEADER_LEN..end]);
    Some(reply)
}

/// DNS over TCP의 2바이트 길이 접두사를 붙인다. 65535바이트를 넘으면 `None`이다.
pub fn frame(message: &[u8]) -> Option<Vec<u8>> {
    let len = u16::try_from(message.len()).ok()?;
    let mut out = Vec::with_capacity(2 + message.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(message);
    Some(out)
}

pub fn frame_len(prefix: [u8; 2]) -> usize {
    usize::from(u16::from_be_bytes(prefix))
}

/// 압축 포인터를 따라 읽은 이름. 소문자로 바꾸고, 영문자·숫자·`-`·`_`가 아닌 레이블이 있으면 `None`이다.
/// 포인터는 `MAX_POINTER_HOPS`번까지만 따라가므로 순환하는 메시지에서도 끝난다.
fn read_name(msg: &[u8], start: usize) -> Option<String> {
    let mut name = String::new();
    let mut pos = start;
    let mut hops = 0;
    loop {
        let len = *msg.get(pos)?;
        match len & 0xC0 {
            0 if len == 0 => break,
            0 => {
                let label = msg.get(pos + 1..pos + 1 + usize::from(len))?;
                if !label.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
                    return None;
                }
                if !name.is_empty() {
                    name.push('.');
                }
                name.extend(label.iter().map(|b| char::from(b.to_ascii_lowercase())));
                if name.len() > MAX_NAME_LEN {
                    return None;
                }
                pos += 1 + usize::from(len);
            }
            0xC0 => {
                hops += 1;
                if hops > MAX_POINTER_HOPS {
                    return None;
                }
                pos = usize::from(be16(msg, pos)? & 0x3FFF);
            }
            _ => return None,
        }
    }
    (!name.is_empty()).then_some(name)
}

/// 응답의 A 레코드(IN)를 `(질문 이름, IPv4)`로 모은다. CNAME을 거쳐 A에 닿아도 질문 이름으로 적는다.
/// 응답이 아니거나, 오류 코드가 있거나, 질문이 하나가 아니거나, 형식이 깨졌으면 빈 목록이다.
pub fn a_records(msg: &[u8]) -> Vec<(String, Ipv4Addr)> {
    parse_a_records(msg).unwrap_or_default()
}

fn parse_a_records(msg: &[u8]) -> Option<Vec<(String, Ipv4Addr)>> {
    let flags = be16(msg, 2)?;
    if flags & FLAG_QR == 0 || flags & MASK_RCODE != 0 || be16(msg, 4)? != 1 {
        return None;
    }
    let answers = be16(msg, 6)?;
    let qname = read_name(msg, HEADER_LEN)?;
    let mut pos = question_end(msg)?;
    let mut out = Vec::new();
    for _ in 0..answers {
        let fixed = skip_name(msg, pos)?;
        let (kind, class, rdlen) = (be16(msg, fixed)?, be16(msg, fixed + 2)?, usize::from(be16(msg, fixed + 8)?));
        let data = fixed + 10;
        let rdata = msg.get(data..data + rdlen)?;
        if kind == TYPE_A && class == CLASS_IN {
            let octets: [u8; 4] = rdata.try_into().ok()?;
            let entry = (qname.clone(), Ipv4Addr::from(octets));
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
        pos = data + rdlen;
    }
    Some(out)
}
