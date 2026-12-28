//! root로 도는 헬퍼의 요청 처리. 받는 요청은 `ssh_jumper_core::ipc`가 정의한 것뿐이고,
//! pf 규칙 문구와 resolver 파일 내용은 요청에서 받은 문자열이 아니라 검증된 값으로 만든다.

pub mod launchd;
pub mod pf;
pub mod resolver;

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{self, ErrorCode, MAX_LINE_BYTES, Request, Response};
use ssh_jumper_core::natlook::{self, PfiocNatlook};
use ssh_jumper_core::pf_rules::{self, PfShow};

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
    /// 규칙이 아직 동작하는지 볼 때 쓰는 `pfctl -s …` 출력.
    fn show(&mut self, what: PfShow) -> Result<String, L10n>;
}

pub struct Session<B: PfBackend> {
    backend: B,
    resolvers: ResolverDir,
    token: Option<u64>,
    /// 마지막으로 건 대역 수. 0이면 걸린 규칙이 없어 검사하지 않는다.
    installed_cidrs: usize,
}

impl<B: PfBackend> Session<B> {
    pub fn new(backend: B, resolvers: ResolverDir) -> Self {
        Self {
            backend,
            resolvers,
            token: None,
            installed_cidrs: 0,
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
                let response = self.apply(&rules);
                if response.ok {
                    self.installed_cidrs = cidrs.len();
                }
                response
            }
            Request::Flush => self.flush_response(),
            Request::SetResolvers { domains, port } => {
                resolver_response(self.resolvers.set(&domains, port))
            }
            Request::ClearResolvers => resolver_response(self.resolvers.clear()),
            Request::CheckPf => self.check_pf(),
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
            Ok(()) => {
                self.installed_cidrs = 0;
                Response::ok()
            }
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
        // 다른 프로그램이 `pfctl -d`로 껐으면 들고 있는 토큰으로는 다시 켜지지 않는다. 새 토큰으로 켠다.
        if self.token.is_some()
            && self.pf_disabled()
            && let Some(stale) = self.token.take()
        {
            // pf가 꺼지며 무효가 된 토큰일 수 있다. 반납 실패는 새로 켜는 데 지장이 없어 무시한다.
            let _ = self.backend.release(stale);
        }
        if self.token.is_none() {
            match self.backend.enable() {
                Ok(token) => self.token = Some(token),
                Err(e) => return Response::error(ErrorCode::PfctlFailed, e),
            }
        }
        Response::ok()
    }

    fn pf_disabled(&mut self) -> bool {
        matches!(
            self.backend.show(PfShow::Info).map(|info| pf_rules::pf_enabled(&info)),
            Ok(Some(false))
        )
    }

    fn read(&mut self, what: PfShow) -> Result<String, Response> {
        self.backend
            .show(what)
            .map_err(|e| Response::error(ErrorCode::PfctlFailed, e))
    }

    /// 걸어 둔 규칙을 다른 프로그램이 무력화했는지 본다. 읽기만 하고 아무것도 바꾸지 않는다.
    /// 검사 자체가 실패하면 `PfctlFailed`로 돌려 충돌과 구분한다.
    fn check_pf(&mut self) -> Response {
        if self.installed_cidrs == 0 {
            return Response::ok();
        }
        if let Some(rejection) = self.check_lo() {
            return rejection;
        }
        let info = match self.read(PfShow::Info) {
            Ok(text) => text,
            Err(r) => return r,
        };
        if pf_rules::pf_enabled(&info) == Some(false) {
            return Response::error(
                ErrorCode::PfDisabled,
                L10n::new(
                    "다른 프로그램이 pf를 꺼서 대역 트래픽이 터널로 가지 않습니다. 연결을 껐다 다시 켜면 pf를 다시 켭니다.",
                    "Another program turned pf off, so range traffic is not going through the tunnel. Turn the connection off and on again to turn pf back on.",
                ),
            );
        }
        let (nat, rules) = match (self.read(PfShow::MainNat), self.read(PfShow::MainRules)) {
            (Ok(nat), Ok(rules)) => (nat, rules),
            (Err(r), _) | (_, Err(r)) => return r,
        };
        if !pf_rules::anchor_attached(&nat, &rules) {
            return Response::error(
                ErrorCode::AnchorDetached,
                L10n::new(
                    "다른 프로그램이 pf 규칙을 바꿔서 ssh-jumper 규칙이 적용되지 않습니다. pf를 쓰는 다른 VPN이나 방화벽 앱을 끈 뒤 연결을 다시 켜세요.",
                    "Another program replaced the pf rules, so ssh-jumper's rules are not applied. Quit any other VPN or firewall app that uses pf, then turn the connection on again.",
                ),
            );
        }
        let anchor = match self.read(PfShow::AnchorNat) {
            Ok(text) => text,
            Err(r) => return r,
        };
        if pf_rules::rdr_count(&anchor) < self.installed_cidrs {
            return Response::error(
                ErrorCode::RulesMissing,
                L10n::new(
                    "ssh-jumper의 pf 규칙이 지워졌습니다. 연결을 껐다 다시 켜면 규칙을 다시 넣습니다.",
                    "ssh-jumper's pf rules were removed. Turn the connection off and on again to put them back.",
                ),
            );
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
        self.installed_cidrs = 0;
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

pub fn parse_args(args: &[String]) -> Result<u32, String> {
    match args {
        [flag, value] if flag == "--uid" => value
            .parse::<u32>()
            .map_err(|_| format!("--uid 값이 숫자가 아닙니다: {value}")),
        _ => Err("사용법: ssh-jumper-helper --uid <숫자>".to_string()),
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
