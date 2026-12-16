use serde::{Deserialize, Serialize};

use crate::i18n::L10n;

/// 재연결 대기 시간의 상한.
pub const MAX_RETRY_DELAY_SECS: u64 = 30;
/// 설정에서 고를 수 있는 재연결 횟수의 상한.
pub const MAX_RETRIES_LIMIT: u8 = 10;

/// 재연결을 모두 실패했을 때 할 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnExhausted {
    /// 규칙을 비운다. 대역 트래픽은 터널 없이 바로 나간다.
    #[default]
    Release,
    /// 규칙을 그대로 둔다. 연결을 끌 때까지 대역 트래픽이 막힌다.
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReconnectPolicy {
    pub max_retries: u8,
    pub on_exhausted: OnExhausted,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            on_exhausted: OnExhausted::Release,
        }
    }
}

/// n번째 재연결 전에 기다릴 시간: 1, 3, 9, 27초, 그 뒤로는 30초.
pub fn retry_delay_secs(attempt: u8) -> u64 {
    3u64.saturating_pow(u32::from(attempt.max(1)) - 1)
        .min(MAX_RETRY_DELAY_SECS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting { attempt: u8, max: u8 },
    /// 재연결을 모두 실패했지만 규칙을 남겨 대역 트래픽을 막고 있다. 연결을 끄면 풀린다.
    Blocked { message: L10n },
    Error { message: L10n },
}

impl State {
    /// 규칙이 걸려 있거나 걸릴 수 있어 연결을 끌 대상인 상태.
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            State::Connecting | State::Connected | State::Reconnecting { .. } | State::Blocked { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    ConnectRequested,
    /// ssh 터널이 열렸다.
    SshReady,
    SshExited,
    RetryTimerFired,
    DisconnectRequested,
    HelperLost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    StartSsh,
    StopSsh,
    FlushRules,
    ScheduleRetry { delay_secs: u64 },
}

fn error(message: L10n) -> State {
    State::Error { message }
}

fn retry(attempt: u8, max: u8) -> (State, Vec<Action>) {
    (
        State::Reconnecting { attempt, max },
        vec![Action::ScheduleRetry {
            delay_secs: retry_delay_secs(attempt),
        }],
    )
}

fn exhausted(policy: &ReconnectPolicy) -> (State, Vec<Action>) {
    match policy.on_exhausted {
        OnExhausted::Release => (
            error(L10n::new("재연결에 실패했습니다", "Reconnection failed")),
            vec![Action::FlushRules],
        ),
        OnExhausted::Block => (
            State::Blocked {
                message: L10n::new(
                    "재연결에 실패해 대역을 막고 있습니다",
                    "Reconnection failed, so the ranges are blocked",
                ),
            },
            vec![],
        ),
    }
}

pub fn transition(state: State, event: Event, policy: &ReconnectPolicy) -> (State, Vec<Action>) {
    use Action::*;
    match (state, event) {
        (_, Event::DisconnectRequested) => (State::Disconnected, vec![StopSsh, FlushRules]),
        (State::Disconnected | State::Error { .. }, Event::ConnectRequested) => {
            (State::Connecting, vec![StartSsh])
        }
        // 막힌 채로 다시 연결한다. 실패하면 다시 막힌 상태로 돌아가도록 마지막 재연결로 다룬다.
        (State::Blocked { .. }, Event::ConnectRequested) => {
            (State::Reconnecting { attempt: 1, max: 1 }, vec![StartSsh])
        }
        (State::Connecting, Event::SshReady) => (State::Connected, vec![]),
        (State::Connecting, Event::SshExited) => {
            (
                error(L10n::new("ssh 연결에 실패했습니다", "The ssh connection failed")),
                vec![StopSsh, FlushRules],
            )
        }
        (State::Connected, Event::SshExited) => match policy.max_retries {
            0 => exhausted(policy),
            max => retry(1, max),
        },
        (State::Reconnecting { attempt, max }, Event::RetryTimerFired) => {
            (State::Reconnecting { attempt, max }, vec![StartSsh])
        }
        (State::Reconnecting { .. }, Event::SshReady) => (State::Connected, vec![]),
        (State::Reconnecting { attempt, max }, Event::SshExited) => {
            if attempt < max {
                retry(attempt + 1, max)
            } else {
                exhausted(policy)
            }
        }
        (
            State::Connecting | State::Connected | State::Reconnecting { .. } | State::Blocked { .. },
            Event::HelperLost,
        ) => (error(L10n::new("헬퍼 연결이 끊어졌습니다", "The helper connection was lost")), vec![StopSsh]),
        (state, _) => (state, vec![]),
    }
}
