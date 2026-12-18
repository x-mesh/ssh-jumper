use crate::i18n::{L10n, Lang};
use crate::latency::Latency;
use crate::profile::Profile;
use crate::state::State;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// 연결 스위치. `checked`가 켜짐이다.
    Switch,
    Check,
    Action,
    Separator,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub id: String,
    pub label: String,
    /// 스위치 아래 줄에 보일 상태. 다른 항목은 비어 있다.
    pub detail: String,
    pub kind: ItemKind,
    pub checked: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Connect,
    Disconnect,
    ToggleAll,
    ToggleCidr(String),
    ShowWindow,
    NewProfile,
    Quit,
}

pub const ID_STATUS: &str = "status";
pub const ID_PF_WARNING: &str = "pf-warning";
pub const ID_CONNECT: &str = "connect";
pub const ID_DISCONNECT: &str = "disconnect";
pub const ID_ALL: &str = "all";
pub const ID_SHOW: &str = "show";
pub const ID_NEW_PROFILE: &str = "new-profile";
pub const ID_QUIT: &str = "quit";
pub const ID_VERSION: &str = "version";
/// `make version`이 모든 매니페스트의 버전이 같은지 검사하므로 core 크레이트 버전이 곧 앱 버전이다.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const CIDR_PREFIX: &str = "cidr:";

fn item(id: &str, label: &str, kind: ItemKind, checked: bool, enabled: bool) -> MenuItem {
    MenuItem {
        id: id.to_string(),
        label: label.to_string(),
        detail: String::new(),
        kind,
        checked,
        enabled,
    }
}

fn separator() -> MenuItem {
    item("", "", ItemKind::Separator, false, false)
}

fn status_word(state: &State, lang: Lang) -> String {
    let word = match state {
        State::Disconnected => L10n::new("연결 안 됨", "Disconnected"),
        State::Connecting => L10n::new("연결 중…", "Connecting…"),
        State::Connected => L10n::new("연결됨", "Connected"),
        State::Reconnecting { attempt, max } => L10n::new(
            format!("재연결 중 ({attempt}/{max})"),
            format!("Reconnecting ({attempt}/{max})"),
        ),
        State::Blocked { .. } => L10n::new("차단 중", "Blocked"),
        State::Error { .. } => L10n::new("오류", "Error"),
    };
    word.get(lang).to_string()
}

pub fn build(
    status: &State,
    profiles: &[Profile],
    active_profile: Option<&str>,
    lang: Lang,
) -> Vec<MenuItem> {
    build_with_latency(status, Latency::Pending, false, profiles, active_profile, lang)
}

/// 연결된 상태에서는 스위치 아래 줄에 왕복 시간을 덧붙인다. 이 값은 스위치 줄에만 들어가므로
/// 값이 바뀌어도 메뉴를 다시 만들지 않고 줄만 고쳐 쓴다(`tray::refresh`).
/// `pf_conflict`이면 스위치 아래에 짧은 경고 줄을 넣는다. 사유와 해결 방법은 알림과 상태 화면이 보여 준다.
pub fn build_with_latency(
    status: &State,
    latency: Latency,
    pf_conflict: bool,
    profiles: &[Profile],
    active_profile: Option<&str>,
    lang: Lang,
) -> Vec<MenuItem> {
    let active = active_profile.and_then(|id| profiles.iter().find(|p| p.id == id));
    let busy = !matches!(status, State::Disconnected | State::Error { .. });

    let no_profile = L10n::new("프로필 없음", "No profile");
    // 스위치 ID가 지금 상태에서 할 일을 정한다. 켜져 있으면 끊고, 꺼져 있으면 연결한다.
    let mut switch = item(
        if busy { ID_DISCONNECT } else { ID_CONNECT },
        active.map(|p| p.name.as_str()).unwrap_or(no_profile.get(lang)),
        ItemKind::Switch,
        busy,
        busy || active.is_some(),
    );
    switch.detail = status_word(status, lang);
    if *status == State::Connected
        && let Some(label) = latency.label(lang)
    {
        switch.detail = format!("{} · {label}", switch.detail);
    }
    let mut items = vec![switch];
    if let State::Error { message } | State::Blocked { message } = status {
        items.push(item(ID_STATUS, message.get(lang), ItemKind::Info, false, false));
    }
    if pf_conflict {
        items.push(item(
            ID_PF_WARNING,
            L10n::new(
                "pf 충돌: 대역 트래픽이 터널로 가지 않습니다",
                "pf conflict: range traffic is not tunneled",
            )
            .get(lang),
            ItemKind::Info,
            false,
            false,
        ));
    }
    items.push(separator());

    let cidrs = active.map(|p| p.cidrs.as_slice()).unwrap_or_default();
    let all_on = !cidrs.is_empty() && cidrs.iter().all(|c| c.enabled);
    let routes_heading = if busy {
        L10n::new("터널로 보내는 대역", "Ranges through the tunnel")
    } else {
        L10n::new("다음 연결 때 쓸 대역", "Ranges for next connection")
    };
    items.push(item(
        "",
        routes_heading.get(lang),
        ItemKind::Info,
        false,
        false,
    ));
    items.push(item(
        ID_ALL,
        L10n::new("모든 대역", "All ranges").get(lang),
        ItemKind::Check,
        all_on,
        !cidrs.is_empty(),
    ));
    if cidrs.is_empty() {
        items.push(item(
            "",
            L10n::new("대역 없음", "No ranges").get(lang),
            ItemKind::Info,
            false,
            false,
        ));
    }
    for entry in cidrs {
        items.push(item(
            &format!("{CIDR_PREFIX}{}", entry.cidr),
            &entry.cidr,
            ItemKind::Check,
            entry.enabled,
            true,
        ));
    }

    items.push(separator());
    items.push(item(
        ID_NEW_PROFILE,
        L10n::new("프로필 만들기…", "New Profile…").get(lang),
        ItemKind::Action,
        false,
        true,
    ));
    items.push(item(
        ID_SHOW,
        L10n::new("설정…", "Settings…").get(lang),
        ItemKind::Action,
        false,
        true,
    ));
    items.push(separator());
    items.push(item(
        ID_VERSION,
        &format!("ssh-jumper {APP_VERSION}"),
        ItemKind::Info,
        false,
        false,
    ));
    items.push(item(
        ID_QUIT,
        L10n::new("종료", "Quit").get(lang),
        ItemKind::Action,
        false,
        true,
    ));
    items
}

/// 연결되지 않았을 때 쓸 메뉴 막대 아이콘. 색을 빼고 조금 흐리게 해 꺼진 상태로 읽히게 한다.
pub fn grayscale(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks(4)
        .flat_map(|px| {
            let luma = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32).round() as u8;
            let alpha = (px[3] as f32 * 0.6).round() as u8;
            [luma, luma, luma, alpha]
        })
        .collect()
}

pub fn parse_id(id: &str) -> Option<Command> {
    match id {
        ID_CONNECT => Some(Command::Connect),
        ID_DISCONNECT => Some(Command::Disconnect),
        ID_ALL => Some(Command::ToggleAll),
        ID_SHOW => Some(Command::ShowWindow),
        ID_NEW_PROFILE => Some(Command::NewProfile),
        ID_QUIT => Some(Command::Quit),
        _ => id
            .strip_prefix(CIDR_PREFIX)
            .filter(|cidr| !cidr.is_empty())
            .map(|cidr| Command::ToggleCidr(cidr.to_string())),
    }
}
