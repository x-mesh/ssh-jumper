use std::future::Future;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ssh_jumper_core::accounting::BucketSnapshot;
use ssh_jumper_core::i18n::{L10n, Localize};
use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::launch;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::state::State;
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::session::{ConnectParams, HelperLauncher, Session, SessionConfig};

use crate::logfile::AppLog;

pub const HELPER_BINARY: &str = "ssh-jumper-helper";
pub const SSH_PATH: &str = "/usr/bin/ssh";
const OSASCRIPT_PATH: &str = "/usr/bin/osascript";
const SOCKET_POLL_INTERVAL: Duration = Duration::from_millis(200);
const SOCKET_POLL_ATTEMPTS: u32 = 75;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// `AppCore`가 연결을 맡기는 대상. 실제 구현은 engine `Session`이고 테스트는 가짜를 쓴다.
pub trait Engine: Send + Sync + 'static {
    fn connect(&self, params: ConnectParams) -> BoxFuture<'_, Result<(), L10n>>;
    fn disconnect(&self) -> BoxFuture<'_, ()>;
    fn set_enabled(&self, cidrs: Vec<String>) -> BoxFuture<'_, Result<(), L10n>>;
    fn state(&self) -> State;
    fn latency(&self) -> Latency;
    /// 다른 프로그램이 pf를 바꿔 규칙이 동작하지 않는다는 경고.
    fn pf_warning(&self) -> Option<L10n>;
    fn snapshot(&self) -> Vec<BucketSnapshot>;
    fn reset_traffic(&self);
}

pub struct SessionEngine {
    home: PathBuf,
    log: Arc<AppLog>,
    session: Mutex<Option<Arc<Session>>>,
}

impl SessionEngine {
    pub fn new(home: PathBuf, log: Arc<AppLog>) -> Self {
        Self {
            home,
            log,
            session: Mutex::new(None),
        }
    }

    fn current(&self) -> Option<Arc<Session>> {
        self.session
            .lock()
            .expect("세션 잠금이 오염되었습니다")
            .clone()
    }

    /// tokio 런타임 안에서만 호출해야 한다. 첫 호출에서 세션을 만든다.
    fn session(&self) -> Result<Arc<Session>, L10n> {
        let mut slot = self.session.lock().expect("세션 잠금이 오염되었습니다");
        if let Some(session) = slot.as_ref() {
            return Ok(session.clone());
        }
        let uid = std::fs::metadata(&self.home)
            .map_err(|e| {
                L10n::new(
                    format!("{}의 소유자를 확인하지 못했습니다: {e}", self.home.display()),
                    format!("Could not determine the owner of {}: {e}", self.home.display()),
                )
            })?
            .uid();
        let socks_port = free_loopback_port()?;
        let config = SessionConfig {
            ssh_path: PathBuf::from(SSH_PATH),
            helper_socket: PathBuf::from(launch::helper_socket_path(uid)),
            socks_port,
        };
        let log = self.log.clone();
        let log_fn: LogFn = Arc::new(move |level, source, message| {
            log.push(level, source, message);
        });
        let launcher = OsascriptLauncher::new(uid, self.log.clone());
        let session = Arc::new(Session::start(config, launcher, log_fn));
        *slot = Some(session.clone());
        Ok(session)
    }
}

fn free_loopback_port() -> Result<u16, L10n> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| {
            L10n::new(
                format!("내부 SOCKS 포트를 고르지 못했습니다: {e}"),
                format!("Could not pick an internal SOCKS port: {e}"),
            )
        })?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|e| {
            L10n::new(
                format!("내부 SOCKS 포트를 확인하지 못했습니다: {e}"),
                format!("Could not read the internal SOCKS port: {e}"),
            )
        })
}

