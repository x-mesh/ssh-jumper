use std::net::{Ipv4Addr, SocketAddrV4};

use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cidr;
use crate::i18n::{L10n, Localize};

pub const MAX_LINE_BYTES: usize = 65536;
pub const MAX_CIDRS: usize = 256;
pub const MAX_EXCLUDE: usize = 64;
pub const MIN_LISTEN_PORT: u16 = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    SetRules {
        cidrs: Vec<Ipv4Net>,
        listen_port: u16,
        exclude: Vec<Ipv4Addr>,
    },
    Flush,
    Natlook {
        peer: SocketAddrV4,
        local: SocketAddrV4,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum RawRequest {
    SetRules {
        cidrs: Vec<String>,
        listen_port: u16,
        exclude: Vec<Ipv4Addr>,
    },
    Flush {},
    Natlook {
        peer: SocketAddrV4,
        local: SocketAddrV4,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct DecodeError(pub L10n);

pub fn decode_request(line: &str) -> Result<Request, DecodeError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(DecodeError(request_too_long()));
    }
    let raw: RawRequest = serde_json::from_str(line.trim_end_matches(['\n', '\r']))
        .map_err(|e| DecodeError(L10n::raw(e.to_string())))?;
    match raw {
        RawRequest::Flush {} => Ok(Request::Flush),
        RawRequest::Natlook { peer, local } => Ok(Request::Natlook { peer, local }),
        RawRequest::SetRules {
            cidrs,
            listen_port,
            exclude,
        } => {
            if cidrs.len() > MAX_CIDRS {
                return Err(DecodeError(L10n::new(
                    format!("cidrs는 {MAX_CIDRS}개까지입니다: {}개", cidrs.len()),
                    format!("cidrs allows at most {MAX_CIDRS} entries: got {}", cidrs.len()),
                )));
            }
            if exclude.len() > MAX_EXCLUDE {
                return Err(DecodeError(L10n::new(
                    format!("exclude는 {MAX_EXCLUDE}개까지입니다: {}개", exclude.len()),
                    format!("exclude allows at most {MAX_EXCLUDE} entries: got {}", exclude.len()),
                )));
            }
            if listen_port < MIN_LISTEN_PORT {
                return Err(DecodeError(L10n::new(
                    format!("listen_port는 {MIN_LISTEN_PORT} 이상이어야 합니다: {listen_port}"),
                    format!("listen_port must be {MIN_LISTEN_PORT} or higher: {listen_port}"),
                )));
            }
            let cidrs = cidrs
                .iter()
                .map(|c| cidr::parse(c).map_err(|e| DecodeError(e.localize())))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Request::SetRules {
                cidrs,
                listen_port,
                exclude,
            })
        }
    }
}

/// 헬퍼가 요청 줄 길이를 넘긴 요청을 거절할 때 쓰는 문구.
pub fn request_too_long() -> L10n {
    L10n::new(
        format!("요청이 {MAX_LINE_BYTES}바이트를 넘습니다"),
        format!("The request exceeds {MAX_LINE_BYTES} bytes"),
    )
}

pub fn encode_request(request: &Request) -> String {
    let mut line = serde_json::to_string(request).expect("요청은 JSON으로 직렬화된다");
    line.push('\n');
    line
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    LoSkip,
    PfctlFailed,
    NatlookFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dst: Option<SocketAddrV4>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<L10n>,
}

impl Response {
    pub fn ok() -> Self {
        Self {
            ok: true,
            dst: None,
            code: None,
            message: None,
        }
    }

    pub fn dst(dst: SocketAddrV4) -> Self {
        Self {
            ok: true,
            dst: Some(dst),
            code: None,
            message: None,
        }
    }

    pub fn error(code: ErrorCode, message: L10n) -> Self {
        Self {
            ok: false,
            dst: None,
            code: Some(code),
            message: Some(message),
        }
    }
}

impl From<DecodeError> for Response {
    fn from(e: DecodeError) -> Self {
        Self::error(ErrorCode::BadRequest, e.0)
    }
}

pub fn encode_response(response: &Response) -> String {
    let mut line = serde_json::to_string(response).expect("응답은 JSON으로 직렬화된다");
    line.push('\n');
    line
}

pub fn decode_response(line: &str) -> Result<Response, DecodeError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(DecodeError(L10n::new(
            format!("응답이 {MAX_LINE_BYTES}바이트를 넘습니다"),
            format!("The response exceeds {MAX_LINE_BYTES} bytes"),
        )));
    }
    serde_json::from_str(line.trim_end_matches(['\n', '\r']))
        .map_err(|e| DecodeError(L10n::raw(e.to_string())))
}
