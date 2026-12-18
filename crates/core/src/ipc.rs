use std::net::{Ipv4Addr, SocketAddrV4};

use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cidr;
use crate::dns::{self, MAX_DOMAINS};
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
        exclude: Vec<Ipv4Net>,
    },
    Flush,
    Natlook {
        peer: SocketAddrV4,
        local: SocketAddrV4,
    },
    /// `/etc/resolver`에 도메인별 파일을 만든다. 이름은 디코드할 때 검증하고 소문자로 바꾼다.
    SetResolvers {
        domains: Vec<String>,
        port: u16,
    },
    ClearResolvers,
    /// 걸어 둔 규칙이 아직 동작하는지 본다. 인자가 없어 pfctl 인자에 요청 문자열이 들어가지 않는다.
    CheckPf,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum RawRequest {
    SetRules {
        cidrs: Vec<String>,
        listen_port: u16,
        exclude: Vec<String>,
    },
    Flush {},
    Natlook {
        peer: SocketAddrV4,
        local: SocketAddrV4,
    },
    SetResolvers {
        domains: Vec<String>,
        port: u16,
    },
    ClearResolvers {},
    CheckPf {},
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct DecodeError(pub L10n);

/// `192.0.2.1`처럼 접두사 없는 주소는 /32로 본다. 타입으로 파싱하므로 규칙 문자열을 주입할 수 없다.
fn parse_exclude(text: &str) -> Result<Ipv4Net, DecodeError> {
    text.parse::<Ipv4Net>()
        .map(|n| n.trunc())
        .or_else(|_| text.parse::<Ipv4Addr>().map(Ipv4Net::from))
        .map_err(|_| {
            DecodeError(L10n::new(
                format!("제외 대역 형식이 올바르지 않습니다: {text}"),
                format!("Invalid excluded range: {text}"),
            ))
        })
}

fn check_listen_port(port: u16) -> Result<(), DecodeError> {
    if port < MIN_LISTEN_PORT {
        return Err(DecodeError(L10n::new(
            format!("포트는 {MIN_LISTEN_PORT} 이상이어야 합니다: {port}"),
            format!("The port must be {MIN_LISTEN_PORT} or higher: {port}"),
        )));
    }
    Ok(())
}

pub fn decode_request(line: &str) -> Result<Request, DecodeError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(DecodeError(request_too_long()));
    }
    let raw: RawRequest = serde_json::from_str(line.trim_end_matches(['\n', '\r']))
        .map_err(|e| DecodeError(L10n::raw(e.to_string())))?;
    match raw {
        RawRequest::Flush {} => Ok(Request::Flush),
        RawRequest::Natlook { peer, local } => Ok(Request::Natlook { peer, local }),
        RawRequest::ClearResolvers {} => Ok(Request::ClearResolvers),
        RawRequest::CheckPf {} => Ok(Request::CheckPf),
        RawRequest::SetResolvers { domains, port } => {
            if domains.len() > MAX_DOMAINS {
                return Err(DecodeError(L10n::new(
                    format!("domains는 {MAX_DOMAINS}개까지입니다: {}개", domains.len()),
                    format!("domains allows at most {MAX_DOMAINS} entries: got {}", domains.len()),
                )));
            }
            check_listen_port(port)?;
            let mut names: Vec<String> = Vec::new();
            for text in &domains {
                let name = dns::validate_domain(text).map_err(|e| DecodeError(e.localize()))?;
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            Ok(Request::SetResolvers { domains: names, port })
        }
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
            check_listen_port(listen_port)?;
            let cidrs = cidrs
                .iter()
                .map(|c| cidr::parse(c).map_err(|e| DecodeError(e.localize())))
                .collect::<Result<Vec<_>, _>>()?;
            let exclude = exclude
                .iter()
                .map(|e| parse_exclude(e))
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
    /// 같은 이름의 resolver 파일을 이 앱이 만들지 않았다.
    ResolverConflict,
    ResolverFailed,
    /// 규칙을 건 뒤 다른 프로그램이 pf를 껐다.
    PfDisabled,
    /// 우리 anchor의 규칙이 지워졌다.
    RulesMissing,
    /// pf 메인 규칙에서 `com.apple/*` 참조가 빠져 우리 anchor가 평가되지 않는다.
    AnchorDetached,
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
