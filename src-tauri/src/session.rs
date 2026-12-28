use std::future::Future;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use ssh_jumper_core::accounting::BucketSnapshot;
use ssh_jumper_core::daemon::DaemonPaths;
use ssh_jumper_core::i18n::{L10n, Lang, Localize};
use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::login_item;
use ssh_jumper_core::state::State;
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::session::{ConnectParams, HelperLauncher, Session, SessionConfig};

use crate::helper_install::{HelperInstaller, HelperReport, SystemRunner};
use crate::logfile::AppLog;

pub const HELPER_BINARY: &str = "ssh-jumper-helper";
pub const SSH_PATH: &str = "/usr/bin/ssh";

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
    fn helper_report(&self) -> BoxFuture<'_, Result<HelperReport, L10n>>;
    fn uninstall_helper(&self) -> BoxFuture<'_, Result<(), L10n>>;
    /// 관리자 암호 창 문구의 언어.
    fn set_lang(&self, _lang: Lang) {}
}

/// 처음 필요할 때 만드는 설치기. 포워드만 있는 프로필은 번들 헬퍼 파일이 없어도 연결돼야 한다.
struct LazyInstaller {
    home: PathBuf,
    log: Arc<AppLog>,
    slot: Mutex<(Lang, Option<Arc<HelperInstaller>>)>,
}

impl LazyInstaller {
    fn set_lang(&self, lang: Lang) {
        let mut slot = self.slot.lock().expect("설치기 잠금이 오염되었습니다");
        slot.0 = lang;
        if let Some(installer) = &slot.1 {
            installer.set_lang(lang);
        }
    }

    fn get(&self) -> Result<Arc<HelperInstaller>, L10n> {
        let mut slot = self.slot.lock().expect("설치기 잠금이 오염되었습니다");
        if let Some(installer) = &slot.1 {
            return Ok(installer.clone());
        }
        let uid = std::fs::metadata(&self.home)
            .map_err(|e| {
                L10n::new(
                    format!("{}의 소유자를 확인하지 못했습니다: {e}", self.home.display()),
                    format!("Could not determine the owner of {}: {e}", self.home.display()),
                )
            })?
            .uid();
        let exe = current_exe()?;
        let installer = Arc::new(HelperInstaller::new(
            DaemonPaths::system(),
            helper_path(&exe)?,
            uid,
            login_item::bundled_executable(&exe).is_ok(),
            Arc::new(SystemRunner),
            self.log.clone(),
        ));
        installer.set_lang(slot.0);
        slot.1 = Some(installer.clone());
        Ok(installer)
    }
}

pub struct SessionEngine {
    log: Arc<AppLog>,
    session: Mutex<Option<Arc<Session>>>,
    installer: Arc<LazyInstaller>,
}

impl SessionEngine {
    pub fn new(home: PathBuf, log: Arc<AppLog>) -> Self {
        let installer = Arc::new(LazyInstaller {
            home,
            log: log.clone(),
            slot: Mutex::new((Lang::Ko, None)),
        });
        Self {
            log,
            session: Mutex::new(None),
            installer,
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
        let socks_port = free_loopback_port()?;
        let config = SessionConfig {
            ssh_path: PathBuf::from(SSH_PATH),
            helper_socket: DaemonPaths::system().socket,
            socks_port,
        };
        let log = self.log.clone();
        let log_fn: LogFn = Arc::new(move |level, source, message| {
            log.push(level, source, message);
        });
        let launcher = DaemonLauncher {
            installer: self.installer.clone(),
            log: self.log.clone(),
        };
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

    fn helper_report(&self) -> BoxFuture<'_, Result<HelperReport, L10n>> {
        Box::pin(async move { self.installer.get()?.report().await })
    }

    fn uninstall_helper(&self) -> BoxFuture<'_, Result<(), L10n>> {
        Box::pin(async move {
            // 끝날 헬퍼의 연결을 들고 있으면 다음 연결이 재설치 대신 HelperLost로 끝난다.
            if let Some(session) = self.current() {
                session.release_helper().await;
            }
            self.installer.get()?.uninstall().await
        })
    }

    fn set_lang(&self, lang: Lang) {
        self.installer.set_lang(lang);
    }
}

/// 연결 전에 설치된 LaunchDaemon 헬퍼를 확인하고 필요하면 설치한다.
pub struct DaemonLauncher {
    installer: Arc<LazyInstaller>,
    log: Arc<AppLog>,
}

fn current_exe() -> Result<PathBuf, L10n> {
    std::env::current_exe().map_err(|e| {
        L10n::new(
            format!("실행 파일 위치를 확인하지 못했습니다: {e}"),
            format!("Could not determine the executable location: {e}"),
        )
    })
}

fn helper_path(exe: &Path) -> Result<PathBuf, L10n> {
    let dir = exe.parent().ok_or_else(|| {
        L10n::new(
            format!("실행 파일의 폴더를 찾지 못했습니다: {}", exe.display()),
            format!("Could not find the folder of the executable: {}", exe.display()),
        )
    })?;
    let helper = dir.join(HELPER_BINARY);
    if helper.is_file() {
        Ok(helper)
    } else {
        Err(L10n::new(
            format!("헬퍼 파일이 없습니다: {}", helper.display()),
            format!("The helper file is missing: {}", helper.display()),
        ))
    }
}

impl HelperLauncher for DaemonLauncher {
    async fn launch(&self) -> Result<(), L10n> {
        let result = match self.installer.get() {
            Ok(installer) => installer.ensure().await,
            Err(e) => Err(e),
        };
        if let Err(reason) = &result {
            self.log.push(Level::Error, "launcher", &reason.ko);
        }
        result
    }
}
