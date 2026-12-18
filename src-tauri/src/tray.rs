use std::sync::Mutex;
use std::time::Duration;

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::notice;
use ssh_jumper_core::profile::Profile;
use ssh_jumper_core::state::State;
use ssh_jumper_core::tray_model::{self, Command, ItemKind, MenuItem as ModelItem};
use tauri::image::Image;
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::app_core::{AppCore, AppError};
use crate::tray_menu;

const TRAY_ID: &str = "main";
const MAIN_WINDOW: &str = "main";
/// 프런트엔드 `src/main.ts`가 같은 이름으로 듣는다.
const EVENT_NEW_PROFILE: &str = "tray:new-profile";
const POLL_INTERVAL: Duration = Duration::from_millis(500);

pub struct TrayState {
    tray: TrayIcon,
    icon_on: Image<'static>,
    icon_off: Image<'static>,
    last_connected: Mutex<bool>,
    last_state: Mutex<State>,
    last: Mutex<Vec<ModelItem>>,
    last_error: Mutex<Option<String>>,
    /// 마지막으로 본 pf 경고. 새로 생기거나 바뀔 때만 알린다.
    last_pf_warning: Mutex<Option<L10n>>,
}

pub fn init(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let items = current_items(app).unwrap_or_else(|_| tray_model::build(&State::Disconnected, &[], None, app.state::<AppCore>().lang()));
    let icon_on = app
        .default_window_icon()
        .cloned()
        .ok_or("기본 창 아이콘이 없어 트레이 아이콘을 만들 수 없습니다")?
        .to_owned();
    let icon_off = Image::new_owned(
        tray_model::grayscale(icon_on.rgba()),
        icon_on.width(),
        icon_on.height(),
    );
    let connected = is_connected(app);
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(if connected { icon_on.clone() } else { icon_off.clone() })
        .tooltip("ssh-jumper")
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| {
            if let Some(command) = tray_model::parse_id(event.id().as_ref()) {
                handle_command(app.clone(), command);
            }
        })
        .build(app)?;
    let toggle_app = app.clone();
    tray.with_inner_tray_icon(move |_| {
        let mtm = objc2::MainThreadMarker::new().expect("트레이 메뉴는 메인 스레드에서 만든다");
        tray_menu::init_header(
            mtm,
            Box::new(move |on| {
                let command = if on { Command::Connect } else { Command::Disconnect };
                handle_command(toggle_app.clone(), command);
            }),
        );
    })?;
    install_menu(&tray, items.clone())?;
    app.manage(TrayState {
        tray,
        icon_on,
        icon_off,
        last_connected: Mutex::new(connected),
        last_state: Mutex::new(app.state::<AppCore>().engine_state()),
        last: Mutex::new(items),
        last_error: Mutex::new(None),
        last_pf_warning: Mutex::new(None),
    });

    // 재연결 같은 비동기 상태 변화와 프로필 저장을 메뉴에 반영한다.
    let app = app.clone();
    let poll_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            if let Err(e) = refresh(&poll_app) {
                poll_app.state::<AppCore>().report_error(&format!("트레이 메뉴를 갱신하지 못했습니다: {e}"));
            }
        }
    });
    crate::auto_connect::spawn(app);
    Ok(())
}

/// 트레이가 다루는 프로필. 연결한 적이 없으면 첫 프로필이다.
fn selected_profile(core: &AppCore) -> Result<Option<Profile>, AppError> {
    let profiles = core.list_profiles()?;
    let active = core.active_profile_id();
    Ok(match active {
        Some(id) => profiles.into_iter().find(|p| p.id == id),
        None => profiles.into_iter().next(),
    })
}

fn current_items(app: &AppHandle) -> Result<Vec<ModelItem>, AppError> {
    let core = app.state::<AppCore>();
    let state = core.engine_state();
    let profiles = core.list_profiles()?;
    let selected = selected_profile(&core)?;
    Ok(tray_model::build_with_latency(
        &state,
        core.latency(),
        core.pf_warning().is_some(),
        &profiles,
        selected.as_ref().map(|p| p.id.as_str()),
        core.lang(),
    ))
}

fn install_menu(tray: &TrayIcon, items: Vec<ModelItem>) -> tauri::Result<()> {
    tray.with_inner_tray_icon(move |inner| {
        tray_menu::build(&items).map(|menu| inner.set_menu(Some(Box::new(menu))))
    })?
    .map_err(|e| tauri::Error::Anyhow(e.into()))
}

fn is_connected(app: &AppHandle) -> bool {
    matches!(app.state::<AppCore>().engine_state(), State::Connected)
}

fn without_switch(items: &[ModelItem]) -> Vec<&ModelItem> {
    items.iter().filter(|i| i.kind != ItemKind::Switch).collect()
}

/// 상태가 바뀌었으면 설정에 따라 macOS 알림을 보낸다. 창이 닫혀 있어도 이 루프는 돈다.
fn notify_transition(app: &AppHandle, tray_state: &TrayState) {
    let core = app.state::<AppCore>();
    let next = core.engine_state();
    let prev = {
        let mut last = tray_state.last_state.lock().expect("트레이 잠금이 오염되었습니다");
        if *last == next {
            return;
        }
        std::mem::replace(&mut *last, next.clone())
    };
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
    let profile = match selected_profile(&core) {
        Ok(Some(p)) => p.name,
        _ => L10n::new("프로필", "profile").get(lang).to_string(),
    };
    if let Some(n) = notice::on_transition(&prev, &next, &profile, lang)
        && let Err(e) = app.notification().builder().title(&n.title).body(&n.body).show()
    {
        core.report_error(&format!("알림을 보내지 못했습니다: {e}"));
    }
}

