//! 네트워크 헬퍼의 상태 판정과 설치·교체·제거. 관리자 권한은 [`PrivilegedRunner`]만 쓴다.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ssh_jumper_core::daemon::{self, DaemonPaths, DiskState};
use ssh_jumper_core::i18n::{L10n, Lang};
use ssh_jumper_core::launch;
use ssh_jumper_core::logbuf::Level;

use crate::logfile::AppLog;
use crate::session::BoxFuture;

const OSASCRIPT_PATH: &str = "/usr/bin/osascript";
const LAUNCHCTL_PATH: &str = "/bin/launchctl";
/// `launchctl print`가 job을 찾지 못했을 때의 종료 코드.
const NOT_LOADED_CODE: i32 = 113;
const SOURCE: &str = "helper";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminError {
    Canceled,
    /// 표준 오류 원문 또는 실행 실패 사유.
    Failed(String),
}

pub trait PrivilegedRunner: Send + Sync + 'static {
    fn run_admin<'a>(
        &'a self,
        script: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AdminError>>;
    fn is_loaded(&self) -> BoxFuture<'_, Result<bool, L10n>>;
}

pub struct SystemRunner;

impl PrivilegedRunner for SystemRunner {
    fn run_admin<'a>(
        &'a self,
        script: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AdminError>> {
        Box::pin(async move {
            let args = launch::admin_shell_args(script, prompt)
                .map_err(|e| AdminError::Failed(e.en))?;
            let output = tokio::process::Command::new(OSASCRIPT_PATH)
                .args(args)
                .output()
                .await
                .map_err(|e| AdminError::Failed(format!("{OSASCRIPT_PATH}: {e}")))?;
            if output.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            Err(if stderr.contains("-128") || stderr.contains("User canceled") {
                AdminError::Canceled
            } else {
                AdminError::Failed(stderr.to_string())
            })
        })
    }

