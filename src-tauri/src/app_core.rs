use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use ssh_jumper_core::dns;
use ssh_jumper_core::i18n::{L10n, Lang, LanguagePref, Localize};
use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::login_item;
use ssh_jumper_core::logbuf::{Level, LogEntry};
use ssh_jumper_core::network::{self, AutoAction, CurrentNetwork, DecideInput, Starter};
use ssh_jumper_core::profile::{Profile, ProfileError, ProfileStore, SshConfig};
use ssh_jumper_core::routes::{self, RouteCandidate};
use ssh_jumper_core::ssh_args::{self, HostDefaults};
use ssh_jumper_core::settings::{AppSettings, AutoConnectMode, SETTINGS_FILE};
use ssh_jumper_core::ssh_config;
use ssh_jumper_core::state::State;
use ssh_jumper_engine::session::{ConnectParams, DnsParams};
use tauri::async_runtime::Mutex as AsyncMutex;
use thiserror::Error;

use crate::logfile::AppLog;
use crate::session::{Engine, SSH_PATH, SessionEngine};

/// 경유 호스트를 여럿 거치는 접속도 끝날 만큼 넉넉하게 둔다.
const REMOTE_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECTION_TEST_COMMAND: &str = "true";

pub const PROFILES_FILE: &str = "profiles.json";
pub const MAX_INCLUDE_DEPTH: usize = 8;
const SOURCE: &str = "app";
const AUTO_SOURCE: &str = "auto";

/// `auto_connect_step`이 한 일. 알림을 보낼지는 호출한 쪽이 정한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoOutcome {
    Nothing,
    Connected { profile: String },
    Disconnected,
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{path} 입출력 오류: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}를 읽을 수 없습니다. 파일을 고치거나 옮긴 뒤 다시 시도하세요: {source}")]
    CorruptStore { path: PathBuf, source: ProfileError },
    #[error("프로필이 올바르지 않습니다: {0}")]
    Invalid(#[from] ProfileError),
    #[error("프로필을 찾을 수 없습니다: {0}")]
    NotFound(String),
    #[error("프로필 {profile_id}에 대역이 없습니다: {cidr}")]
    CidrNotFound { profile_id: String, cidr: String },
    #[error("엔진 오류: {0}")]
    Engine(L10n),
    #[error("ssh 설정을 읽지 못했습니다: {0}")]
    SshConfig(L10n),
    #[error("서버의 경로 표를 읽지 못했습니다: {0}")]
    RemoteRoutes(L10n),
    #[error("연결 테스트에 실패했습니다: {0}")]
    ConnectionTest(L10n),
    #[error("{path}를 읽을 수 없습니다. 파일을 고치거나 지운 뒤 다시 시도하세요: {message}")]
    CorruptSettings { path: PathBuf, message: L10n },
    #[error("설정이 올바르지 않습니다: {0}")]
    InvalidSettings(L10n),
    #[error("로그인 시 자동 실행을 바꾸지 못했습니다: {0}")]
    LoginItem(L10n),
    #[error("연결을 끊은 뒤 네트워크 헬퍼를 제거하세요")]
    HelperBusy,
    #[error("네트워크 헬퍼를 처리하지 못했습니다: {0}")]
    Helper(L10n),
}

