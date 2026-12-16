use std::net::Ipv4Addr;

use thiserror::Error;

pub const GREETING: [u8; 3] = [5, 1, 0];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Socks5Error {
    #[error("SOCKS 버전이 5가 아닙니다: {0}")]
    BadVersion(u8),
    #[error("서버가 인증 없음(0)을 받아들이지 않았습니다: 방식 {0}")]
    UnsupportedMethod(u8),
    #[error("일반 SOCKS 서버 오류입니다")]
    GeneralFailure,
    #[error("규칙에 의해 연결이 허용되지 않습니다")]
    NotAllowed,
    #[error("네트워크에 도달할 수 없습니다")]
    NetworkUnreachable,
    #[error("호스트에 도달할 수 없습니다")]
    HostUnreachable,
    #[error("연결이 거부되었습니다")]
    ConnectionRefused,
    #[error("TTL이 만료되었습니다")]
    TtlExpired,
    #[error("지원하지 않는 명령입니다")]
    CommandNotSupported,
    #[error("지원하지 않는 주소 유형입니다")]
    AddressTypeNotSupported,
    #[error("알 수 없는 응답 코드입니다: {0}")]
    UnknownReply(u8),
    #[error("응답의 주소 유형이 올바르지 않습니다: {0}")]
    BadAddressType(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parse<T> {
    /// `needed`는 지금까지 알 수 있는 전체 필요 바이트 수다. 더 읽어야 한다.
    Incomplete {
        needed: usize,
    },
    Complete(T),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectReply {
    /// 응답이 차지한 바이트 수. 뒤에 오는 바이트는 터널 데이터다.
    pub consumed: usize,
}

pub fn check_method_reply(buf: &[u8]) -> Result<Parse<()>, Socks5Error> {
    if let Some(&ver) = buf.first()
        && ver != 5
    {
        return Err(Socks5Error::BadVersion(ver));
    }
    match buf.get(1) {
        None => Ok(Parse::Incomplete { needed: 2 }),
        Some(0) => Ok(Parse::Complete(())),
        Some(&m) => Err(Socks5Error::UnsupportedMethod(m)),
    }
}

pub fn connect_request(ip: Ipv4Addr, port: u16) -> [u8; 10] {
    let o = ip.octets();
    let p = port.to_be_bytes();
    [5, 1, 0, 1, o[0], o[1], o[2], o[3], p[0], p[1]]
}

pub fn parse_reply(buf: &[u8]) -> Result<Parse<ConnectReply>, Socks5Error> {
    if let Some(&ver) = buf.first()
        && ver != 5
    {
        return Err(Socks5Error::BadVersion(ver));
    }
    let Some(&rep) = buf.get(1) else {
        return Ok(Parse::Incomplete { needed: 2 });
    };
    match rep {
        0 => {}
        1 => return Err(Socks5Error::GeneralFailure),
        2 => return Err(Socks5Error::NotAllowed),
        3 => return Err(Socks5Error::NetworkUnreachable),
        4 => return Err(Socks5Error::HostUnreachable),
        5 => return Err(Socks5Error::ConnectionRefused),
        6 => return Err(Socks5Error::TtlExpired),
        7 => return Err(Socks5Error::CommandNotSupported),
        8 => return Err(Socks5Error::AddressTypeNotSupported),
        other => return Err(Socks5Error::UnknownReply(other)),
    }
    let Some(&atyp) = buf.get(3) else {
        return Ok(Parse::Incomplete { needed: 4 });
    };
    let total = match atyp {
        1 => 4 + 4 + 2,
        4 => 4 + 16 + 2,
        3 => match buf.get(4) {
            Some(&len) => 4 + 1 + len as usize + 2,
            None => return Ok(Parse::Incomplete { needed: 5 }),
        },
        other => return Err(Socks5Error::BadAddressType(other)),
    };
    if buf.len() < total {
        return Ok(Parse::Incomplete { needed: total });
    }
    Ok(Parse::Complete(ConnectReply { consumed: total }))
}