/// pf 경고가 새로 생기거나 내용이 바뀌면 설정에 따라 한 번 알린다. 사라질 때는 알리지 않는다.
fn notify_pf_warning(app: &AppHandle, tray_state: &TrayState) {
    let core = app.state::<AppCore>();
    let next = core.pf_warning();
    {
        let mut last = tray_state.last_pf_warning.lock().expect("트레이 잠금이 오염되었습니다");
        if *last == next {
            return;
        }
        *last = next.clone();
    }
    let Some(warning) = next else {
        return;
    };
    match core.get_settings() {
        Ok(settings) if settings.notify => {}
        Ok(_) => return,
        Err(e) => {
            core.report_error(&format!("알림 설정을 읽지 못해 pf 충돌을 알리지 않습니다: {e}"));
            return;
        }
    }
    let lang = core.lang();
    let title = L10n::new("pf 충돌", "pf conflict");
    if let Err(e) = app
        .notification()
        .builder()
        .title(title.get(lang))
        .body(warning.get(lang))
        .show()
    {
        core.report_error(&format!("알림을 보내지 못했습니다: {e}"));
    }
}

/// 메뉴 내용이 바뀐 경우에만 메뉴를 다시 만든다. 아이콘은 연결 여부가 바뀔 때만 바꾼다.
pub fn refresh(app: &AppHandle) -> tauri::Result<()> {
    let tray_state = app.state::<TrayState>();
    notify_transition(app, &tray_state);
    notify_pf_warning(app, &tray_state);
    let connected = is_connected(app);
    {
        let mut last_connected = tray_state.last_connected.lock().expect("트레이 잠금이 오염되었습니다");
        if *last_connected != connected {
            let icon = if connected { &tray_state.icon_on } else { &tray_state.icon_off };
            tray_state.tray.set_icon(Some(icon.clone()))?;
            *last_connected = connected;
        }
    }
    let items = match current_items(app) {
        Ok(items) => {
            *tray_state.last_error.lock().expect("트레이 잠금이 오염되었습니다") = None;
            items
        }
        Err(e) => {
            let message = e.to_string();
            let mut last_error = tray_state.last_error.lock().expect("트레이 잠금이 오염되었습니다");
            if last_error.as_ref() != Some(&message) {
                app.state::<AppCore>()
                    .report_error(&format!("트레이 메뉴에 쓸 프로필을 읽지 못했습니다: {message}"));
                *last_error = Some(message);
            }
            {
            let core = app.state::<AppCore>();
            tray_model::build(&core.engine_state(), &[], None, core.lang())
        }
        }
    };
    let mut last = tray_state.last.lock().expect("트레이 잠금이 오염되었습니다");
    if *last == items {
        return Ok(());
    }
    // 스위치 줄만 바뀌면 메뉴를 다시 만들지 않는다. 열린 메뉴에서도 상태가 바로 바뀐다.
    if without_switch(&last) == without_switch(&items) {
        let header = items.clone();
        tray_state
            .tray
            .with_inner_tray_icon(move |_| tray_menu::update_header(&header))?;
    } else {
        install_menu(&tray_state.tray, items.clone())?;
    }
    *last = items;
    Ok(())
}

pub fn show_window(app: &AppHandle) {
    let core = app.state::<AppCore>();
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        core.report_error("메인 창을 찾을 수 없습니다");
        return;
    };
    for result in [window.show(), window.unminimize(), window.set_focus()] {
        if let Err(e) = result {
            core.report_error(&format!("창을 앞으로 가져오지 못했습니다: {e}"));
        }
    }
}

fn handle_command(app: AppHandle, command: Command) {
    tauri::async_runtime::spawn(async move {
        let core = app.state::<AppCore>();
        if let Err(e) = run_command(&app, &core, command).await {
            core.report_error(&format!("트레이 명령이 실패했습니다: {e}"));
        }
        if let Err(e) = refresh(&app) {
            core.report_error(&format!("트레이 메뉴를 갱신하지 못했습니다: {e}"));
        }
    });
}

async fn run_command(app: &AppHandle, core: &AppCore, command: Command) -> Result<(), AppError> {
    match command {
        Command::ShowWindow => show_window(app),
        Command::NewProfile => {
            show_window(app);
            if let Err(e) = app.emit_to(MAIN_WINDOW, EVENT_NEW_PROFILE, ()) {
                core.report_error(&format!("새 프로필 화면을 열지 못했습니다: {e}"));
            }
        }
        Command::Quit => app.exit(0),
        Command::Disconnect => core.disconnect().await,
        Command::Connect => {
            let profile = selected_profile(core)?.ok_or_else(|| AppError::NotFound("선택된 프로필".into()))?;
            core.connect(&profile.id).await?;
        }
        Command::ToggleAll => {
            let profile = selected_profile(core)?.ok_or_else(|| AppError::NotFound("선택된 프로필".into()))?;
            let all_on = !profile.cidrs.is_empty() && profile.cidrs.iter().all(|c| c.enabled);
            core.set_all_enabled(&profile.id, !all_on).await?;
        }
        Command::ToggleCidr(cidr) => {
            let profile = selected_profile(core)?.ok_or_else(|| AppError::NotFound("선택된 프로필".into()))?;
            let current = profile
                .cidrs
                .iter()
                .find(|c| c.cidr == cidr)
                .map(|c| c.enabled)
                .ok_or_else(|| AppError::CidrNotFound {
                    profile_id: profile.id.clone(),
                    cidr: cidr.clone(),
                })?;
            core.set_cidr_enabled(&profile.id, &cidr, !current).await?;
        }
    }
    Ok(())
}