impl Localize for AppError {
    fn localize(&self) -> L10n {
        match self {
            AppError::Io { path, source } => L10n::new(
                format!("{} 입출력 오류: {source}", path.display()),
                format!("I/O error on {}: {source}", path.display()),
            ),
            AppError::CorruptStore { path, source } => L10n::caused_by(
                L10n::new(
                    format!("{}를 읽을 수 없습니다. 파일을 고치거나 옮긴 뒤 다시 시도하세요", path.display()),
                    format!("Could not read {}. Fix or move the file, then try again", path.display()),
                ),
                &source.localize(),
            ),
            AppError::Invalid(e) => L10n::caused_by(
                L10n::new("프로필이 올바르지 않습니다", "The profile is invalid"),
                &e.localize(),
            ),
            AppError::NotFound(id) => L10n::new(
                format!("프로필을 찾을 수 없습니다: {id}"),
                format!("Profile not found: {id}"),
            ),
            AppError::CidrNotFound { profile_id, cidr } => L10n::new(
                format!("프로필 {profile_id}에 대역이 없습니다: {cidr}"),
                format!("Profile {profile_id} has no CIDR range: {cidr}"),
            ),
            AppError::Engine(e) => L10n::caused_by(L10n::new("엔진 오류", "Engine error"), e),
            AppError::SshConfig(e) => L10n::caused_by(
                L10n::new("ssh 설정을 읽지 못했습니다", "Could not read the ssh configuration"),
                e,
            ),
            AppError::RemoteRoutes(e) => L10n::caused_by(
                L10n::new("서버의 경로 표를 읽지 못했습니다", "Could not read the server's routing table"),
                e,
            ),
            // 연결 테스트 버튼 바로 아래에 보이는 문구라 "실패했습니다" 접두 없이 원인부터 보여준다.
            AppError::ConnectionTest(e) => e.clone(),
            AppError::CorruptSettings { path, message } => L10n::caused_by(
                L10n::new(
                    format!("{}를 읽을 수 없습니다. 파일을 고치거나 지운 뒤 다시 시도하세요", path.display()),
                    format!("Could not read {}. Fix or delete the file, then try again", path.display()),
                ),
                message,
            ),
            AppError::InvalidSettings(e) => L10n::caused_by(
                L10n::new("설정이 올바르지 않습니다", "The settings are invalid"),
                e,
            ),
            AppError::LoginItem(e) => L10n::caused_by(
                L10n::new(
                    "로그인 시 자동 실행을 바꾸지 못했습니다",
                    "Could not change launch at login",
                ),
                e,
            ),
            AppError::HelperBusy => L10n::new(
                "연결을 끊은 뒤 네트워크 헬퍼를 제거하세요",
                "Disconnect before removing the network helper",
            ),
            AppError::Helper(e) => L10n::caused_by(
                L10n::new(
                    "네트워크 헬퍼를 처리하지 못했습니다",
                    "The network helper operation failed",
                ),
                e,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CidrStatus {
    pub cidr: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    /// `disconnected`, `connecting`, `connected`, `reconnecting`, `blocked`, `error` 중 하나다.
    pub state: String,
    pub profile_id: Option<String>,
    pub message: Option<String>,
    pub reconnect_attempt: u8,
    pub reconnect_max: u8,
    pub cidrs: Vec<CidrStatus>,
    /// 연결된 동안 마지막으로 잰 터널 왕복 시간(ms). 재지 못했으면 `None`이다.
    pub latency_ms: Option<u32>,
    /// `pending`, `ok`, `timeout`, `unavailable` 중 하나다. 연결되지 않았으면 `pending`이다.
    pub latency_state: String,
    /// 다른 프로그램이 pf를 바꿔 대역 트래픽이 터널로 가지 않을 때의 사유와 해결 방법.
    pub pf_warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Traffic {
    pub cidr: String,
    pub bytes_out: u64,
    pub bytes_in: u64,
    pub active: u64,
    pub total: u64,
    pub hosts: Vec<HostTraffic>,
    pub untracked: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostTraffic {
    pub ip: String,
    /// DNS 릴레이를 거쳐 알게 된 이름. 모르면 `None`이다.
    pub name: Option<String>,
    pub bytes_out: u64,
    pub bytes_in: u64,
    pub active: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoginItemStatus {
    pub enabled: bool,
    /// 개발 빌드처럼 .app 밖에서 실행하면 켤 수 없다.
    pub available: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HelperStatus {
    /// `not_installed`, `ready`, `outdated`, `other_user`, `broken`, `not_loaded` 중 하나다.
    pub state: String,
    pub message: String,
    pub removable: bool,
}

fn enabled_cidrs(profile: &Profile) -> Vec<String> {
    profile
        .cidrs
        .iter()
        .filter(|c| c.enabled)
        .map(|c| c.cidr.clone())
        .collect()
}

/// Tauri 없이 테스트할 수 있는 앱 상태. `home`은 ssh 설정을 찾는 기준이다.
pub struct AppCore {
    config_dir: PathBuf,
    home: PathBuf,
    log: Arc<AppLog>,
    store_lock: Mutex<()>,
    engine: Arc<dyn Engine>,
    /// connect·disconnect·토글을 직렬화한다. await 동안 잡고 있으므로 비동기 잠금이다.
    op_lock: AsyncMutex<()>,
    /// 마지막으로 연결을 요청한 프로필. 끊은 뒤에도 트레이와 상태 표시를 위해 남긴다.
    active: Mutex<Option<String>>,
    /// 지금(또는 마지막) 연결을 시작한 쪽. 자동 연결이 시작한 연결만 자동으로 끊는다.
    started_by: Mutex<Option<Starter>>,
    /// macOS 언어. 앱 시작 때 한 번 정한다. 테스트에서는 한국어다.
    system_lang: Mutex<Lang>,
    /// 설정을 반영한 표시 언어. 트레이 루프가 자주 읽으므로 캐시하고, 설정을 저장하면 비운다.
    lang_cache: Mutex<Option<Lang>>,
}

impl AppCore {
    pub fn new(config_dir: PathBuf, home: PathBuf, log: Arc<AppLog>) -> Self {
        let engine = Arc::new(SessionEngine::new(home.clone(), log.clone()));
        Self::with_engine(config_dir, home, log, engine)
    }

    pub fn with_engine(
        config_dir: PathBuf,
        home: PathBuf,
        log: Arc<AppLog>,
        engine: Arc<dyn Engine>,
    ) -> Self {
        Self {
            config_dir,
            home,
            log,
            store_lock: Mutex::new(()),
            engine,
            op_lock: AsyncMutex::new(()),
            active: Mutex::new(None),
            started_by: Mutex::new(None),
            system_lang: Mutex::new(Lang::Ko),
            lang_cache: Mutex::new(None),
        }
    }

    pub fn set_system_lang(&self, lang: Lang) {
        *self.system_lang.lock().expect("언어 잠금이 오염되었습니다") = lang;
        *self.lang_cache.lock().expect("언어 잠금이 오염되었습니다") = None;
    }

    /// 화면·메뉴·알림·오류에 쓸 언어. 설정 파일을 읽지 못하면 macOS 언어를 쓴다.
    pub fn lang(&self) -> Lang {
        if let Some(lang) = *self.lang_cache.lock().expect("언어 잠금이 오염되었습니다") {
            return lang;
        }
        let pref = self.get_settings().map(|s| s.language).unwrap_or(LanguagePref::System);
        let lang = pref.resolve(*self.system_lang.lock().expect("언어 잠금이 오염되었습니다"));
        *self.lang_cache.lock().expect("언어 잠금이 오염되었습니다") = Some(lang);
        lang
    }

    fn store_path(&self) -> PathBuf {
        self.config_dir.join(PROFILES_FILE)
    }

    fn load_store(&self) -> Result<ProfileStore, AppError> {
        let path = self.store_path();
        let json = match fs::read_to_string(&path) {
            Ok(json) => json,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ProfileStore::new()),
            Err(source) => return Err(AppError::Io { path, source }),
        };
        ProfileStore::from_json(&json).map_err(|source| AppError::CorruptStore { path, source })
    }

    fn write_store(&self, store: &ProfileStore) -> Result<(), AppError> {
        store.validate()?;
        let path = self.store_path();
        let io_err = |source| AppError::Io {
            path: path.clone(),
            source,
        };
        fs::create_dir_all(&self.config_dir).map_err(io_err)?;
        let json = serde_json::to_string_pretty(store)
            .map_err(|e| AppError::Invalid(ProfileError::Json(e.to_string())))?;
        let tmp = self.config_dir.join(format!("{PROFILES_FILE}.tmp"));
        fs::write(&tmp, json).map_err(io_err)?;
        fs::rename(&tmp, &path).map_err(io_err)
    }

    fn settings_path(&self) -> PathBuf {
        self.config_dir.join(SETTINGS_FILE)
    }

    pub fn get_settings(&self) -> Result<AppSettings, AppError> {
        let path = self.settings_path();
        let json = match fs::read_to_string(&path) {
            Ok(json) => json,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AppSettings::default()),
            Err(source) => return Err(AppError::Io { path, source }),
        };
        serde_json::from_str(&json).map_err(|e| AppError::CorruptSettings {
            path,
            message: L10n::raw(e.to_string()),
        })
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), AppError> {
        settings.validate().map_err(AppError::InvalidSettings)?;
        if let Some(id) = settings
            .auto_connect
            .profile_id
            .as_deref()
            .filter(|_| settings.auto_connect.mode != AutoConnectMode::Off)
        {
            self.profile(id).map_err(|e| match e {
                AppError::NotFound(id) => AppError::InvalidSettings(L10n::new(
                    format!("자동 연결 프로필을 찾을 수 없습니다: {id}"),
                    format!("The auto-connect profile was not found: {id}"),
                )),
                other => other,
            })?;
        }
        let path = self.settings_path();
        let io_err = |source| AppError::Io {
            path: path.clone(),
            source,
        };
        fs::create_dir_all(&self.config_dir).map_err(io_err)?;
        let json = serde_json::to_string_pretty(settings)
            .map_err(|e| AppError::InvalidSettings(L10n::raw(e.to_string())))?;
        let tmp = self.config_dir.join(format!("{SETTINGS_FILE}.tmp"));
        fs::write(&tmp, json).map_err(io_err)?;
        fs::rename(&tmp, &path).map_err(io_err)?;
        *self.lang_cache.lock().expect("언어 잠금이 오염되었습니다") = None;
        self.log.push(Level::Info, SOURCE, "설정을 저장했습니다");
        Ok(())
    }

    /// 켜져 있는지는 LaunchAgent 파일이 있는지로 판단한다. 사용자가 파일을 지워도 화면이 맞는다.
    pub fn login_item_status(&self, exe: &Path) -> LoginItemStatus {
        let (available, reason) = match login_item::bundled_executable(exe) {
            Ok(_) => (true, None),
            Err(reason) => (false, Some(reason.get(self.lang()).to_string())),
        };
        LoginItemStatus {
            enabled: login_item::plist_path(&self.home).is_file(),
            available,
            reason,
        }
    }

    pub fn set_login_item(&self, exe: &Path, enabled: bool) -> Result<LoginItemStatus, AppError> {
        let path = login_item::plist_path(&self.home);
        if enabled {
            let exe = login_item::bundled_executable(exe).map_err(AppError::LoginItem)?;
            let io_err = |source| AppError::Io {
                path: path.clone(),
                source,
            };
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(io_err)?;
            }
            fs::write(&path, login_item::plist(exe)).map_err(io_err)?;
            self.log.push(Level::Info, SOURCE, &format!("로그인 시 자동 실행을 켰습니다: {}", path.display()));
        } else {
            match fs::remove_file(&path) {
                Ok(()) => {
                    self.log.push(Level::Info, SOURCE, "로그인 시 자동 실행을 껐습니다");
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(AppError::Io { path, source }),
            }
        }
        Ok(self.login_item_status(exe))
    }

    /// 온보딩을 아직 안 했고 프로필 파일을 읽었는데 비어 있을 때만 참이다.
    /// 프로필이 있는 기존 사용자나, 설정·프로필 파일을 읽지 못한 경우에는 띄우지 않는다.
    pub fn should_onboard(&self) -> bool {
        matches!(self.get_settings(), Ok(s) if !s.onboarding_done)
            && matches!(self.list_profiles(), Ok(profiles) if profiles.is_empty())
    }

    pub fn set_onboarding_done(&self, done: bool) -> Result<(), AppError> {
        let mut settings = self.get_settings()?;
        settings.onboarding_done = done;
        self.save_settings(&settings)
    }

    pub fn list_profiles(&self) -> Result<Vec<Profile>, AppError> {
        let _guard = self
            .store_lock
            .lock()
            .expect("프로필 잠금이 오염되었습니다");
        Ok(self.load_store()?.profiles)
    }

    /// 같은 id가 있으면 교체하고 없으면 끝에 추가한다.
    pub fn save_profile(&self, profile: Profile) -> Result<(), AppError> {
        let _guard = self
            .store_lock
            .lock()
            .expect("프로필 잠금이 오염되었습니다");
        let mut store = self.load_store()?;
        match store.profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(slot) => *slot = profile,
            None => store.profiles.push(profile),
        }
        self.write_store(&store)
    }

    pub fn delete_profile(&self, id: &str) -> Result<(), AppError> {
        let _guard = self
            .store_lock
            .lock()
            .expect("프로필 잠금이 오염되었습니다");
        let mut store = self.load_store()?;
        let before = store.profiles.len();
        store.profiles.retain(|p| p.id != id);
        if store.profiles.len() == before {
            return Err(AppError::NotFound(id.to_string()));
        }
        self.write_store(&store)?;
        // 자동 연결 대상이 사라진 설정은 저장할 수 없으므로, 여기서 자동 연결을 끈다.
        let mut settings = self.get_settings()?;
        if settings.auto_connect.profile_id.as_deref() == Some(id) {
            settings.auto_connect.mode = AutoConnectMode::Off;
            settings.auto_connect.profile_id = None;
            self.save_settings(&settings)?;
            self.warn(&format!("자동 연결 프로필 {id}을 지워 자동 연결을 껐습니다"));
        }
        Ok(())
    }

    fn profile(&self, id: &str) -> Result<Profile, AppError> {
        self.list_profiles()?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| AppError::NotFound(id.to_string()))
    }

    /// 프로필을 고쳐 저장하고 고친 결과를 돌려준다.
    fn update_profile(
        &self,
        id: &str,
        edit: impl FnOnce(&mut Profile) -> Result<(), AppError>,
    ) -> Result<Profile, AppError> {
        let _guard = self
            .store_lock
            .lock()
            .expect("프로필 잠금이 오염되었습니다");
        let mut store = self.load_store()?;
        let profile = store
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| AppError::NotFound(id.to_string()))?;
        edit(profile)?;
        let updated = profile.clone();
        self.write_store(&store)?;
        Ok(updated)
    }

    pub fn active_profile_id(&self) -> Option<String> {
        self.active.lock().expect("활성 프로필 잠금이 오염되었습니다").clone()
    }

    pub fn engine_state(&self) -> State {
        self.engine.state()
    }

    /// 연결 상태가 아니면 이전 값이 남아 있어도 `Pending`으로 본다.
    pub fn latency(&self) -> Latency {
        match self.engine.state() {
            State::Connected => self.engine.latency(),
            _ => Latency::Pending,
        }
    }

    /// 규칙이 걸려 있을 수 있는 상태에서만 경고를 낸다. 끊긴 뒤 남은 값은 보이지 않는다.
    pub fn pf_warning(&self) -> Option<L10n> {
        if self.engine.state().is_active() {
            self.engine.pf_warning()
        } else {
            None
        }
    }

    fn connected_params(&self, profile: &Profile) -> Result<ConnectParams, AppError> {
        let mut ssh = profile.ssh.clone();
        ssh.config_file = self.config_path(ssh.config_file.as_deref());
        Ok(ConnectParams {
            ssh,
            forwards: profile.forwards.clone(),
            cidrs: enabled_cidrs(profile),
            exclude: profile.exclude.clone(),
            dns: dns_params(profile)?,
            reconnect: self.get_settings()?.reconnect,
        })
    }

    /// 사용자가 직접 연결한다. 이 연결은 자동으로 끊지 않는다.
    pub async fn connect(&self, profile_id: &str) -> Result<(), AppError> {
        self.connect_as(profile_id, Starter::Manual).await
    }

    /// 한 번에 한 프로필만 연결한다. 이미 연결 중이면 먼저 끊는다.
    async fn connect_as(&self, profile_id: &str, starter: Starter) -> Result<(), AppError> {
        let _op = self.op_lock.lock().await;
        let profile = self.profile(profile_id)?;
        let params = self.connected_params(&profile)?;
        // 막힌 같은 프로필을 다시 연결할 때는 끊지 않는다. 끊으면 연결될 때까지 대역 트래픽이 샌다.
        let resume_blocked = matches!(self.engine.state(), State::Blocked { .. })
            && self.active_profile_id().as_deref() == Some(profile.id.as_str());
        if self.engine.state() != State::Disconnected && !resume_blocked {
            self.engine.disconnect().await;
        }
        *self.active.lock().expect("활성 프로필 잠금이 오염되었습니다") = Some(profile.id.clone());
        *self.started_by.lock().expect("연결 시작자 잠금이 오염되었습니다") = Some(starter);
        self.engine.set_lang(self.lang());
        self.engine
            .connect(params)
            .await
            .map_err(AppError::Engine)
    }

    pub async fn disconnect(&self) {
        let _op = self.op_lock.lock().await;
        *self.started_by.lock().expect("연결 시작자 잠금이 오염되었습니다") = None;
        self.engine.disconnect().await;
    }

    pub async fn helper_status(&self) -> Result<HelperStatus, AppError> {
        let report = self
            .engine
            .helper_report()
            .await
            .map_err(AppError::Helper)?;
        let state = report.state.name();
        Ok(HelperStatus {
            state: state.to_string(),
            message: report.message.get(self.lang()).to_string(),
            removable: state != "not_installed" && !self.engine.state().is_active(),
        })
    }

    pub async fn uninstall_helper(&self) -> Result<HelperStatus, AppError> {
        let _op = self.op_lock.lock().await;
        if self.engine.state().is_active() {
            return Err(AppError::HelperBusy);
        }
        self.engine.set_lang(self.lang());
        self.engine
            .uninstall_helper()
            .await
            .map_err(AppError::Helper)?;
        self.helper_status().await
    }

    pub fn started_by(&self) -> Option<Starter> {
        *self.started_by.lock().expect("연결 시작자 잠금이 오염되었습니다")
    }

    /// 자동 연결을 한 번 점검한다. `current`는 지금 확인한 네트워크(기본 경로가 없으면 `None`)이고,
    /// `previous`는 직전에 확인한 네트워크다. 확인한 네트워크로 `previous`를 갱신한 뒤에 동작하므로
    /// 연결이 실패해도 같은 네트워크에서 다시 시도하지 않는다.
    pub async fn auto_connect_step(
        &self,
        current: Option<&CurrentNetwork>,
        previous: &mut Option<CurrentNetwork>,
    ) -> Result<AutoOutcome, AppError> {
        let auto = self.get_settings()?.auto_connect;
        let action = network::decide(&DecideInput {
            mode: auto.mode,
            trusted: &auto.trusted,
            current,
            previous: previous.as_ref(),
            state: &self.engine.state(),
            started_by: self.started_by(),
        });
        let changed = current.is_some_and(|c| previous.as_ref().is_none_or(|p| !p.same_network(c)));
        if let Some(current) = current {
            *previous = Some(current.clone());
            if changed && auto.mode != AutoConnectMode::Off {
                let trust = if current.is_trusted(&auto.trusted) { "신뢰함" } else { "신뢰하지 않음" };
                let decision = match action {
                    AutoAction::Connect => "연결",
                    AutoAction::Disconnect => "연결 끊기",
                    AutoAction::None => "아무것도 하지 않음",
                };
                self.log.push(
                    Level::Info,
                    AUTO_SOURCE,
                    &format!(
                        "네트워크 확인: 게이트웨이 {} ({}), {trust} → {decision}",
                        current.gateway_ip, current.gateway_mac
                    ),
                );
            }
        }
        match action {
            AutoAction::None => Ok(AutoOutcome::Nothing),
            AutoAction::Connect => {
                let id = auto.profile_id.ok_or_else(|| {
                    AppError::InvalidSettings(L10n::new(
                        "자동 연결 프로필이 정해져 있지 않습니다",
                        "No auto-connect profile is set",
                    ))
                })?;
                let name = self.profile(&id)?.name;
                self.log.push(Level::Info, AUTO_SOURCE, &format!("자동 연결: {name}에 연결합니다"));
                self.connect_as(&id, Starter::Auto).await?;
                Ok(AutoOutcome::Connected { profile: name })
            }
            AutoAction::Disconnect => {
                self.log.push(Level::Info, AUTO_SOURCE, "신뢰 네트워크라 자동 연결로 시작한 연결을 끊습니다");
                self.disconnect().await;
                Ok(AutoOutcome::Disconnected)
            }
        }
    }

    pub async fn set_cidr_enabled(
        &self,
        profile_id: &str,
        cidr: &str,
        enabled: bool,
    ) -> Result<(), AppError> {
        let _op = self.op_lock.lock().await;
        let profile = self.update_profile(profile_id, |profile| {
            let entry = profile
                .cidrs
                .iter_mut()
                .find(|c| c.cidr == cidr)
                .ok_or_else(|| AppError::CidrNotFound {
                    profile_id: profile_id.to_string(),
                    cidr: cidr.to_string(),
                })?;
            entry.enabled = enabled;
            Ok(())
        })?;
        self.apply_enabled(&profile).await
    }

    pub async fn set_all_enabled(&self, profile_id: &str, enabled: bool) -> Result<(), AppError> {
        let _op = self.op_lock.lock().await;
        let profile = self.update_profile(profile_id, |profile| {
            for entry in &mut profile.cidrs {
                entry.enabled = enabled;
            }
            Ok(())
        })?;
        self.apply_enabled(&profile).await
    }

    /// 그 프로필이 연결 중일 때만 ssh를 건드리지 않고 규칙을 바꾼다.
    async fn apply_enabled(&self, profile: &Profile) -> Result<(), AppError> {
        let is_active = self.active_profile_id().as_deref() == Some(profile.id.as_str());
        if is_active && self.engine.state() != State::Disconnected {
            self.engine
                .set_enabled(enabled_cidrs(profile))
                .await
                .map_err(AppError::Engine)?;
        }
        Ok(())
    }

    pub fn get_status(&self) -> Result<Status, AppError> {
        let state = self.engine.state();
        let profile_id = self.active_profile_id();
        let cidrs = match &profile_id {
            Some(id) => match self.profile(id) {
                Ok(profile) => profile
                    .cidrs
                    .into_iter()
                    .map(|c| CidrStatus {
                        cidr: c.cidr,
                        enabled: c.enabled,
                    })
                    .collect(),
                Err(AppError::NotFound(_)) => Vec::new(),
                Err(e) => return Err(e),
            },
            None => Vec::new(),
        };
        let lang = self.lang();
        let latency = self.latency();
        let (name, message, reconnect_attempt, reconnect_max) = match state {
            State::Disconnected => ("disconnected", None, 0, 0),
            State::Connecting => ("connecting", None, 0, 0),
            State::Connected => ("connected", None, 0, 0),
            State::Reconnecting { attempt, max } => ("reconnecting", None, attempt, max),
            State::Blocked { message } => ("blocked", Some(message.get(lang).to_string()), 0, 0),
            State::Error { message } => ("error", Some(message.get(lang).to_string()), 0, 0),
        };
        Ok(Status {
            state: name.to_string(),
            profile_id,
            message,
            reconnect_attempt,
            reconnect_max,
            cidrs,
            latency_ms: latency.ms(),
            latency_state: latency.name().to_string(),
            pf_warning: self.pf_warning().map(|w| w.get(lang).to_string()),
        })
    }

    pub fn reset_traffic(&self) {
        self.engine.reset_traffic();
    }

    pub fn get_traffic(&self) -> Vec<Traffic> {
        self.engine
            .snapshot()
            .into_iter()
            .map(|b| Traffic {
                cidr: b.cidr,
                bytes_out: b.bytes_out,
                bytes_in: b.bytes_in,
                active: b.active,
                total: b.total,
                hosts: b
                    .hosts
                    .into_iter()
                    .map(|h| HostTraffic {
                        ip: h.ip,
                        name: h.name,
                        bytes_out: h.bytes_out,
                        bytes_in: h.bytes_in,
                        active: h.active,
                        total: h.total,
                    })
                    .collect(),
                untracked: b.untracked,
            })
            .collect()
    }

    pub fn report_error(&self, message: &str) {
        self.log.push(Level::Error, SOURCE, message);
    }

    pub fn log_line(&self, level: Level, source: &str, message: &str) {
        self.log.push(level, source, message);
    }

    pub fn get_logs(&self, since_seq: u64) -> Vec<LogEntry> {
        self.log.since(since_seq)
    }

    /// 실행 시점의 `$HOME/.ssh/config`에서 호스트 별칭을 읽는다.
    /// 파일이 없거나 읽을 수 없으면 경고를 남기고 빈 목록을 돌려준다.
    pub fn list_ssh_hosts(&self, config_file: Option<&str>) -> Vec<String> {
        let ssh_dir = self.home.join(".ssh");
        let file = self
            .config_path(config_file)
            .map(PathBuf::from)
            .unwrap_or_else(|| ssh_dir.join("config"));
        let mut hosts = Vec::new();
        self.collect_hosts(&ssh_dir, &file, 0, &mut hosts);
        hosts
    }

    /// 프로필의 설정 파일 값을 ssh에 넘길 경로로 바꾼다. 비었거나 기본 경로(~/.ssh/config)면
    /// None을 돌려준다. `-F`를 주면 ssh가 /etc/ssh/ssh_config를 읽지 않으므로 기본 경로에는 붙이지 않는다.
    pub fn config_path(&self, config_file: Option<&str>) -> Option<String> {
        let raw = config_file.map(str::trim).filter(|c| !c.is_empty())?;
        let path = self.expand_home(raw);
        if path == self.home.join(".ssh/config") {
            return None;
        }
        Some(path.to_string_lossy().into_owned())
    }

    /// `ssh -G`로 별칭에 실제 적용되는 사용자·포트·키 파일·ProxyJump를 구한다.
    /// 별칭이 비어 있으면 어떤 Host 블록에도 걸리지 않는 ssh 기본값을 돌려준다.
    pub async fn resolve_ssh_host(
        &self,
        alias: &str,
        config_file: Option<&str>,
    ) -> Result<HostDefaults, AppError> {
        let ssh = Path::new(SSH_PATH);
        let config = self.config_path(config_file);
        let baseline_args = ssh_args::query_args(config.as_deref(), ssh_args::BASELINE_PROBE_HOST)
            .map_err(|e| AppError::SshConfig(e.localize()))?;
        let baseline = ssh_jumper_engine::ssh::query_config(ssh, &baseline_args)
            .await
            .map_err(AppError::SshConfig)?;
        let dump = if alias.trim().is_empty() {
            baseline.clone()
        } else {
            let args = ssh_args::query_args(config.as_deref(), alias.trim())
                .map_err(|e| AppError::SshConfig(e.localize()))?;
            ssh_jumper_engine::ssh::query_config(ssh, &args)
                .await
                .map_err(AppError::SshConfig)?
        };
        Ok(ssh_args::host_defaults(&dump, &baseline, |f| {
            self.expand_home(f).is_file()
        }))
    }

    /// SSH 서버에 접속해 라우팅 표를 읽고 대역 후보를 돌려준다. 저장 전 초안의 접속 정보로도 부를 수 있다.
    pub async fn suggest_routes(&self, ssh: &SshConfig) -> Result<Vec<RouteCandidate>, AppError> {
        let mut ssh = ssh.clone();
        ssh.config_file = self.config_path(ssh.config_file.as_deref());
        let args = ssh_args::remote_command_args(&ssh, routes::REMOTE_ROUTES_COMMAND)
            .map_err(|e| AppError::RemoteRoutes(e.localize()))?;
        let out = ssh_jumper_engine::ssh::run_remote(Path::new(SSH_PATH), &args, REMOTE_TIMEOUT)
            .await
            .map_err(AppError::RemoteRoutes)?;
        Ok(routes::parse_routes(&out))
    }

    /// 터널은 열지 않고 접속과 인증만 확인한다. 실제 연결과 같은 BatchMode 옵션을 써서,
    /// 여기서 통과하면 연결할 때 암호·호스트 키 질문으로 막히지 않는다.
    pub async fn test_connection(&self, ssh: &SshConfig) -> Result<(), AppError> {
        let mut ssh = ssh.clone();
        ssh.config_file = self.config_path(ssh.config_file.as_deref());
        let args = ssh_args::remote_command_args(&ssh, CONNECTION_TEST_COMMAND)
            .map_err(|e| AppError::ConnectionTest(e.localize()))?;
        match ssh_jumper_engine::ssh::run_remote(Path::new(SSH_PATH), &args, REMOTE_TIMEOUT).await {
            Ok(_) => {
                self.log.push(Level::Info, SOURCE, &format!("연결 테스트 성공: {}", ssh.host));
                Ok(())
            }
            Err(e) => {
                self.warn(&format!("연결 테스트 실패: {}: {}", ssh.host, e.ko));
                Err(AppError::ConnectionTest(e))
            }
        }
    }

    /// `~/.ssh`에서 같은 이름의 `.pub`이 있는 파일을 키 파일 후보로 돌려준다.
    pub fn list_identity_files(&self) -> Vec<String> {
        let ssh_dir = self.home.join(".ssh");
        let entries = match fs::read_dir(&ssh_dir) {
            Ok(entries) => entries,
            Err(e) => {
                self.warn(&format!("{} 목록을 읽지 못했습니다: {e}", ssh_dir.display()));
                return Vec::new();
            }
        };
        let mut keys: Vec<String> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| !name.ends_with(".pub") && ssh_dir.join(format!("{name}.pub")).is_file())
            .filter(|name| ssh_dir.join(name).is_file())
            .map(|name| format!("~/.ssh/{name}"))
            .collect();
        keys.sort();
        keys
    }

    fn expand_home(&self, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(path),
        }
    }

    fn warn(&self, message: &str) {
        self.log.push(Level::Warn, SOURCE, message);
    }

    fn collect_hosts(&self, ssh_dir: &Path, file: &Path, depth: usize, hosts: &mut Vec<String>) {
        if depth > MAX_INCLUDE_DEPTH {
            self.warn(&format!(
                "Include 깊이가 {MAX_INCLUDE_DEPTH}를 넘어 건너뜁니다: {}",
                file.display()
            ));
            return;
        }
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) => {
                self.warn(&format!(
                    "ssh 설정을 읽을 수 없습니다 ({}): {e}",
                    file.display()
                ));
                return;
            }
        };
        let parsed = ssh_config::parse(&text);
        for host in parsed.hosts {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        for include in parsed.includes {
            for path in self.expand_include(ssh_dir, &include) {
                self.collect_hosts(ssh_dir, &path, depth + 1, hosts);
            }
        }
    }

