use ssh_jumper_core::i18n::{L10n, Lang};
use ssh_jumper_core::profile::{CidrEntry, Profile, SshConfig};
use ssh_jumper_core::state::State;
use ssh_jumper_core::tray_model::{Command, ItemKind, MenuItem, build, parse_id};

fn profile(id: &str, cidrs: &[(&str, bool)]) -> Profile {
    Profile {
        id: id.into(),
        name: format!("{id}-name"),
        ssh: SshConfig {
            host: "h".into(),
            user: "u".into(),
            port: 22,
            identity_file: None,
            jump: vec![],
            config_file: None,
        },
        cidrs: cidrs
            .iter()
            .map(|(c, e)| CidrEntry {
                cidr: c.to_string(),
                enabled: *e,
            })
            .collect(),
        forwards: vec![],
        exclude: vec![],
        dns: None,
    }
}

fn find<'a>(items: &'a [MenuItem], id: &str) -> &'a MenuItem {
    items
        .iter()
        .find(|i| i.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

#[test]
fn full_menu_when_disconnected() {
    let p = profile("p1", &[("10.0.0.0/8", true), ("172.16.0.0/12", false)]);
    let items = build(&State::Disconnected, &[p], Some("p1"), Lang::Ko);
    // 머리는 꺼진 스위치이고, 누르면 연결한다.
    assert_eq!(items[0].kind, ItemKind::Switch);
    assert_eq!(items[0].id, "connect");
    assert_eq!((items[0].label.as_str(), items[0].detail.as_str()), ("p1-name", "연결 안 됨"));
    assert!(!items[0].checked);
    assert!(items[0].enabled);
    // 끊긴 상태의 체크는 다음 연결 때 쓸 설정임을 밝힌다.
    assert!(items.iter().any(|i| i.kind == ItemKind::Info && i.label == "다음 연결 때 쓸 대역"));
    assert!(!find(&items, "all").checked);
    assert!(find(&items, "cidr:10.0.0.0/8").checked);
    assert!(find(&items, "cidr:10.0.0.0/8").enabled);
    assert!(!find(&items, "cidr:172.16.0.0/12").checked);
    assert_eq!(find(&items, "show").kind, ItemKind::Action);
    assert_eq!(find(&items, "show").label, "설정…");
    assert_eq!(find(&items, "new-profile").kind, ItemKind::Action);
    assert_eq!(find(&items, "new-profile").label, "프로필 만들기…");
    assert_eq!(items.last().unwrap().id, "quit");
    assert!(items.iter().any(|i| i.kind == ItemKind::Separator));
}

#[test]
fn connected_switch_is_on_and_disconnects() {
    let p = profile("p1", &[("10.0.0.0/8", true), ("172.16.0.0/12", true)]);
    let items = build(&State::Connected, &[p], Some("p1"), Lang::Ko);
    assert_eq!(items[0].kind, ItemKind::Switch);
    assert_eq!(items[0].id, "disconnect");
    assert_eq!((items[0].label.as_str(), items[0].detail.as_str()), ("p1-name", "연결됨"));
    assert!(items[0].checked);
    assert!(items.iter().any(|i| i.label == "터널로 보내는 대역"));
    assert!(find(&items, "all").checked);
    assert!(items.iter().all(|i| i.id != "connect"));
}

#[test]
fn busy_states_keep_the_switch_on() {
    let p = profile("p1", &[("10.0.0.0/8", true)]);
    for (state, label) in [
        (State::Connecting, "연결 중…"),
        (State::Reconnecting { attempt: 2, max: 3 }, "재연결 중 (2/3)"),
    ] {
        let items = build(&state, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
        assert_eq!((items[0].id.as_str(), items[0].checked), ("disconnect", true));
        assert_eq!(items[0].detail, label);
    }
}

#[test]
fn error_turns_the_switch_off_and_shows_the_message() {
    let p = profile("p1", &[("10.0.0.0/8", true)]);
    let items = build(&State::Error { message: L10n::raw("인증 실패") }, &[p], Some("p1"), Lang::Ko);
    assert_eq!((items[0].id.as_str(), items[0].checked), ("connect", false));
    assert_eq!((items[0].label.as_str(), items[0].detail.as_str()), ("p1-name", "오류"));
    assert_eq!(items[1].kind, ItemKind::Info);
    assert_eq!(items[1].label, "인증 실패");
}

#[test]
fn no_profiles() {
    let items = build(&State::Disconnected, &[], None, Lang::Ko);
    assert_eq!(items[0].kind, ItemKind::Switch);
    assert_eq!(items[0].label, "프로필 없음");
    assert!(!items[0].enabled);
    assert!(!find(&items, "all").enabled);
    assert!(!find(&items, "all").checked);
    assert!(items.iter().all(|i| !i.id.starts_with("cidr:")));
    assert!(find(&items, "quit").enabled);
    // 프로필이 없을 때 메뉴에서 바로 만들 수 있어야 한다.
    assert!(find(&items, "new-profile").enabled);
}

#[test]
fn profile_without_cidrs() {
    let p = profile("p1", &[]);
    let items = build(&State::Disconnected, &[p], Some("p1"), Lang::Ko);
    assert!(find(&items, "connect").enabled);
    assert!(!find(&items, "all").checked);
    assert!(!find(&items, "all").enabled);
    assert!(items.iter().all(|i| !i.id.starts_with("cidr:")));
}

#[test]
fn parse_ids() {
    assert_eq!(parse_id("connect"), Some(Command::Connect));
    assert_eq!(parse_id("disconnect"), Some(Command::Disconnect));
    assert_eq!(parse_id("all"), Some(Command::ToggleAll));
    assert_eq!(parse_id("show"), Some(Command::ShowWindow));
    assert_eq!(parse_id("new-profile"), Some(Command::NewProfile));
    assert_eq!(parse_id("quit"), Some(Command::Quit));
    assert_eq!(
        parse_id("cidr:10.0.0.0/8"),
        Some(Command::ToggleCidr("10.0.0.0/8".into()))
    );
    assert_eq!(parse_id("cidr:"), None);
    assert_eq!(parse_id("status"), None);
    assert_eq!(parse_id("nope"), None);
}

#[test]
fn grayscale_keeps_shape_and_drops_color() {
    let rgba = vec![255, 0, 0, 255, 0, 200, 255, 128, 10, 20, 30, 0];
    let gray = ssh_jumper_core::tray_model::grayscale(&rgba);
    assert_eq!(gray.len(), rgba.len());
    for px in gray.chunks(4) {
        assert!(px[0] == px[1] && px[1] == px[2]);
    }
    // 투명한 곳은 투명하게, 불투명한 곳은 흐리게 남긴다.
    assert_eq!(gray[11], 0);
    assert!(gray[3] > 0 && gray[3] < 255);
}

#[test]
fn blocked_keeps_the_switch_on_so_turning_it_off_releases() {
    let p = profile("p1", &[("10.0.0.0/8", true)]);
    let state = State::Blocked { message: L10n::raw("재연결에 실패해 대역을 막고 있습니다") };
    let items = build(&state, &[p], Some("p1"), Lang::Ko);
    assert_eq!(items[0].kind, ItemKind::Switch);
    assert_eq!((items[0].id.as_str(), items[0].checked, items[0].enabled), ("disconnect", true, true));
    assert_eq!(items[0].detail, "차단 중");
    assert_eq!(items[1].label, "재연결에 실패해 대역을 막고 있습니다");
    assert_eq!(parse_id(&items[0].id), Some(Command::Disconnect));
}

#[test]
fn english_menu_labels_and_status_words() {
    let p = profile("p1", &[("10.0.0.0/8", true)]);
    let off = build(&State::Disconnected, std::slice::from_ref(&p), Some("p1"), Lang::En);
    assert_eq!(off[0].detail, "Disconnected");
    assert!(off.iter().any(|i| i.label == "Ranges for next connection"));
    assert!(off.iter().any(|i| i.label == "All ranges"));
    assert_eq!(find(&off, "show").label, "Settings…");
    assert_eq!(find(&off, "new-profile").label, "New Profile…");
    assert_eq!(find(&off, "quit").label, "Quit");

    let words = [
        (State::Connecting, "Connecting…"),
        (State::Connected, "Connected"),
        (State::Reconnecting { attempt: 2, max: 3 }, "Reconnecting (2/3)"),
        (State::Blocked { message: L10n::raw("x") }, "Blocked"),
        (State::Error { message: L10n::raw("x") }, "Error"),
    ];
    for (state, word) in words {
        let items = build(&state, std::slice::from_ref(&p), Some("p1"), Lang::En);
        assert_eq!(items[0].detail, word);
    }
    let on = build(&State::Connected, std::slice::from_ref(&p), Some("p1"), Lang::En);
    assert!(on.iter().any(|i| i.label == "Ranges through the tunnel"));
}

#[test]
fn english_info_lines_use_the_english_message() {
    let state = State::Error { message: L10n::new("인증 실패", "Authentication failed") };
    let items = build(&state, &[], None, Lang::En);
    assert_eq!(items[0].label, "No profile");
    assert_eq!(items[1].label, "Authentication failed");
    assert!(items.iter().any(|i| i.label == "No ranges"));
    let ko = build(&state, &[], None, Lang::Ko);
    assert_eq!(ko[1].label, "인증 실패");
}

#[test]
fn connected_header_appends_latency_without_touching_other_items() {
    use ssh_jumper_core::latency::Latency;
    use ssh_jumper_core::tray_model::build_with_latency;

    let p = profile("p1", &[("10.0.0.0/8", true)]);
    let plain = build(&State::Connected, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
    let ms = build_with_latency(&State::Connected, Latency::Ms(42), false, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
    assert_eq!(plain[0].detail, "연결됨");
    assert_eq!(ms[0].detail, "연결됨 · 42ms");
    assert_eq!(plain[1..], ms[1..], "지연 값은 스위치 줄에만 영향을 줘야 합니다");

    let timeout = build_with_latency(&State::Connected, Latency::Timeout, false, std::slice::from_ref(&p), Some("p1"), Lang::En);
    assert_eq!(timeout[0].detail, "Connected · No response");
    for latency in [Latency::Pending, Latency::Unavailable] {
        let items = build_with_latency(&State::Connected, latency, false, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
        assert_eq!(items[0].detail, "연결됨");
    }
    let stale = build_with_latency(&State::Connecting, Latency::Ms(42), false, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
    assert_eq!(stale[0].detail, "연결 중…", "연결 상태가 아니면 지연을 붙이지 않습니다");
}

#[test]
fn pf_conflict_adds_a_short_warning_line_under_the_switch() {
    use ssh_jumper_core::latency::Latency;
    use ssh_jumper_core::tray_model::build_with_latency;
    let p = profile("p1", &[("10.0.0.0/8", true)]);
    let calm = build_with_latency(&State::Connected, Latency::Pending, false, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
    assert!(calm.iter().all(|i| i.id != "pf-warning"));

    let ko = build_with_latency(&State::Connected, Latency::Pending, true, std::slice::from_ref(&p), Some("p1"), Lang::Ko);
    let line = find(&ko, "pf-warning");
    assert_eq!((line.kind, line.enabled), (ItemKind::Info, false));
    assert_eq!(line.label, "pf 충돌: 대역 트래픽이 터널로 가지 않습니다");
    assert_eq!(ko[1].id, "pf-warning", "스위치 바로 아래에 둔다");

    let en = build_with_latency(&State::Connected, Latency::Pending, true, std::slice::from_ref(&p), Some("p1"), Lang::En);
    assert_eq!(find(&en, "pf-warning").label, "pf conflict: range traffic is not tunneled");
}

#[test]
fn version_line_sits_right_above_quit_and_does_nothing() {
    let items = build(&State::Disconnected, &[], None, Lang::En);
    let n = items.len();
    assert_eq!(items[n - 1].id, "quit");
    assert_eq!(items[n - 2].id, "version");
    assert_eq!(items[n - 2].label, format!("ssh-jumper {}", env!("CARGO_PKG_VERSION")));
    assert_eq!(items[n - 2].kind, ItemKind::Info);
    assert!(!items[n - 2].enabled);
    assert_eq!(items[n - 3].kind, ItemKind::Separator);
    assert_eq!(parse_id("version"), None);
}

