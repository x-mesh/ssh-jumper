use std::cell::RefCell;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{ErrorCode, Response};
use ssh_jumper_core::natlook::PfiocNatlook;
use ssh_jumper_core::pf_rules::PfShow;
use ssh_jumper_helper::resolver::ResolverDir;
use ssh_jumper_helper::{PfBackend, Session, peer_allowed, peer_uid};

const INFO: &str = include_str!("../../core/tests/fixtures/pfctl_info");
const MAIN_NAT: &str = include_str!("../../core/tests/fixtures/pfctl_main_nat");
const MAIN_RULES: &str = include_str!("../../core/tests/fixtures/pfctl_main_rules");
const ANCHOR_NAT: &str = include_str!("../../core/tests/fixtures/pfctl_anchor_nat");

/// 가짜 pf의 `pfctl -s …` 출력. 기본값은 대역 하나가 걸린 정상 상태다.
#[derive(Clone)]
struct Pf {
    info: String,
    main_nat: String,
    main_rules: String,
    anchor_nat: String,
    fail: bool,
    lo_skip: bool,
}

impl Default for Pf {
    fn default() -> Self {
        Self {
            info: INFO.into(),
            main_nat: MAIN_NAT.into(),
            main_rules: MAIN_RULES.into(),
            anchor_nat: ANCHOR_NAT.into(),
            fail: false,
            lo_skip: false,
        }
    }
}

#[derive(Default)]
struct Fake {
    calls: Rc<RefCell<Vec<String>>>,
    lo_skip: bool,
    pf: Rc<RefCell<Pf>>,
}

impl PfBackend for Fake {
    fn load_rules(&mut self, text: &str) -> Result<(), L10n> {
        self.calls.borrow_mut().push(format!("load:{text}"));
        Ok(())
    }
    fn flush(&mut self) -> Result<(), L10n> {
        self.calls.borrow_mut().push("flush".into());
        Ok(())
    }
    fn enable(&mut self) -> Result<u64, L10n> {
        self.calls.borrow_mut().push("enable".into());
        Ok(42)
    }
    fn release(&mut self, token: u64) -> Result<(), L10n> {
        self.calls.borrow_mut().push(format!("release:{token}"));
        Ok(())
    }
    fn lo_skip(&mut self) -> Result<bool, L10n> {
        Ok(self.lo_skip || self.pf.borrow().lo_skip)
    }
    fn show(&mut self, what: PfShow) -> Result<String, L10n> {
        let pf = self.pf.borrow();
        if pf.fail {
            return Err(L10n::raw("pfctl failed"));
        }
        Ok(match what {
            PfShow::Info => pf.info.clone(),
            PfShow::MainNat => pf.main_nat.clone(),
            PfShow::MainRules => pf.main_rules.clone(),
            PfShow::AnchorNat => pf.anchor_nat.clone(),
        })
    }
    fn natlook(&mut self, query: &PfiocNatlook) -> Result<PfiocNatlook, L10n> {
        self.calls.borrow_mut().push("natlook".into());
        let mut out = *query;
        out.rdaddr[..4].copy_from_slice(&[10, 1, 2, 3]);
        out.rdxport[..2].copy_from_slice(&443u16.to_be_bytes());
        Ok(out)
    }
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("sj-helper-{}-{name}", std::process::id()))
}

fn session(lo_skip: bool) -> (Session<Fake>, Rc<RefCell<Vec<String>>>) {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        calls: calls.clone(),
        lo_skip,
        pf: Rc::default(),
    };
    (Session::new(fake, ResolverDir::new(temp_dir("unused"))), calls)
}

const SET_RULES: &str = r#"{"op":"set_rules","cidrs":["10.0.0.0/8"],"listen_port":12300,"exclude":["192.0.2.1"]}"#;

#[test]
fn set_rules_loads_rendered_rules_and_enables_once() {
    let (mut s, calls) = session(false);
    assert_eq!(s.handle_line(SET_RULES.as_bytes()), Response::ok());
    assert_eq!(s.handle_line(SET_RULES.as_bytes()), Response::ok());
    let expected = ssh_jumper_core::pf_rules::render(
        &["10.0.0.0/8".parse().unwrap()],
        12300,
        &["192.0.2.1/32".parse().unwrap()],
    );
    let calls = calls.borrow();
    assert_eq!(
        *calls,
        vec![
            format!("load:{expected}"),
            "enable".to_string(),
            format!("load:{expected}"),
        ]
    );
    assert!(expected.contains("rdr pass on lo0 inet proto tcp from ! 127.0.0.1 to 10.0.0.0/8"));
}

