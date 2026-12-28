use ssh_jumper_core::i18n::{L10n, Localize};
use ssh_jumper_core::logbuf::LogEntry;
use ssh_jumper_core::network::CurrentNetwork;
use ssh_jumper_core::profile::{Profile, SshConfig};
use ssh_jumper_core::routes::RouteCandidate;
use ssh_jumper_core::settings::AppSettings;
use ssh_jumper_core::ssh_args::HostDefaults;
use tauri::{AppHandle, State};

use crate::app_core::{AppCore, HelperStatus, LoginItemStatus, Status, Traffic};

/// 프런트엔드에 돌려줄 오류 문구. 표시 언어는 호출 시점의 설정을 따른다.
fn user_message(core: &AppCore, error: impl Localize) -> String {
    error.localize().get(core.lang()).to_string()
}

#[tauri::command]
pub fn list_profiles(core: State<'_, AppCore>) -> Result<Vec<Profile>, String> {
    core.list_profiles().map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn save_profile(core: State<'_, AppCore>, profile: Profile) -> Result<(), String> {
    core.save_profile(profile).map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn delete_profile(core: State<'_, AppCore>, id: String) -> Result<(), String> {
    core.delete_profile(&id).map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn list_ssh_hosts(core: State<'_, AppCore>, config_file: Option<String>) -> Vec<String> {
    core.list_ssh_hosts(config_file.as_deref())
}

#[tauri::command]
pub fn list_identity_files(core: State<'_, AppCore>) -> Vec<String> {
    core.list_identity_files()
}

#[tauri::command]
pub async fn resolve_ssh_host(
    core: State<'_, AppCore>,
    alias: String,
    config_file: Option<String>,
) -> Result<HostDefaults, String> {
    core.resolve_ssh_host(&alias, config_file.as_deref())
        .await
        .map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub async fn suggest_routes(
    core: State<'_, AppCore>,
    ssh: SshConfig,
) -> Result<Vec<RouteCandidate>, String> {
    core.suggest_routes(&ssh).await.map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub async fn test_connection(core: State<'_, AppCore>, ssh: SshConfig) -> Result<(), String> {
    core.test_connection(&ssh).await.map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn get_logs(core: State<'_, AppCore>, since_seq: u64) -> Vec<LogEntry> {
    core.get_logs(since_seq)
}

#[tauri::command]
pub async fn connect(core: State<'_, AppCore>, profile_id: String) -> Result<(), String> {
    core.connect(&profile_id).await.map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub async fn disconnect(core: State<'_, AppCore>) -> Result<(), String> {
    core.disconnect().await;
    Ok(())
}

#[tauri::command]
pub async fn set_cidr_enabled(
    core: State<'_, AppCore>,
    profile_id: String,
    cidr: String,
    enabled: bool,
) -> Result<(), String> {
    core.set_cidr_enabled(&profile_id, &cidr, enabled)
        .await
        .map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub async fn set_all_enabled(
    core: State<'_, AppCore>,
    profile_id: String,
    enabled: bool,
) -> Result<(), String> {
    core.set_all_enabled(&profile_id, enabled)
        .await
        .map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn get_status(core: State<'_, AppCore>) -> Result<Status, String> {
    core.get_status().map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn get_traffic(core: State<'_, AppCore>) -> Vec<Traffic> {
    core.get_traffic()
}

#[tauri::command]
pub fn reset_traffic(core: State<'_, AppCore>) {
    core.reset_traffic();
}

#[tauri::command]
pub fn get_settings(core: State<'_, AppCore>) -> Result<AppSettings, String> {
    core.get_settings().map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub fn save_settings(core: State<'_, AppCore>, settings: AppSettings) -> Result<(), String> {
    core.save_settings(&settings).map_err(|e| user_message(&core, e))
}

fn current_exe(core: &AppCore) -> Result<std::path::PathBuf, String> {
    std::env::current_exe().map_err(|e| {
        L10n::new(
            format!("실행 파일 위치를 확인하지 못했습니다: {e}"),
            format!("Could not determine the executable location: {e}"),
        )
        .get(core.lang())
        .to_string()
    })
}

#[tauri::command]
pub fn get_login_item(core: State<'_, AppCore>) -> Result<LoginItemStatus, String> {
    Ok(core.login_item_status(&current_exe(&core)?))
}

#[tauri::command]
pub fn set_login_item(core: State<'_, AppCore>, enabled: bool) -> Result<LoginItemStatus, String> {
    core.set_login_item(&current_exe(&core)?, enabled)
        .map_err(|e| user_message(&core, e))
}

/// 설정과 macOS 언어를 반영한 표시 언어(`ko` 또는 `en`).
#[tauri::command]
pub fn get_language(core: State<'_, AppCore>) -> &'static str {
    core.lang().code()
}

/// 지금 네트워크. 기본 경로가 없거나 게이트웨이 MAC을 아직 모르면 `None`이다.
#[tauri::command]
pub async fn get_current_network(core: State<'_, AppCore>) -> Result<Option<CurrentNetwork>, String> {
    match crate::netinfo::current_network().await {
        Ok(network) => Ok(Some(network)),
        Err(e) if e.is_unavailable() => Ok(None),
        Err(e) => Err(user_message(&core, e)),
    }
}

#[tauri::command]
pub fn should_onboard(core: State<'_, AppCore>) -> bool {
    core.should_onboard()
}

#[tauri::command]
pub fn set_onboarding_done(core: State<'_, AppCore>, done: bool) -> Result<(), String> {
    core.set_onboarding_done(done).map_err(|e| user_message(&core, e))
}

/// tauri.conf.json의 버전. 릴리스 스크립트가 모든 매니페스트의 버전을 같게 맞춘다.
#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub async fn get_helper_status(core: State<'_, AppCore>) -> Result<HelperStatus, String> {
    core.helper_status().await.map_err(|e| user_message(&core, e))
}

#[tauri::command]
pub async fn uninstall_helper(core: State<'_, AppCore>) -> Result<HelperStatus, String> {
    core.uninstall_helper().await.map_err(|e| user_message(&core, e))
}
