use std::path::Path;

use ssh_jumper_core::i18n::{L10n, Lang};
use ssh_jumper_core::login_item;
use ssh_jumper_core::notice::on_transition;
use ssh_jumper_core::settings::AppSettings;
use ssh_jumper_core::state::{OnExhausted, State};

#[test]
fn missing_fields_fall_back_to_defaults() {
    let s: AppSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(s, AppSettings::default());
    assert_eq!(s.reconnect.max_retries, 3);
    assert_eq!(s.reconnect.on_exhausted, OnExhausted::Release);
    assert!(s.notify);

    let s: AppSettings = serde_json::from_str(r#"{"reconnect":{"on_exhausted":"block"}}"#).unwrap();
    assert_eq!((s.reconnect.max_retries, s.reconnect.on_exhausted), (3, OnExhausted::Block));
}

#[test]
fn retries_above_limit_are_rejected() {
    let mut s = AppSettings::default();
    s.reconnect.max_retries = 10;
    assert!(s.validate().is_ok());
    s.reconnect.max_retries = 11;
    assert!(s.validate().is_err());
}

#[test]
fn only_app_bundle_executables_can_be_login_items() {
    let ok = Path::new("/Applications/ssh-jumper.app/Contents/MacOS/ssh-jumper");
    assert!(login_item::bundled_executable(ok).is_ok());
    for bad in [
        "/Users/x/ssh-jumper/target/debug/ssh-jumper",
        "/Applications/ssh-jumper/Contents/MacOS/ssh-jumper",
        "/Contents/MacOS/ssh-jumper",
    ] {
        assert!(login_item::bundled_executable(Path::new(bad)).is_err(), "{bad}");
    }
}

#[test]
fn plist_runs_the_app_at_login() {
    let text = login_item::plist(Path::new("/Applications/a&b.app/Contents/MacOS/ssh-jumper"));
    assert!(text.contains("<string>com.sshjumper.app</string>"));
    assert!(text.contains("<string>/Applications/a&amp;b.app/Contents/MacOS/ssh-jumper</string>"));
    assert!(text.contains("<key>RunAtLoad</key>\n  <true/>"));
    assert_eq!(
        login_item::plist_path(Path::new("/Users/x")),
        Path::new("/Users/x/Library/LaunchAgents/com.sshjumper.app.plist")
    );
}

fn blocked() -> State {
    State::Blocked { message: L10n::raw("x") }
}

fn err(m: &str) -> State {
    State::Error { message: L10n::raw(m) }
}

#[test]
fn notices_follow_state_changes() {
    let r = |a, b| State::Reconnecting { attempt: a, max: b };
    let title = |p: State, n: State| on_transition(&p, &n, "jw", Lang::Ko).map(|n| n.title);
    assert_eq!(title(State::Connecting, State::Connected).as_deref(), Some("연결됨"));
    assert_eq!(title(State::Connected, r(1, 3)).as_deref(), Some("연결 끊김"));
    assert_eq!(title(r(2, 3), State::Connected).as_deref(), Some("다시 연결됨"));
    assert_eq!(title(r(3, 3), blocked()).as_deref(), Some("재연결 실패: 대역 차단 중"));
    assert_eq!(title(r(3, 3), err("x")).as_deref(), Some("재연결 실패"));
    assert_eq!(title(State::Connecting, err("인증 실패")).as_deref(), Some("연결 오류"));
    // 사용자가 끈 경우, 재연결 횟수만 바뀐 경우, 같은 오류가 이어지는 경우는 알리지 않는다.
    for (p, n) in [
        (State::Connected, State::Disconnected),
        (blocked(), State::Disconnected),
        (r(1, 3), r(2, 3)),
        (err("x"), err("y")),
        (blocked(), blocked()),
        (State::Disconnected, State::Connecting),
    ] {
        assert_eq!(on_transition(&p, &n, "jw", Lang::Ko), None, "{p:?} -> {n:?}");
    }
}

#[test]
fn release_and_block_notices_say_where_traffic_goes() {
    let r = State::Reconnecting { attempt: 3, max: 3 };
    let released = on_transition(&r, &err("x"), "jw", Lang::Ko).unwrap();
    assert!(released.body.contains("터널 없이"));
    let blocked = on_transition(&r, &blocked(), "jw", Lang::Ko).unwrap();
    assert!(blocked.body.contains("막고"));
}

#[test]
fn notices_in_english() {
    let r = |a, b| State::Reconnecting { attempt: a, max: b };
    let en = |p: State, n: State| on_transition(&p, &n, "jw", Lang::En);
    let n = en(State::Connecting, State::Connected).unwrap();
    assert_eq!((n.title.as_str(), n.body.as_str()), ("Connected", "Connected to jw."));
    let n = en(State::Connected, r(1, 3)).unwrap();
    assert_eq!(n.title, "Connection lost");
    assert_eq!(n.body, "The connection to jw was lost. Reconnecting.");
    assert_eq!(en(r(2, 3), State::Connected).unwrap().title, "Reconnected");
    assert_eq!(en(r(3, 3), blocked()).unwrap().title, "Reconnection failed: ranges blocked");
    assert_eq!(en(r(3, 3), err("x")).unwrap().title, "Reconnection failed");

    let message = State::Error { message: L10n::new("인증 실패", "Authentication failed") };
    let n = en(State::Connecting, message.clone()).unwrap();
    assert_eq!((n.title.as_str(), n.body.as_str()), ("Connection error", "Authentication failed"));
    let n = on_transition(&State::Connecting, &message, "jw", Lang::Ko).unwrap();
    assert_eq!(n.body, "인증 실패");
}

mod auto_connect {
    use ssh_jumper_core::settings::{AppSettings, AutoConnect, AutoConnectMode, MAX_TRUSTED_NETWORKS, TrustedNetwork};

    fn trusted(ip: &str, mac: &str) -> TrustedNetwork {
        TrustedNetwork { gateway_ip: ip.into(), gateway_mac: mac.into(), label: format!("{ip} ({})", &mac[..8]) }
    }

    #[test]
    fn old_settings_files_load_with_auto_connect_off() {
        let old = r#"{"reconnect":{"max_retries":5,"on_exhausted":"block"},"notify":false,"language":"en"}"#;
        let s: AppSettings = serde_json::from_str(old).unwrap();
        assert_eq!(s.auto_connect, AutoConnect::default());
        assert_eq!(s.auto_connect.mode, AutoConnectMode::Off);
        assert_eq!(s.reconnect.max_retries, 5);
        assert!(!s.notify);

        let partial: AppSettings = serde_json::from_str(r#"{"auto_connect":{"mode":"network"}}"#).unwrap();
        assert_eq!(partial.auto_connect.mode, AutoConnectMode::Network);
        assert_eq!(partial.auto_connect.profile_id, None);
        assert!(partial.auto_connect.trusted.is_empty());
    }

    #[test]
    fn auto_connect_round_trips_through_json() {
        let s = AppSettings {
            auto_connect: AutoConnect {
                mode: AutoConnectMode::Network,
                profile_id: Some("p1".into()),
                trusted: vec![trusted("192.168.0.1", "a4:83:e7:01:02:03")],
            },
            ..AppSettings::default()
        };
        let json = serde_json::to_string_pretty(&s).unwrap();
        assert!(json.contains(r#""mode": "network""#), "{json}");
        let back: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert!(back.validate().is_ok());
    }

    #[test]
    fn a_profile_is_required_unless_auto_connect_is_off() {
        let mut s = AppSettings::default();
        for mode in [AutoConnectMode::Launch, AutoConnectMode::Network] {
            s.auto_connect.mode = mode;
            assert!(s.validate().is_err(), "{mode:?}: 프로필 없음");
            s.auto_connect.profile_id = Some(String::new());
            assert!(s.validate().is_err(), "{mode:?}: 빈 프로필");
            s.auto_connect.profile_id = Some("p1".into());
            assert!(s.validate().is_ok());
            s.auto_connect.profile_id = None;
        }
        s.auto_connect.mode = AutoConnectMode::Off;
        assert!(s.validate().is_ok());
    }

    #[test]
    fn trusted_networks_are_validated() {
        let mut s = AppSettings::default();
        s.auto_connect.trusted = vec![trusted("192.168.0.1", "a4:83:e7:01:02:03")];
        assert!(s.validate().is_ok());
        for (ip, mac) in [
            ("not-an-ip", "a4:83:e7:01:02:03"),
            ("192.168.0.1", "a4:83:e7:1:2:3"),
            ("192.168.0.1", "A4:83:E7:01:02:03"),
            ("192.168.0.1", "zz"),
        ] {
            s.auto_connect.trusted = vec![TrustedNetwork { gateway_ip: ip.into(), gateway_mac: mac.into(), label: String::new() }];
            assert!(s.validate().is_err(), "{ip} {mac}");
        }
        s.auto_connect.trusted = vec![trusted("192.168.0.1", "a4:83:e7:01:02:03"); MAX_TRUSTED_NETWORKS + 1];
        assert!(s.validate().is_err());
    }
}