#[test]
fn flush_calls_backend() {
    let (mut s, calls) = session(false);
    assert_eq!(s.handle_line(br#"{"op":"flush"}"#), Response::ok());
    assert_eq!(*calls.borrow(), vec!["flush".to_string()]);
}

#[test]
fn lo_skip_rejects_rules() {
    let (mut s, calls) = session(true);
    let r = s.handle_line(SET_RULES.as_bytes());
    assert_eq!(r.code, Some(ErrorCode::LoSkip));
    assert!(calls.borrow().is_empty());
}

#[test]
fn invalid_requests_never_reach_backend() {
    let (mut s, calls) = session(false);
    for line in [
        &b"not json"[..],
        br#"{"op":"run","cmd":"id"}"#,
        br#"{"op":"set_rules","cidrs":["127.0.0.0/8"],"listen_port":12300,"exclude":[]}"#,
        br#"{"op":"set_rules","cidrs":["10.0.0.0/8; rm -rf /"],"listen_port":12300,"exclude":[]}"#,
        br#"{"op":"set_rules","cidrs":["10.0.0.0/8"],"listen_port":80,"exclude":[]}"#,
        br#"{"op":"flush","extra":1}"#,
        br#"{"op":"set_resolvers","domains":["../etc/passwd"],"port":12300}"#,
        br#"{"op":"set_resolvers","domains":["a.com"],"port":80}"#,
        &[0xff, 0xfe, b'\n'],
    ] {
        let r = s.handle_line(line);
        assert_eq!(r.code, Some(ErrorCode::BadRequest), "{line:?}");
    }
    assert!(calls.borrow().is_empty());
}

#[test]
fn natlook_returns_original_destination() {
    let (mut s, _) = session(false);
    let line = r#"{"op":"natlook","peer":"127.0.0.1:50000","local":"127.0.0.1:12300"}"#;
    let r = s.handle_line(line.as_bytes());
    assert_eq!(
        r.dst,
        Some(SocketAddrV4::new(Ipv4Addr::new(10, 1, 2, 3), 443))
    );
}

#[test]
fn shutdown_flushes_and_releases_token() {
    let (mut s, calls) = session(false);
    s.handle_line(SET_RULES.as_bytes());
    calls.borrow_mut().clear();
    s.shutdown().unwrap();
    assert_eq!(
        *calls.borrow(),
        vec!["flush".to_string(), "release:42".to_string()]
    );
    calls.borrow_mut().clear();
    s.shutdown().unwrap();
    assert_eq!(*calls.borrow(), vec!["flush".to_string()]);
}

#[test]
fn peer_uid_check_accepts_current_and_rejects_other() {
    let (a, _b) = UnixStream::pair().unwrap();
    // SAFETY: getuid는 항상 성공한다.
    let me = unsafe { libc::getuid() };
    assert_eq!(peer_uid(&a).unwrap(), me);
    assert!(peer_allowed(&a, me).unwrap());
    assert!(!peer_allowed(&a, me.wrapping_add(1)).unwrap());
}

type Calls = Rc<RefCell<Vec<String>>>;

fn session_with_pf() -> (Session<Fake>, Calls, Rc<RefCell<Pf>>) {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let pf: Rc<RefCell<Pf>> = Rc::default();
    let fake = Fake {
        calls: calls.clone(),
        lo_skip: false,
        pf: pf.clone(),
    };
    (Session::new(fake, ResolverDir::new(temp_dir("unused"))), calls, pf)
}

const CHECK_PF: &[u8] = br#"{"op":"check_pf"}"#;

fn check_code(s: &mut Session<Fake>) -> Option<ErrorCode> {
    let r = s.handle_line(CHECK_PF);
    if r.ok { None } else { r.code }
}

#[test]
fn check_pf_without_rules_reads_nothing() {
    let (mut s, _, pf) = session_with_pf();
    pf.borrow_mut().fail = true;
    assert_eq!(s.handle_line(CHECK_PF), Response::ok());
}

#[test]
fn check_pf_passes_on_default_pf_conf() {
    let (mut s, _, _) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    assert_eq!(check_code(&mut s), None);
}

#[test]
fn check_pf_reports_pf_turned_off() {
    let (mut s, _, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    let disabled = INFO.replace("Status: Enabled", "Status: Disabled");
    pf.borrow_mut().info = disabled;
    assert_eq!(check_code(&mut s), Some(ErrorCode::PfDisabled));
}

#[test]
fn check_pf_reports_replaced_main_ruleset() {
    let (mut s, _, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    pf.borrow_mut().main_nat = "rdr-anchor \"other.vpn/*\" all\n".into();
    assert_eq!(check_code(&mut s), Some(ErrorCode::AnchorDetached));
}

#[test]
fn check_pf_reports_flushed_rules() {
    let (mut s, _, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    pf.borrow_mut().anchor_nat = "No ALTQ support in kernel\n".into();
    assert_eq!(check_code(&mut s), Some(ErrorCode::RulesMissing));
}

#[test]
fn check_pf_reports_lo_skip_turned_on_later() {
    let (mut s, _, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    pf.borrow_mut().lo_skip = true;
    assert_eq!(check_code(&mut s), Some(ErrorCode::LoSkip));
}

#[test]
fn check_pf_failure_is_not_a_conflict() {
    let (mut s, _, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    pf.borrow_mut().fail = true;
    assert_eq!(check_code(&mut s), Some(ErrorCode::PfctlFailed));
}

#[test]
fn check_pf_stops_after_flush() {
    let (mut s, _, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    assert!(s.handle_line(br#"{"op":"flush"}"#).ok);
    pf.borrow_mut().anchor_nat = String::new();
    assert_eq!(check_code(&mut s), None);
}

#[test]
fn set_rules_turns_pf_back_on_after_another_program_disabled_it() {
    let (mut s, calls, pf) = session_with_pf();
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    pf.borrow_mut().info = INFO.replace("Status: Enabled", "Status: Disabled");
    assert!(s.handle_line(SET_RULES.as_bytes()).ok);
    let calls = calls.borrow();
    let tail: Vec<&str> = calls.iter().skip(2).map(String::as_str).filter(|c| !c.starts_with("load:")).collect();
    assert_eq!(tail, ["release:42", "enable"]);
}