    /// 상대 경로는 ssh 폴더 기준이다. 와일드카드는 마지막 파일 이름에만 지원한다.
    fn expand_include(&self, ssh_dir: &Path, pattern: &str) -> Vec<PathBuf> {
        let path = match pattern.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => ssh_dir.join(pattern),
        };
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            self.warn(&format!("Include 경로를 해석할 수 없습니다: {pattern}"));
            return Vec::new();
        };
        let dir = path.parent().unwrap_or(ssh_dir).to_path_buf();
        if dir.to_string_lossy().contains(['*', '?']) {
            self.warn(&format!(
                "디렉터리 이름의 와일드카드는 지원하지 않습니다: {pattern}"
            ));
            return Vec::new();
        }
        if !name.contains(['*', '?']) {
            return vec![path];
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                self.warn(&format!(
                    "Include 폴더를 읽을 수 없습니다 ({}): {e}",
                    dir.display()
                ));
                return Vec::new();
            }
        };
        let mut matched: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| ssh_config::wildcard_match(&name, n))
                    && entry.path().is_file()
            })
            .map(|entry| entry.path())
            .collect();
        matched.sort();
        matched
    }
}

/// 도메인이 없으면 DNS를 쓰지 않는다. 이름은 소문자로 맞춘다.
fn dns_params(profile: &Profile) -> Result<Option<DnsParams>, ProfileError> {
    let Some(config) = profile.dns.as_ref().filter(|c| !c.domains.is_empty()) else {
        return Ok(None);
    };
    let domains = config
        .domains
        .iter()
        .map(|d| dns::validate_domain(d))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(DnsParams {
        server: dns::parse_server(&config.server)?,
        domains,
    }))
}
