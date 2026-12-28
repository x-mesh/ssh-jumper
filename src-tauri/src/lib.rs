use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{Manager, RunEvent, WindowEvent};

pub mod app_core;
pub mod auto_connect;
pub mod commands;
pub mod helper_install;
pub mod logfile;
pub mod netinfo;
pub mod session;
pub mod tray;
mod tray_menu;

use app_core::AppCore;
use logfile::AppLog;

fn log_path(home: &std::path::Path) -> PathBuf {
    home.join("Library/Logs/ssh-jumper/ssh-jumper.log")
}

/// macOS 기본 설정의 첫 언어. Finder나 LaunchAgent로 띄우면 `LANG`이 비어 있을 수 있어 NSLocale에서 읽는다.
fn system_lang() -> ssh_jumper_core::i18n::Lang {
    let preferred = objc2_foundation::NSLocale::preferredLanguages();
    let first = preferred.firstObject().map(|s| s.to_string()).unwrap_or_default();
    ssh_jumper_core::i18n::Lang::from_tag(&first)
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME 환경 변수가 없습니다")?);
            let config_dir = app.path().app_config_dir()?;
            let log = Arc::new(AppLog::open(&log_path(&home)));
            let core = AppCore::new(config_dir, home, log);
            core.set_system_lang(system_lang());
            app.manage(core);
            app.manage(ShutdownDone(AtomicBool::new(false)));
            tray::init(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if let Err(e) = window.hide() {
                    window
                        .app_handle()
                        .state::<AppCore>()
                        .report_error(&format!("창을 숨기지 못했습니다: {e}"));
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_profiles,
            commands::save_profile,
            commands::delete_profile,
            commands::list_ssh_hosts,
            commands::resolve_ssh_host,
            commands::suggest_routes,
            commands::test_connection,
            commands::list_identity_files,
            commands::get_logs,
            commands::connect,
            commands::disconnect,
            commands::set_cidr_enabled,
            commands::set_all_enabled,
            commands::get_status,
            commands::get_traffic,
            commands::reset_traffic,
            commands::get_settings,
            commands::save_settings,
            commands::get_login_item,
            commands::set_login_item,
            commands::get_language,
            commands::get_current_network,
            commands::should_onboard,
            commands::set_onboarding_done,
            commands::app_version,
            commands::get_helper_status,
            commands::uninstall_helper,
        ])
        .build(tauri::generate_context!())
        .expect("Tauri 앱 빌드에 실패했습니다");

    app.run(|app, event| {
        // 창은 보이지 않게 시작하고 메뉴 막대에서 연다. 처음 설치한 사용자는 그걸 모르니 온보딩 창을 먼저 띄운다.
        if let RunEvent::Ready = event
            && app.state::<AppCore>().should_onboard()
        {
            tray::show_window(app);
        }
        if let RunEvent::ExitRequested { code, api, .. } = event {
            let done = app.state::<ShutdownDone>();
            if !done.0.swap(true, Ordering::SeqCst) {
                // 규칙을 비우고 ssh를 끝낸 뒤에 종료한다.
                api.prevent_exit();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    app.state::<AppCore>().disconnect().await;
                    app.exit(code.unwrap_or(0));
                });
            }
        }
    });
}

struct ShutdownDone(AtomicBool);