    fn is_loaded(&self) -> BoxFuture<'_, Result<bool, L10n>> {
        Box::pin(async move {
            let output = tokio::process::Command::new(LAUNCHCTL_PATH)
                .arg("print")
                .arg(format!("system/{}", daemon::LABEL))
                .output()
                .await
                .map_err(|e| {
                    L10n::new(
                        format!("launchctl을 실행하지 못했습니다: {e}"),
                        format!("Could not run launchctl: {e}"),
                    )
                })?;
            match output.status.code() {
                Some(0) => Ok(true),
                Some(NOT_LOADED_CODE) => Ok(false),
                _ => {
                    let status = output.status;
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let stderr = stderr.trim();
                    Err(L10n::new(
                        format!("헬퍼가 로드되어 있는지 확인하지 못했습니다({status}): {stderr}"),
                        format!("Could not check whether the helper is loaded ({status}): {stderr}"),
                    ))
                }
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperState {
    NotInstalled,
    Ready,
    Outdated,
    OtherUser { uid: u32 },
    Broken { reason: L10n },
    NotLoaded,
}

impl HelperState {
    pub fn name(&self) -> &'static str {
        match self {
            HelperState::NotInstalled => "not_installed",
            HelperState::Ready => "ready",
            HelperState::Outdated => "outdated",
            HelperState::OtherUser { .. } => "other_user",
            HelperState::Broken { .. } => "broken",
            HelperState::NotLoaded => "not_loaded",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperReport {
    pub state: HelperState,
    pub message: L10n,
}

pub fn install_prompt() -> L10n {
    L10n::new(
        "ssh-jumper가 네트워크 헬퍼를 설치합니다. 대역과 DNS 연결에 필요하며, 설치한 뒤에는 연결할 때 암호를 묻지 않습니다.",
        "ssh-jumper will install its network helper. Ranges and DNS need it. After this, connecting does not ask for a password.",
    )
}

pub fn replace_prompt(reason: &L10n) -> L10n {
    L10n::new(
        format!(
            "ssh-jumper가 이미 설치된 네트워크 헬퍼를 교체합니다. 사유: {}. 앱을 업데이트하거나 다시 설치한 적이 없다면 취소하세요.",
            reason.ko
        ),
        format!(
            "ssh-jumper will replace the network helper that is already installed. Reason: {}. Cancel if you did not update or reinstall the app.",
            reason.en
        ),
    )
}

pub fn uninstall_prompt() -> L10n {
    L10n::new(
        "ssh-jumper가 네트워크 헬퍼를 제거합니다.",
        "ssh-jumper will remove its network helper.",
    )
}

fn turned_off_hint() -> L10n {
    L10n::new(
        "시스템 설정에서 '로그인 항목'을 찾아 백그라운드 항목의 com.sshjumper.helper가 꺼져 있으면 켠 뒤 다시 연결하세요",
        "In System Settings, search for Login Items and turn on com.sshjumper.helper under background items if it is off, then connect again",
    )
}

pub struct HelperInstaller {
    paths: DaemonPaths,
    bundled_helper: PathBuf,
    uid: u32,
    replace_outdated: bool,
    runner: Arc<dyn PrivilegedRunner>,
    log: Arc<AppLog>,
    lang: Mutex<Lang>,
}

impl HelperInstaller {
    pub fn new(
        paths: DaemonPaths,
        bundled_helper: PathBuf,
        uid: u32,
        replace_outdated: bool,
        runner: Arc<dyn PrivilegedRunner>,
        log: Arc<AppLog>,
    ) -> Self {
        Self {
            paths,
            bundled_helper,
            uid,
            replace_outdated,
            runner,
            log,
            lang: Mutex::new(Lang::Ko),
        }
    }

    /// 암호 창 문구의 언어.
    pub fn set_lang(&self, lang: Lang) {
        *self.lang.lock().expect("언어 잠금이 오염되었습니다") = lang;
    }

    fn lang(&self) -> Lang {
        *self.lang.lock().expect("언어 잠금이 오염되었습니다")
    }

    /// 헬퍼 실행 파일 두 개를 통째로 읽으므로 async 실행기 밖에서 판정한다.
    async fn disk_state(&self) -> Result<DiskState, L10n> {
        let paths = self.paths.clone();
        let bundled = self.bundled_helper.clone();
        let uid = self.uid;
        tokio::task::spawn_blocking(move || daemon::inspect(&paths, &bundled, uid))
            .await
            .map_err(|e| {
                L10n::new(
                    format!("헬퍼 설치 상태를 확인하지 못했습니다: {e}"),
                    format!("Could not check the helper installation: {e}"),
                )
            })?
    }

    pub async fn state(&self) -> Result<HelperState, L10n> {
        Ok(match self.disk_state().await? {
            DiskState::NotInstalled => HelperState::NotInstalled,
            DiskState::Ready if self.runner.is_loaded().await? => HelperState::Ready,
            DiskState::Ready => HelperState::NotLoaded,
            DiskState::Outdated => HelperState::Outdated,
            DiskState::OtherUser { uid } => HelperState::OtherUser { uid },
            DiskState::Broken { reason } => HelperState::Broken { reason },
        })
    }

    pub async fn report(&self) -> Result<HelperReport, L10n> {
        let state = self.state().await?;
        let message = self.message(&state);
        Ok(HelperReport { state, message })
    }

    fn message(&self, state: &HelperState) -> L10n {
        match state {
            HelperState::NotInstalled => L10n::new(
                "설치되어 있지 않습니다. 대역이나 DNS 프로필을 연결할 때 설치합니다.",
                "Not installed. The app installs it when you connect a profile with ranges or DNS.",
            ),
            HelperState::Ready => L10n::new("설치되어 있습니다.", "Installed."),
            HelperState::Outdated if self.replace_outdated => L10n::new(
                "설치된 헬퍼가 이 앱의 헬퍼와 다릅니다. 다음에 대역이나 DNS 프로필을 연결할 때 교체합니다.",
                "The installed helper differs from the helper in this app. The app replaces it the next time you connect a profile with ranges or DNS.",
            ),
            HelperState::Outdated => L10n::new(
                "설치된 헬퍼가 이 앱의 헬퍼와 다릅니다. .app 밖에서 실행한 빌드는 교체하지 않습니다.",
                "The installed helper differs from the helper in this app. A build that runs outside the .app does not replace it.",
            ),
            HelperState::OtherUser { uid } => L10n::new(
                format!("다른 사용자(uid {uid})용으로 설치되어 있습니다. 이 계정에서 대역이나 DNS 프로필을 연결하면 교체할지 묻습니다."),
                format!("Installed for another user (uid {uid}). When you connect a profile with ranges or DNS from this account, the app asks to replace it."),
            ),
            HelperState::Broken { reason } => L10n::new(
                format!("설치 상태가 올바르지 않습니다: {}. 다음 연결 때 다시 설치합니다.", reason.ko),
                format!("The installation is not valid: {}. The app installs it again on the next connection.", reason.en),
            ),
            HelperState::NotLoaded => {
                let hint = turned_off_hint();
                L10n::new(
                    format!("설치되어 있지만 꺼져 있습니다. {}", hint.ko),
                    format!("Installed but turned off. {}", hint.en),
                )
            }
        }
    }

    /// 헬퍼를 접속할 수 있는 상태로 만든다. 소켓 활성화에서는 접속이 헬퍼를 띄우므로 소켓에는 접속하지 않는다.
    pub async fn ensure(&self) -> Result<(), L10n> {
        let reason = match self.state().await? {
            HelperState::Ready => return Ok(()),
            HelperState::NotInstalled => None,
            HelperState::Outdated => {
                if !self.replace_outdated && self.runner.is_loaded().await? {
                    self.log.push(
                        Level::Warn,
                        SOURCE,
                        "설치된 헬퍼가 이 빌드와 다르지만 .app 밖에서 실행해 교체하지 않습니다",
                    );
                    return Ok(());
                }
                Some(L10n::new(
                    "설치된 헬퍼가 이 앱에 들어 있는 헬퍼와 다릅니다",
                    "The installed helper differs from the helper inside this app",
                ))
            }
            HelperState::OtherUser { uid } => Some(L10n::new(
                format!("다른 사용자(uid {uid})용으로 설치되어 있습니다. 교체하면 그 사용자의 연결이 끊깁니다"),
                format!("It is installed for another user (uid {uid}). Replacing it disconnects that user"),
            )),
            HelperState::Broken { reason } => Some(reason),
            HelperState::NotLoaded => Some(L10n::new(
                "헬퍼가 꺼져 있습니다",
                "The helper is turned off",
            )),
        };
        let prompt = reason.as_ref().map_or_else(install_prompt, replace_prompt);
        let script = daemon::install_script(&self.paths, &self.bundled_helper, self.uid)?;
        match self.runner.run_admin(&script, prompt.get(self.lang())).await {
            Ok(()) => match self.state().await? {
                HelperState::Ready => Ok(()),
                state => Err(L10n::caused_by(
                    L10n::new(
                        "헬퍼를 설치했지만 준비되지 않았습니다",
                        "The helper was installed but is not ready",
                    ),
                    &self.message(&state),
                )),
            },
            Err(AdminError::Canceled) => Err(L10n::new(
                "관리자 암호 입력이 취소되었습니다. 대역과 DNS를 쓰려면 관리자가 헬퍼 설치를 한 번 승인해야 합니다",
                "The administrator password prompt was canceled. An administrator must approve the helper installation once to use ranges and DNS",
            )),
            Err(AdminError::Failed(detail)) => {
                // 다시 읽기에 실패해도 설치 실패의 원문을 잃지 않는다.
                let prefix = match self.state().await {
                    Ok(HelperState::NotLoaded) => turned_off_hint(),
                    _ => L10n::new("헬퍼를 설치하지 못했습니다", "Could not install the helper"),
                };
                Err(L10n::caused_by(prefix, &L10n::raw(detail)))
            }
        }
    }

    pub async fn uninstall(&self) -> Result<(), L10n> {
        if self.disk_state().await? == DiskState::NotInstalled && !self.runner.is_loaded().await? {
            return Ok(());
        }
        let script = daemon::uninstall_script(&self.paths)?;
        let prompt = uninstall_prompt();
        match self.runner.run_admin(&script, prompt.get(self.lang())).await {
            Ok(()) => {}
            Err(AdminError::Canceled) => {
                return Err(L10n::new(
                    "관리자 암호 입력이 취소되었습니다. 헬퍼를 제거하지 않았습니다",
                    "The administrator password prompt was canceled. The helper was not removed",
                ));
            }
            Err(AdminError::Failed(detail)) => {
                return Err(L10n::caused_by(
                    L10n::new("헬퍼를 제거하지 못했습니다", "Could not remove the helper"),
                    &L10n::raw(detail),
                ));
            }
        }
        if self.disk_state().await? != DiskState::NotInstalled || self.runner.is_loaded().await? {
            return Err(L10n::new(
                "제거한 뒤에도 헬퍼가 남아 있습니다",
                "The helper is still present after removal",
            ));
        }
        Ok(())
    }
}