impl Engine for SessionEngine {
    fn connect(&self, params: ConnectParams) -> BoxFuture<'_, Result<(), L10n>> {
        Box::pin(async move {
            self.session()?.connect(params).await;
            Ok(())
        })
    }

    fn disconnect(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(session) = self.current() {
                session.disconnect().await;
            }
        })
    }

    fn set_enabled(&self, cidrs: Vec<String>) -> BoxFuture<'_, Result<(), L10n>> {
        Box::pin(async move {
            let session = self.session()?;
            session.set_enabled(&cidrs).await.map_err(|e| e.localize())
        })
    }

    fn state(&self) -> State {
        self.current().map_or(State::Disconnected, |s| s.state())
    }

    fn latency(&self) -> Latency {
        self.current().map_or(Latency::Pending, |s| s.latency())
    }

    fn pf_warning(&self) -> Option<L10n> {
        self.current().and_then(|s| s.pf_warning())
    }

    fn snapshot(&self) -> Vec<BucketSnapshot> {
        self.current().map(|s| s.snapshot()).unwrap_or_default()
    }

    fn reset_traffic(&self) {
        if let Some(session) = self.current() {
            session.reset_traffic();
        }
    }
}

/// 같은 폴더의 헬퍼를 `osascript`의 관리자 권한으로 띄우고 소켓이 생길 때까지 기다린다.
pub struct OsascriptLauncher {
    uid: u32,
    socket: PathBuf,
    log: Arc<AppLog>,
}

impl OsascriptLauncher {
    pub fn new(uid: u32, log: Arc<AppLog>) -> Self {
        Self {
            uid,
            socket: PathBuf::from(launch::helper_socket_path(uid)),
            log,
        }
    }

    async fn run(&self) -> Result<(), L10n> {
        if UnixStream::connect(&self.socket).is_ok() {
            return Ok(());
        }
        let helper = helper_path()?;
        let helper = helper
            .to_str()
            .ok_or_else(|| {
                L10n::new(
                    format!("헬퍼 경로가 UTF-8이 아닙니다: {}", helper.display()),
                    format!("The helper path is not valid UTF-8: {}", helper.display()),
                )
            })?;
        let output = tokio::process::Command::new(OSASCRIPT_PATH)
            .args(launch::osascript_args(helper, self.uid))
            .output()
            .await
            .map_err(|e| {
                L10n::new(
                    format!("osascript를 실행하지 못했습니다: {e}"),
                    format!("Could not run osascript: {e}"),
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            return Err(if stderr.contains("-128") || stderr.contains("User canceled") {
                L10n::new(
                    "관리자 암호 입력이 취소되었습니다",
                    "The administrator password prompt was canceled",
                )
            } else {
                L10n::new(
                    format!("헬퍼를 관리자 권한으로 실행하지 못했습니다: {stderr}"),
                    format!("Could not start the helper with administrator privileges: {stderr}"),
                )
            });
        }
        for _ in 0..SOCKET_POLL_ATTEMPTS {
            if self.socket.exists() {
                return Ok(());
            }
            tokio::time::sleep(SOCKET_POLL_INTERVAL).await;
        }
        let secs = SOCKET_POLL_INTERVAL.as_secs_f64() * f64::from(SOCKET_POLL_ATTEMPTS);
        Err(L10n::new(
            format!("헬퍼 소켓이 {secs}초 안에 생기지 않았습니다: {}", self.socket.display()),
            format!("The helper socket did not appear within {secs} seconds: {}", self.socket.display()),
        ))
    }
}

fn helper_path() -> Result<PathBuf, L10n> {
    let exe = std::env::current_exe().map_err(|e| {
        L10n::new(
            format!("실행 파일 위치를 확인하지 못했습니다: {e}"),
            format!("Could not determine the executable location: {e}"),
        )
    })?;
    let dir = exe.parent().ok_or_else(|| {
        L10n::new(
            format!("실행 파일의 폴더를 찾지 못했습니다: {}", exe.display()),
            format!("Could not find the folder of the executable: {}", exe.display()),
        )
    })?;
    let helper = dir.join(HELPER_BINARY);
    if Path::new(&helper).is_file() {
        Ok(helper)
    } else {
        Err(L10n::new(
            format!("헬퍼 파일이 없습니다: {}", helper.display()),
            format!("The helper file is missing: {}", helper.display()),
        ))
    }
}

impl HelperLauncher for OsascriptLauncher {
    async fn launch(&self) -> Result<(), L10n> {
        let result = self.run().await;
        if let Err(reason) = &result {
            self.log.push(Level::Error, "launcher", &reason.ko);
        }
        result
    }
}
