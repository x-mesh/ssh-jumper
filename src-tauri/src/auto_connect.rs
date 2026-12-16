//! 네트워크를 주기적으로 확인해 자동으로 연결하거나 끊는다. 판단은 `AppCore::auto_connect_step`이 한다.

use std::time::Duration;

use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::network::CurrentNetwork;
use ssh_jumper_core::notice::{self, Notice};
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::app_core::{AppCore, AutoOutcome};
use crate::netinfo;

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const SOURCE: &str = "auto";

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let core = app.state::<AppCore>();
        let mut previous: Option<CurrentNetwork> = None;
        // 같은 문제를 5초마다 되풀이해 남기지 않는다.
        let mut last_problem: Option<String> = None;
        let mut last_error: Option<String> = None;
        loop {
            let current = match netinfo::current_network().await {
                Ok(current) => {
                    last_problem = None;
                    Some(current)
                }
                Err(e) => {
                    let message = e.to_string();
                    if last_problem.as_ref() != Some(&message) {
                        let level = if e.is_unavailable() { Level::Debug } else { Level::Warn };
                        core.log_line(level, SOURCE, &format!("네트워크를 확인하지 못했습니다: {message}"));
                        last_problem = Some(message);
                    }
                    None
                }
            };
            match core.auto_connect_step(current.as_ref(), &mut previous).await {
                Ok(outcome) => {
                    last_error = None;
                    if outcome != AutoOutcome::Nothing {
                        notify(&app, &core, &outcome);
                    }
                }
                Err(e) => {
                    let message = e.to_string();
                    if last_error.as_ref() != Some(&message) {
                        core.report_error(&format!("자동 연결에 실패했습니다: {message}"));
                        last_error = Some(message);
                    }
                }
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
}

fn notify(app: &AppHandle, core: &AppCore, outcome: &AutoOutcome) {
    let enabled = match core.get_settings() {
        Ok(settings) => settings.notify,
        Err(e) => {
            core.report_error(&format!("알림 설정을 읽지 못해 알리지 않습니다: {e}"));
            return;
        }
    };
    if !enabled {
        return;
    }
    let lang = core.lang();
    let Notice { title, body } = match outcome {
        AutoOutcome::Connected { profile } => notice::auto_connect(profile, lang),
        AutoOutcome::Disconnected => notice::auto_disconnect(lang),
        AutoOutcome::Nothing => return,
    };
    if let Err(e) = app.notification().builder().title(&title).body(&body).show() {
        core.report_error(&format!("알림을 보내지 못했습니다: {e}"));
    }
}
