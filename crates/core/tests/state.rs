use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::state::{
    Action, Event, OnExhausted, ReconnectPolicy, State, retry_delay_secs, transition,
};

fn err() -> State {
    State::Error {
        message: L10n::raw("x"),
    }
}

fn blocked() -> State {
    State::Blocked {
        message: L10n::raw("x"),
    }
}

fn policy(max_retries: u8, on_exhausted: OnExhausted) -> ReconnectPolicy {
    ReconnectPolicy {
        max_retries,
        on_exhausted,
    }
}

fn t(s: State, e: Event) -> (State, Vec<Action>) {
    transition(s, e, &ReconnectPolicy::default())
}

#[test]
fn default_policy_is_three_retries_then_release() {
    assert_eq!(ReconnectPolicy::default(), policy(3, OnExhausted::Release));
}

#[test]
fn retry_delays_grow_and_cap() {
    let delays: Vec<u64> = (1..=7).map(retry_delay_secs).collect();
    assert_eq!(delays, vec![1, 3, 9, 27, 30, 30, 30]);
}

#[test]
fn connect_flow() {
    let (s, a) = t(State::Disconnected, Event::ConnectRequested);
    assert_eq!((s.clone(), a), (State::Connecting, vec![Action::StartSsh]));
    assert_eq!(t(s, Event::SshReady), (State::Connected, vec![]));
}

#[test]
fn connect_failure_flushes_and_errors() {
    let (s, a) = t(State::Connecting, Event::SshExited);
    assert!(matches!(s, State::Error { .. }));
    assert_eq!(a, vec![Action::StopSsh, Action::FlushRules]);
}

#[test]
fn reconnect_backoff_then_error() {
    let (s, a) = t(State::Connected, Event::SshExited);
    assert_eq!(s, State::Reconnecting { attempt: 1, max: 3 });
    assert_eq!(a, vec![Action::ScheduleRetry { delay_secs: 1 }]);

    let (s, a) = t(s, Event::RetryTimerFired);
    assert_eq!(
        (s.clone(), a),
        (State::Reconnecting { attempt: 1, max: 3 }, vec![Action::StartSsh])
    );
    let (s, a) = t(s, Event::SshExited);
    assert_eq!(s, State::Reconnecting { attempt: 2, max: 3 });
    assert_eq!(a, vec![Action::ScheduleRetry { delay_secs: 3 }]);

    let (s, _) = t(s, Event::RetryTimerFired);
    let (s, a) = t(s, Event::SshExited);
    assert_eq!(s, State::Reconnecting { attempt: 3, max: 3 });
    assert_eq!(a, vec![Action::ScheduleRetry { delay_secs: 9 }]);

    let (s, _) = t(s, Event::RetryTimerFired);
    let (s, a) = t(s, Event::SshExited);
    assert!(matches!(s, State::Error { .. }));
    assert_eq!(a, vec![Action::FlushRules]);
}

#[test]
fn retry_count_follows_policy() {
    let p = policy(5, OnExhausted::Release);
    let (mut s, _) = transition(State::Connected, Event::SshExited, &p);
    for attempt in 2..=5 {
        let (next, _) = transition(s, Event::SshExited, &p);
        assert_eq!(next, State::Reconnecting { attempt, max: 5 });
        s = next;
    }
    let (s, a) = transition(s, Event::SshExited, &p);
    assert!(matches!(s, State::Error { .. }));
    assert_eq!(a, vec![Action::FlushRules]);
}

#[test]
fn zero_retries_gives_up_at_once() {
    let (s, a) = transition(State::Connected, Event::SshExited, &policy(0, OnExhausted::Release));
    assert!(matches!(s, State::Error { .. }));
    assert_eq!(a, vec![Action::FlushRules]);

    let (s, a) = transition(State::Connected, Event::SshExited, &policy(0, OnExhausted::Block));
    assert!(matches!(s, State::Blocked { .. }));
    assert!(a.is_empty());
}

#[test]
fn exhausted_with_block_keeps_rules() {
    let p = policy(1, OnExhausted::Block);
    let (s, _) = transition(State::Connected, Event::SshExited, &p);
    let (s, a) = transition(s, Event::SshExited, &p);
    assert!(matches!(s, State::Blocked { .. }));
    assert!(!a.contains(&Action::FlushRules), "{a:?}");
    assert!(s.is_active());
}

#[test]
fn blocked_is_released_by_disconnect() {
    let (s, a) = t(blocked(), Event::DisconnectRequested);
    assert_eq!(s, State::Disconnected);
    assert_eq!(a, vec![Action::StopSsh, Action::FlushRules]);
}

#[test]
fn reconnect_from_blocked_keeps_rules_and_blocks_again_on_failure() {
    let p = policy(3, OnExhausted::Block);
    let (s, a) = transition(blocked(), Event::ConnectRequested, &p);
    assert_eq!(s, State::Reconnecting { attempt: 1, max: 1 });
    assert_eq!(a, vec![Action::StartSsh]);

    let (failed, a) = transition(s.clone(), Event::SshExited, &p);
    assert!(matches!(failed, State::Blocked { .. }));
    assert!(a.is_empty());

    assert_eq!(transition(s, Event::SshReady, &p), (State::Connected, vec![]));
}

#[test]
fn reconnect_success_returns_to_connected() {
    let (s, a) = t(State::Reconnecting { attempt: 2, max: 3 }, Event::SshReady);
    assert_eq!((s, a), (State::Connected, vec![]));
}

#[test]
fn disconnect_from_any_state() {
    for s in [
        State::Disconnected,
        State::Connecting,
        State::Connected,
        State::Reconnecting { attempt: 2, max: 3 },
        blocked(),
        err(),
    ] {
        let (s, a) = t(s, Event::DisconnectRequested);
        assert_eq!(s, State::Disconnected);
        assert_eq!(a, vec![Action::StopSsh, Action::FlushRules]);
    }
}

#[test]
fn helper_lost_stops_ssh_and_errors() {
    for s in [
        State::Connecting,
        State::Connected,
        State::Reconnecting { attempt: 1, max: 3 },
        blocked(),
    ] {
        let (s, a) = t(s, Event::HelperLost);
        assert!(matches!(s, State::Error { .. }));
        assert_eq!(a, vec![Action::StopSsh]);
    }
}

#[test]
fn undefined_pairs_are_noops() {
    for (s, e) in [
        (State::Disconnected, Event::SshReady),
        (State::Disconnected, Event::SshExited),
        (State::Disconnected, Event::RetryTimerFired),
        (State::Disconnected, Event::HelperLost),
        (State::Connected, Event::ConnectRequested),
        (State::Connected, Event::RetryTimerFired),
        (State::Connecting, Event::RetryTimerFired),
        (blocked(), Event::SshExited),
        (blocked(), Event::RetryTimerFired),
        (err(), Event::SshExited),
        (err(), Event::HelperLost),
    ] {
        assert_eq!(t(s.clone(), e), (s, vec![]));
    }
}
