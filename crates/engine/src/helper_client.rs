use std::net::SocketAddrV4;
use ipnet::Ipv4Net;
use std::path::Path;
use std::time::Duration;

use ssh_jumper_core::cidr::ValidatedSet;
use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{self, ErrorCode, MAX_LINE_BYTES, Request};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::Mutex;

use crate::proxy::OrigDst;

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
// launchd는 job을 10초에 한 번만 띄워, 직전에 끝난 헬퍼의 첫 응답은 일반 제한보다 늦을 수 있다.
pub const READY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HelperError {
    #[error("헬퍼와의 연결이 끊어졌습니다")]
    HelperLost,
    #[error("헬퍼 응답이 {}초 안에 오지 않았습니다", REQUEST_TIMEOUT.as_secs())]
    Timeout,
    #[error("헬퍼가 {}초 안에 준비되지 않았습니다", READY_TIMEOUT.as_secs())]
    NotReady,
    #[error("헬퍼가 요청을 거부했습니다: {message}")]
    Rejected {
        code: Option<ErrorCode>,
        message: L10n,
    },
    #[error("헬퍼 응답이 올바르지 않습니다: {0}")]
    Protocol(String),
}

struct Io {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

pub struct HelperClient {
    // 시간 초과나 오류 뒤에는 응답이 어긋날 수 있어 None으로 두고 이후 요청을 HelperLost로 처리한다.
    io: Mutex<Option<Io>>,
}

impl HelperClient {
    pub fn new(stream: UnixStream) -> Self {
        let (reader, writer) = stream.into_split();
        Self {
            io: Mutex::new(Some(Io {
                reader: BufReader::new(reader),
                writer,
            })),
        }
    }

    pub async fn connect(path: &Path) -> std::io::Result<Self> {
        Ok(Self::new(UnixStream::connect(path).await?))
    }

    /// 연결 직후의 첫 교환. 응답이 오면 거부여도 헬퍼는 준비된 것이다.
    pub async fn wait_ready(&self) -> Result<(), HelperError> {
        self.send(&Request::CheckPf, READY_TIMEOUT, HelperError::NotReady)
            .await
            .map(|_| ())
    }

    pub async fn set_rules(
        &self,
        cidrs: &ValidatedSet,
        listen_port: u16,
        exclude: &[Ipv4Net],
    ) -> Result<(), HelperError> {
        self.call(&Request::SetRules {
            cidrs: cidrs.nets.clone(),
            listen_port,
            exclude: exclude.to_vec(),
        })
        .await
        .map(|_| ())
    }

    pub async fn flush(&self) -> Result<(), HelperError> {
        self.call(&Request::Flush).await.map(|_| ())
    }

    pub async fn set_resolvers(&self, domains: &[String], port: u16) -> Result<(), HelperError> {
        self.call(&Request::SetResolvers {
            domains: domains.to_vec(),
            port,
        })
        .await
        .map(|_| ())
    }

    pub async fn clear_resolvers(&self) -> Result<(), HelperError> {
        self.call(&Request::ClearResolvers).await.map(|_| ())
    }

    /// 걸어 둔 규칙이 아직 동작하는지 묻는다. 충돌이면 `Rejected`에 사유 코드가 온다.
    pub async fn check_pf(&self) -> Result<(), HelperError> {
        self.call(&Request::CheckPf).await.map(|_| ())
    }

    pub async fn natlook(
        &self,
        peer: SocketAddrV4,
        local: SocketAddrV4,
    ) -> Result<SocketAddrV4, HelperError> {
        self.call(&Request::Natlook { peer, local })
            .await?
            .dst
            .ok_or_else(|| HelperError::Protocol("natlook 응답에 dst가 없습니다".into()))
    }

    async fn call(&self, request: &Request) -> Result<ipc::Response, HelperError> {
        let response = self.send(request, REQUEST_TIMEOUT, HelperError::Timeout).await?;
        if response.ok {
            Ok(response)
        } else {
            Err(HelperError::Rejected {
                code: response.code,
                message: response.message.unwrap_or_else(|| L10n::raw("")),
            })
        }
    }

    async fn send(
        &self,
        request: &Request,
        limit: Duration,
        on_timeout: HelperError,
    ) -> Result<ipc::Response, HelperError> {
        let mut guard = self.io.lock().await;
        let io = guard.as_mut().ok_or(HelperError::HelperLost)?;
        let outcome = tokio::time::timeout(limit, exchange(io, request)).await;
        match outcome {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(e)) => {
                *guard = None;
                Err(e)
            }
            Err(_) => {
                *guard = None;
                Err(on_timeout)
            }
        }
    }
}

async fn exchange(io: &mut Io, request: &Request) -> Result<ipc::Response, HelperError> {
    io.writer
        .write_all(ipc::encode_request(request).as_bytes())
        .await
        .map_err(|_| HelperError::HelperLost)?;
    let mut line = String::new();
    let read = (&mut io.reader)
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_line(&mut line)
        .await
        .map_err(|_| HelperError::HelperLost)?;
    if read == 0 {
        return Err(HelperError::HelperLost);
    }
    if !line.ends_with('\n') {
        return Err(HelperError::Protocol("응답 줄이 끝나지 않았습니다".into()));
    }
    ipc::decode_response(&line).map_err(|e| HelperError::Protocol(e.0.ko))
}

impl OrigDst for HelperClient {
    async fn lookup(&self, peer: SocketAddrV4, local: SocketAddrV4) -> Result<SocketAddrV4, String> {
        self.natlook(peer, local).await.map_err(|e| e.to_string())
    }
}
