//! root로 도는 헬퍼의 요청 처리. 받는 요청은 `ssh_jumper_core::ipc`가 정의한 것뿐이고,
//! pf 규칙 문구와 resolver 파일 내용은 요청에서 받은 문자열이 아니라 검증된 값으로 만든다.

pub mod pf;
pub mod resolver;

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{self, ErrorCode, MAX_LINE_BYTES, Request, Response};
use ssh_jumper_core::natlook::{self, PfiocNatlook};
use ssh_jumper_core::pf_rules;

use crate::resolver::{ResolverDir, ResolverError};

const POLL_INTERVAL: Duration = Duration::from_millis(100);

pub trait PfBackend {
    fn load_rules(&mut self, text: &str) -> Result<(), L10n>;
    fn flush(&mut self) -> Result<(), L10n>;
    /// `pfctl -E`의 토큰을 돌려준다.
    fn enable(&mut self) -> Result<u64, L10n>;
    fn release(&mut self, token: u64) -> Result<(), L10n>;
    /// `lo0`에 skip 플래그가 있으면 true. 이 경우 rdr 규칙이 동작하지 않는다.
    fn lo_skip(&mut self) -> Result<bool, L10n>;
    fn natlook(&mut self, query: &PfiocNatlook) -> Result<PfiocNatlook, L10n>;
}

pub struct Session<B: PfBackend> {
    backend: B,
    resolvers: ResolverDir,
    token: Option<u64>,
}

impl<B: PfBackend> Session<B> {
    pub fn new(backend: B, resolvers: ResolverDir) -> Self {
        Self {
            backend,
            resolvers,
            token: None,
        }
    }

    pub fn handle_line(&mut self, line: &[u8]) -> Response {
        let Ok(text) = std::str::from_utf8(line) else {
            return Response::error(
                ErrorCode::BadRequest,
                L10n::new("UTF-8이 아닌 요청입니다", "The request is not valid UTF-8"),
            );
        };
        match ipc::decode_request(text) {
            Ok(request) => self.handle(request),
            Err(e) => e.into(),
        }
    }

    pub fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::SetRules {
                cidrs,
                listen_port,
                exclude,
            } => {
                if let Some(rejection) = self.check_lo() {
                    return rejection;
                }
                if cidrs.is_empty() {
                    return self.flush_response();
                }
                let rules = pf_rules::render(&cidrs, listen_port, &exclude);
                self.apply(&rules)
            }
            Request::Flush => self.flush_response(),
            Request::SetResolvers { domains, port } => {
                resolver_response(self.resolvers.set(&domains, port))
            }
            Request::ClearResolvers => resolver_response(self.resolvers.clear()),
            Request::Natlook { peer, local } => {
                match self.backend.natlook(&natlook::query(peer, local)) {
                    Ok(result) => Response::dst(natlook::original_dst(&result)),
                    Err(e) => Response::error(ErrorCode::NatlookFailed, e),
                }
            }
        }
    }

    fn flush_response(&mut self) -> Response {
        match self.backend.flush() {
            Ok(()) => Response::ok(),
            Err(e) => Response::error(ErrorCode::PfctlFailed, e),
        }
    }

    fn check_lo(&mut self) -> Option<Response> {
        match self.backend.lo_skip() {
            Ok(true) => Some(Response::error(
                ErrorCode::LoSkip,
                L10n::new(
                    "lo0에 skip이 설정되어 있어 리다이렉트 규칙이 동작하지 않습니다",
                    "The redirect rules cannot work because skip is set on lo0",
                ),
            )),
            Ok(false) => None,
            Err(e) => Some(Response::error(ErrorCode::PfctlFailed, e)),
        }
    }

    fn apply(&mut self, rules: &str) -> Response {
        if let Err(e) = self.backend.load_rules(rules) {
            return Response::error(ErrorCode::PfctlFailed, e);
        }
        if self.token.is_none() {
            match self.backend.enable() {
                Ok(token) => self.token = Some(token),
                Err(e) => return Response::error(ErrorCode::PfctlFailed, e),
            }
        }
        Response::ok()
    }

    /// 시작할 때 이전 실행이 남긴 resolver 파일을 지운다.
    pub fn remove_stale_resolvers(&mut self) -> Result<(), L10n> {
        self.resolvers.remove_stale().map_err(|e| e.message)
    }

    /// anchor를 비우고 토큰을 반납하고 resolver 파일을 지운다.
    /// 하나가 실패해도 나머지는 시도하고, 첫 오류를 돌려준다.
    pub fn shutdown(&mut self) -> Result<(), L10n> {
        let flushed = self.backend.flush();
        let released = match self.token.take() {
            Some(token) => self.backend.release(token),
            None => Ok(()),
        };
        let cleared = self.resolvers.clear().map_err(|e| e.message);
        flushed.and(released).and(cleared)
    }
}

fn resolver_response(result: Result<(), ResolverError>) -> Response {
    match result {
        Ok(()) => Response::ok(),
        Err(e) => Response::error(e.code, e.message),
    }
}

pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: fd는 살아 있는 소켓이고 uid, gid는 유효한 출력 포인터다.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if rc == 0 {
        Ok(uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn peer_allowed(stream: &UnixStream, uid: u32) -> io::Result<bool> {
    Ok(peer_uid(stream)? == uid)
}

fn send(stream: &mut UnixStream, response: &Response) -> io::Result<()> {
    stream.write_all(ipc::encode_response(response).as_bytes())
}

/// 클라이언트가 끊기거나 `stop`이 서면 돌아온다. 줄 단위로 요청을 처리한다.
pub fn serve_client<B: PfBackend>(
    stream: &mut UnixStream,
    session: &mut Session<B>,
    stop: &AtomicBool,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(POLL_INTERVAL))?;
    let mut pending: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    while !stop.load(Ordering::SeqCst) {
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                pending.extend_from_slice(&chunk[..n]);
                while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=pos).collect();
                    send(stream, &session.handle_line(&line))?;
                }
                if pending.len() > MAX_LINE_BYTES {
                    let too_long =
                        Response::error(ErrorCode::BadRequest, ipc::request_too_long());
                    send(stream, &too_long)?;
                    return Ok(());
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// `accept_timeout` 안에 `uid`의 클라이언트가 접속하지 않거나 `stop`이 서면 클라이언트 없이 끝난다.
/// 다른 uid의 접속은 응답 없이 끊는다. 클라이언트는 한 번에 하나만 받고, 끊기면 세션을 정리하고 돌아온다.
pub fn run<B: PfBackend>(
    listener: &UnixListener,
    uid: u32,
    session: &mut Session<B>,
    stop: &AtomicBool,
    accept_timeout: Duration,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + accept_timeout;
    let result = loop {
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            break Ok(());
        }
        match listener.accept() {
            Ok((mut stream, _)) => match peer_allowed(&stream, uid) {
                Ok(true) => break serve_client(&mut stream, session, stop),
                Ok(false) => drop(stream),
                Err(e) => break Err(e),
            },
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(POLL_INTERVAL),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => break Err(e),
        }
    };
    let cleanup = session.shutdown().map_err(|e| io::Error::other(e.ko));
    result.and(cleanup)
}
