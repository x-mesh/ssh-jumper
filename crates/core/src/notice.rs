use crate::i18n::{L10n, Lang};
use crate::state::State;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

fn notice(lang: Lang, title: L10n, body: L10n) -> Option<Notice> {
    Some(Notice {
        title: title.get(lang).to_string(),
        body: body.get(lang).to_string(),
    })
}

/// 상태가 바뀔 때 보낼 알림. 사용자가 직접 끈 경우와 재연결 횟수만 바뀐 경우는 알리지 않는다.
pub fn on_transition(prev: &State, next: &State, profile: &str, lang: Lang) -> Option<Notice> {
    use State::*;
    match (prev, next) {
        (Connecting, Connected) => notice(
            lang,
            L10n::new("연결됨", "Connected"),
            L10n::new(
                format!("{profile}에 연결했습니다."),
                format!("Connected to {profile}."),
            ),
        ),
        (Connected, Reconnecting { .. }) => notice(
            lang,
            L10n::new("연결 끊김", "Connection lost"),
            L10n::new(
                format!("{profile} 연결이 끊겨 다시 연결하는 중입니다."),
                format!("The connection to {profile} was lost. Reconnecting."),
            ),
        ),
        (Reconnecting { .. }, Connected) => notice(
            lang,
            L10n::new("다시 연결됨", "Reconnected"),
            L10n::new(
                format!("{profile}에 다시 연결했습니다."),
                format!("Reconnected to {profile}."),
            ),
        ),
        (Blocked { .. }, Blocked { .. }) => None,
        (_, Blocked { .. }) => notice(
            lang,
            L10n::new("재연결 실패: 대역 차단 중", "Reconnection failed: ranges blocked"),
            L10n::new(
                "대역 트래픽을 막고 있습니다. 메뉴에서 연결을 끄면 풀립니다.",
                "Traffic to the ranges is blocked. Turn the connection off in the menu to unblock it.",
            ),
        ),
        (Reconnecting { .. }, Error { .. }) => notice(
            lang,
            L10n::new("재연결 실패", "Reconnection failed"),
            L10n::new(
                "규칙을 해제했습니다. 대역 트래픽은 이제 터널 없이 나갑니다.",
                "The rules were removed. Traffic to the ranges now bypasses the tunnel.",
            ),
        ),
        (Error { .. }, Error { .. }) => None,
        (_, Error { message }) => notice(
            lang,
            L10n::new("연결 오류", "Connection error"),
            message.clone(),
        ),
        _ => None,
    }
}

/// 자동 연결이 연결을 시작했을 때 보낼 알림.
pub fn auto_connect(profile: &str, lang: Lang) -> Notice {
    Notice {
        title: L10n::new(format!("자동 연결: {profile}"), format!("Auto-connect: {profile}")).get(lang).to_string(),
        body: L10n::new(
            "신뢰하지 않는 네트워크라 연결합니다.",
            "This network is not trusted, so the tunnel is starting.",
        )
        .get(lang)
        .to_string(),
    }
}

/// 신뢰 네트워크로 옮겨 자동 연결을 끊었을 때 보낼 알림.
pub fn auto_disconnect(lang: Lang) -> Notice {
    Notice {
        title: L10n::new("신뢰 네트워크라 연결을 끊었습니다", "Disconnected on a trusted network")
            .get(lang)
            .to_string(),
        body: L10n::new(
            "자동 연결로 시작한 연결을 끊었습니다.",
            "The connection that auto-connect started was closed.",
        )
        .get(lang)
        .to_string(),
    }
}
