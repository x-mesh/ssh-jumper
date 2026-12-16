use ssh_jumper_core::cidr::{self, CidrError};
use ssh_jumper_core::i18n::{L10n, Lang, LanguagePref, Localize};
use ssh_jumper_core::login_item;
use ssh_jumper_core::profile::{ForwardKind, ProfileError};
use ssh_jumper_core::ssh_args::SshArgsError;
use ssh_jumper_core::state::{Event, OnExhausted, ReconnectPolicy, State, transition};
use std::path::Path;

#[test]
fn lang_from_tag_picks_korean_only_for_ko() {
    assert_eq!(Lang::from_tag("ko-KR"), Lang::Ko);
    assert_eq!(Lang::from_tag("ko"), Lang::Ko);
    assert_eq!(Lang::from_tag("en-US"), Lang::En);
    assert_eq!(Lang::from_tag("ja"), Lang::En);
}

#[test]
fn language_pref_resolves_against_the_system_language() {
    assert_eq!(LanguagePref::System.resolve(Lang::Ko), Lang::Ko);
    assert_eq!(LanguagePref::System.resolve(Lang::En), Lang::En);
    assert_eq!(LanguagePref::Ko.resolve(Lang::En), Lang::Ko);
    assert_eq!(LanguagePref::En.resolve(Lang::Ko), Lang::En);
}

#[test]
fn cidr_errors_localize_to_english_and_keep_korean_display() {
    let err = cidr::parse("fe80::/10").unwrap_err();
    assert_eq!(err.to_string(), "IPv6 대역은 지원하지 않습니다: fe80::/10");
    assert_eq!(err.localize().ko, err.to_string());
    assert_eq!(err.localize().en, "IPv6 ranges are not supported: fe80::/10");
    assert_eq!(CidrError::Empty.localize().en, "The value is empty");
    assert_eq!(CidrError::TooMany(300).localize().en, "A profile can have at most 256 ranges: got 300");
}

#[test]
fn profile_errors_localize_and_compose_the_inner_error() {
    assert_eq!(
        ProfileError::UnknownVersion(2).localize().en,
        "Unsupported store version: 2"
    );
    assert_eq!(
        ProfileError::ZeroPort { field: "ssh.port" }.localize().en,
        "The ssh.port port cannot be 0"
    );
    assert_eq!(
        ProfileError::MissingDestination { kind: ForwardKind::Local }.localize().en,
        "A Local forward needs a destination (dest_host, dest_port)"
    );
    let wrapped = ProfileError::Cidr(CidrError::Empty);
    assert_eq!(wrapped.localize().en, "Invalid CIDR range: The value is empty");
    assert_eq!(wrapped.localize().ko, "대역이 올바르지 않습니다: 빈 문자열입니다");
    assert_eq!(wrapped.to_string(), wrapped.localize().ko);
}

#[test]
fn ssh_args_errors_localize_to_english() {
    let e = SshArgsError::LeadingDash { field: "host", value: "-x".into() };
    assert_eq!(e.localize().en, "The host value cannot start with '-': -x");
    assert_eq!(e.localize().ko, e.to_string());
}

#[test]
fn login_item_rejection_has_both_languages() {
    let err = login_item::bundled_executable(Path::new("/repo/target/debug/app")).unwrap_err();
    assert_eq!(err.en, "Available only when running from the installed app (.app)");
    assert!(err.ko.contains("설치한 앱"));
}

#[test]
fn state_transition_messages_carry_both_languages() {
    let policy = ReconnectPolicy::default();
    let (state, _) = transition(State::Connecting, Event::SshExited, &policy);
    let State::Error { message } = state else { panic!("{state:?}") };
    assert_eq!(message.ko, "ssh 연결에 실패했습니다");
    assert_eq!(message.en, "The ssh connection failed");

    let (state, _) = transition(State::Connected, Event::HelperLost, &policy);
    let State::Error { message } = state else { panic!("{state:?}") };
    assert_eq!(message.en, "The helper connection was lost");

    let block = ReconnectPolicy { max_retries: 0, on_exhausted: OnExhausted::Block };
    let (state, _) = transition(State::Connected, Event::SshExited, &block);
    let State::Blocked { message } = state else { panic!("{state:?}") };
    assert_eq!(message.get(Lang::Ko), "재연결에 실패해 대역을 막고 있습니다");
    assert_eq!(message.get(Lang::En), "Reconnection failed, so the ranges are blocked");

    let none = ReconnectPolicy { max_retries: 0, on_exhausted: OnExhausted::Release };
    let (state, _) = transition(State::Connected, Event::SshExited, &none);
    assert_eq!(state, State::Error { message: L10n::new("재연결에 실패했습니다", "Reconnection failed") });
}
