use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use ssh_jumper_core::accounting::BucketSnapshot;
use ssh_jumper_core::i18n::{L10n, LanguagePref};
use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::profile::{CidrEntry, Profile, SshConfig};
use ssh_jumper_core::network::{CurrentNetwork, Starter};
use ssh_jumper_core::settings::{AppSettings, AutoConnect, AutoConnectMode, TrustedNetwork};
use ssh_jumper_core::state::{OnExhausted, ReconnectPolicy, State};
use ssh_jumper_engine::session::{ConnectParams, DnsParams};
use ssh_jumper_lib::app_core::{AppCore, AppError, AutoOutcome, HelperStatus};
use ssh_jumper_lib::helper_install::{HelperReport, HelperState};
use ssh_jumper_lib::logfile::AppLog;
use ssh_jumper_lib::session::{BoxFuture, Engine};

#[derive(Debug, Clone, PartialEq)]
enum Call {
    Connect(String, Vec<String>),
    Disconnect,
    SetEnabled(Vec<String>),
    ResetTraffic,
    UninstallHelper,
}

struct FakeEngine {
    calls: Mutex<Vec<Call>>,
    state: Mutex<State>,
    policies: Mutex<Vec<ReconnectPolicy>>,
    dns: Mutex<Vec<Option<DnsParams>>>,
    latency: Mutex<Latency>,
    pf_warning: Mutex<Option<L10n>>,
    helper: Mutex<HelperReport>,
}

impl FakeEngine {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            state: Mutex::new(State::Disconnected),
            policies: Mutex::new(Vec::new()),
            dns: Mutex::new(Vec::new()),
            latency: Mutex::new(Latency::Pending),
            pf_warning: Mutex::new(None),
            helper: Mutex::new(helper_report(HelperState::Ready)),
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }
}

impl Engine for FakeEngine {
    fn connect(&self, params: ConnectParams) -> BoxFuture<'_, Result<(), L10n>> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Connect(params.ssh.host, params.cidrs));
            self.policies.lock().unwrap().push(params.reconnect);
            self.dns.lock().unwrap().push(params.dns);
            *self.state.lock().unwrap() = State::Connected;
            Ok(())
        })
    }

    fn disconnect(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::Disconnect);
            *self.state.lock().unwrap() = State::Disconnected;
        })
    }

    fn set_enabled(&self, cidrs: Vec<String>) -> BoxFuture<'_, Result<(), L10n>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::SetEnabled(cidrs));
            Ok(())
        })
    }

    fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn latency(&self) -> Latency {
        *self.latency.lock().unwrap()
    }

    fn pf_warning(&self) -> Option<L10n> {
        self.pf_warning.lock().unwrap().clone()
    }

    fn reset_traffic(&self) {
        self.calls.lock().unwrap().push(Call::ResetTraffic);
    }

    fn helper_report(&self) -> BoxFuture<'_, Result<HelperReport, L10n>> {
        Box::pin(async move { Ok(self.helper.lock().unwrap().clone()) })
    }

    fn uninstall_helper(&self) -> BoxFuture<'_, Result<(), L10n>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(Call::UninstallHelper);
            *self.helper.lock().unwrap() = helper_report(HelperState::NotInstalled);
            Ok(())
        })
    }

    fn snapshot(&self) -> Vec<BucketSnapshot> {
        vec![BucketSnapshot {
            cidr: "10.0.0.0/8".into(),
            bytes_out: 1,
            bytes_in: 2,
            active: 3,
            total: 4,
            hosts: Vec::new(),
            untracked: 0,
        }]
    }
}

fn helper_report(state: HelperState) -> HelperReport {
    HelperReport {
        message: L10n::new(
            format!("상태 {}", state.name()),
            format!("state {}", state.name()),
        ),
        state,
    }
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn setup(label: &str) -> (AppCore, Arc<FakeEngine>, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "ssh-jumper-wiring-{}-{}-{label}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let log = Arc::new(AppLog::open(&root.join("logs/app.log")));
    let engine = FakeEngine::new();
    let core = AppCore::with_engine(root.join("config"), root.join("home"), log, engine.clone());
    (core, engine, root)
}

fn profile(id: &str, host: &str, cidrs: &[(&str, bool)]) -> Profile {
    Profile {
        id: id.into(),
        name: format!("name-{id}"),
        ssh: SshConfig {
            host: host.into(),
            user: "me".into(),
            port: 22,
            identity_file: None,
            jump: vec![],
            config_file: None,
        },
        cidrs: cidrs
            .iter()
            .map(|(cidr, enabled)| CidrEntry {
                cidr: (*cidr).into(),
                enabled: *enabled,
            })
            .collect(),
        forwards: vec![],
        exclude: vec![],
        dns: None,
    }
}

fn two_cidrs() -> [(&'static str, bool); 2] {
    [("10.0.0.0/8", true), ("172.16.0.0/12", true)]
}

fn enabled_of(core: &AppCore, id: &str) -> Vec<(String, bool)> {
    let p = core
        .list_profiles()
        .unwrap()
        .into_iter()
        .find(|p| p.id == id)
        .unwrap();
    p.cidrs.into_iter().map(|c| (c.cidr, c.enabled)).collect()
}

#[tokio::test]
async fn toggle_is_saved_and_not_sent_to_engine_while_disconnected() {
    let (core, engine, _root) = setup("idle");
    core.save_profile(profile("a", "hostA", &two_cidrs())).unwrap();

    core.set_cidr_enabled("a", "10.0.0.0/8", false).await.unwrap();

    assert_eq!(
        enabled_of(&core, "a"),
        vec![("10.0.0.0/8".into(), false), ("172.16.0.0/12".into(), true)]
    );
    assert!(engine.calls().is_empty());
}

#[tokio::test]
async fn toggle_while_connected_sends_enabled_cidrs_to_engine() {
    let (core, engine, _root) = setup("live");
    core.save_profile(profile("a", "hostA", &two_cidrs())).unwrap();
    core.connect("a").await.unwrap();
    engine.clear();

    core.set_cidr_enabled("a", "10.0.0.0/8", false).await.unwrap();
    assert_eq!(engine.calls(), vec![Call::SetEnabled(vec!["172.16.0.0/12".into()])]);

    core.set_cidr_enabled("a", "10.0.0.0/8", true).await.unwrap();
    assert_eq!(
        engine.calls()[1],
        Call::SetEnabled(vec!["10.0.0.0/8".into(), "172.16.0.0/12".into()])
    );
}

#[tokio::test]
async fn toggling_another_profile_does_not_touch_the_engine() {
    let (core, engine, _root) = setup("other");
    core.save_profile(profile("a", "hostA", &two_cidrs())).unwrap();
    core.save_profile(profile("b", "hostB", &two_cidrs())).unwrap();
    core.connect("a").await.unwrap();
    engine.clear();

    core.set_cidr_enabled("b", "10.0.0.0/8", false).await.unwrap();

    assert!(engine.calls().is_empty());
    assert!(!enabled_of(&core, "b")[0].1);
}

#[tokio::test]
async fn set_all_enabled_changes_every_cidr() {
    let (core, engine, _root) = setup("all");
    core.save_profile(profile("a", "hostA", &two_cidrs())).unwrap();
    core.connect("a").await.unwrap();
    engine.clear();

    core.set_all_enabled("a", false).await.unwrap();
    assert!(enabled_of(&core, "a").iter().all(|(_, on)| !on));
    assert_eq!(engine.calls(), vec![Call::SetEnabled(vec![])]);

    core.set_all_enabled("a", true).await.unwrap();
    assert!(enabled_of(&core, "a").iter().all(|(_, on)| *on));
    assert_eq!(
        engine.calls()[1],
        Call::SetEnabled(vec!["10.0.0.0/8".into(), "172.16.0.0/12".into()])
    );
}

#[tokio::test]
async fn connecting_another_profile_disconnects_first() {
    let (core, engine, _root) = setup("switch");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    core.save_profile(profile("b", "hostB", &[("172.16.0.0/12", false)])).unwrap();

    core.connect("a").await.unwrap();
    core.connect("b").await.unwrap();

    assert_eq!(
        engine.calls(),
        vec![
            Call::Connect("hostA".into(), vec!["10.0.0.0/8".into()]),
            Call::Disconnect,
            Call::Connect("hostB".into(), vec![]),
        ]
    );
    let status = core.get_status().unwrap();
    assert_eq!(status.state, "connected");
    assert_eq!(status.profile_id.as_deref(), Some("b"));
    assert_eq!(status.cidrs.len(), 1);
}

#[tokio::test]
async fn unknown_profile_or_cidr_is_an_error() {
    let (core, engine, _root) = setup("missing");
    core.save_profile(profile("a", "hostA", &two_cidrs())).unwrap();

    assert!(matches!(core.connect("nope").await, Err(AppError::NotFound(_))));
    assert!(matches!(
        core.set_all_enabled("nope", true).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        core.set_cidr_enabled("nope", "10.0.0.0/8", true).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        core.set_cidr_enabled("a", "192.168.0.0/16", true).await,
        Err(AppError::CidrNotFound { .. })
    ));
    assert!(engine.calls().is_empty());
}

#[tokio::test]
async fn traffic_maps_engine_snapshot() {
    let (core, _engine, _root) = setup("traffic");
    let traffic = core.get_traffic();
    assert_eq!(traffic.len(), 1);
    assert_eq!(traffic[0].cidr, "10.0.0.0/8");
    assert_eq!(
        (traffic[0].bytes_out, traffic[0].bytes_in, traffic[0].active, traffic[0].total),
        (1, 2, 3, 4)
    );
}

#[tokio::test]
async fn reset_traffic_reaches_engine() {
    let (core, engine, _root) = setup("reset-traffic");
    core.reset_traffic();
    assert_eq!(engine.calls(), vec![Call::ResetTraffic]);
}


fn blocked() -> State {
    State::Blocked {
        message: L10n::new(
            "재연결에 실패해 대역을 막고 있습니다",
            "Reconnection failed, so the ranges are blocked",
        ),
    }
}

#[tokio::test]
async fn reconnecting_a_blocked_profile_does_not_release_it_first() {
    let (core, engine, _root) = setup("resume-blocked");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    core.connect("a").await.unwrap();
    *engine.state.lock().unwrap() = blocked();

    core.connect("a").await.unwrap();

    assert_eq!(
        engine.calls(),
        vec![
            Call::Connect("hostA".into(), vec!["10.0.0.0/8".into()]),
            Call::Connect("hostA".into(), vec!["10.0.0.0/8".into()]),
        ]
    );
}

#[tokio::test]
async fn connecting_another_profile_while_blocked_disconnects_first() {
    let (core, engine, _root) = setup("switch-blocked");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    core.save_profile(profile("b", "hostB", &[])).unwrap();
    core.connect("a").await.unwrap();
    *engine.state.lock().unwrap() = blocked();

    core.connect("b").await.unwrap();

    assert_eq!(engine.calls()[1], Call::Disconnect);
}

#[tokio::test]
async fn blocked_status_carries_the_message() {
    let (core, engine, _root) = setup("blocked-status");
    *engine.state.lock().unwrap() = blocked();
    let status = core.get_status().unwrap();
    assert_eq!(status.state, "blocked");
    assert_eq!(status.message.as_deref(), Some("재연결에 실패해 대역을 막고 있습니다"));
}

#[tokio::test]
async fn status_message_follows_the_language_setting() {
    let (core, engine, _root) = setup("status-language");
    *engine.state.lock().unwrap() = blocked();
    core.save_settings(&AppSettings {
        language: LanguagePref::En,
        ..AppSettings::default()
    })
    .unwrap();
    assert_eq!(
        core.get_status().unwrap().message.as_deref(),
        Some("Reconnection failed, so the ranges are blocked")
    );
    core.save_settings(&AppSettings::default()).unwrap();
    assert_eq!(
        core.get_status().unwrap().message.as_deref(),
        Some("재연결에 실패해 대역을 막고 있습니다")
    );
}

#[tokio::test]
async fn connect_uses_the_saved_reconnect_policy() {
    let (core, engine, _root) = setup("policy");
    core.save_profile(profile("a", "hostA", &[])).unwrap();
    core.connect("a").await.unwrap();

    let policy = ReconnectPolicy {
        max_retries: 7,
        on_exhausted: OnExhausted::Block,
    };
    core.save_settings(&AppSettings {
        reconnect: policy,
        notify: false,
        ..AppSettings::default()
    })
    .unwrap();
    core.disconnect().await;
    core.connect("a").await.unwrap();

    assert_eq!(*engine.policies.lock().unwrap(), vec![ReconnectPolicy::default(), policy]);
}

#[tokio::test]
async fn profile_dns_is_passed_to_the_engine_normalized() {
    use ssh_jumper_core::profile::DnsConfig;
    let (core, engine, _root) = setup("dns");
    let mut with_dns = profile("a", "hostA", &[]);
    with_dns.dns = Some(DnsConfig {
        server: "10.0.0.2:5353".into(),
        domains: vec!["Corp.Example.com".into(), "internal".into()],
    });
    let mut no_domains = profile("b", "hostB", &[]);
    no_domains.dns = Some(DnsConfig {
        server: "10.0.0.2".into(),
        domains: vec![],
    });
    core.save_profile(with_dns).unwrap();
    core.save_profile(no_domains).unwrap();

    core.connect("a").await.unwrap();
    core.connect("b").await.unwrap();

    let seen = engine.dns.lock().unwrap().clone();
    let dns = seen[0].as_ref().expect("도메인이 있으면 DNS를 넘깁니다");
    assert_eq!(dns.server, "10.0.0.2:5353".parse().unwrap());
    assert_eq!(dns.domains, ["corp.example.com", "internal"]);
    assert!(seen[1].is_none(), "도메인이 없으면 DNS를 쓰지 않습니다");
}

#[tokio::test]
async fn status_reports_latency_only_while_connected() {
    let (core, engine, _root) = setup("latency");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    core.connect("a").await.unwrap();
    assert_eq!(core.get_status().unwrap().latency_state, "pending");

    *engine.latency.lock().unwrap() = Latency::Ms(42);
    let status = core.get_status().unwrap();
    assert_eq!((status.latency_ms, status.latency_state.as_str()), (Some(42), "ok"));

    *engine.latency.lock().unwrap() = Latency::Timeout;
    let status = core.get_status().unwrap();
    assert_eq!((status.latency_ms, status.latency_state.as_str()), (None, "timeout"));

    *engine.latency.lock().unwrap() = Latency::Unavailable;
    assert_eq!(core.get_status().unwrap().latency_state, "unavailable");

    // 연결이 끊기면 이전 값이 엔진에 남아 있어도 보이지 않는다.
    *engine.latency.lock().unwrap() = Latency::Ms(42);
    core.disconnect().await;
    let status = core.get_status().unwrap();
    assert_eq!((status.latency_ms, status.latency_state.as_str()), (None, "pending"));
}

#[tokio::test]
async fn status_reports_pf_warning_only_while_active() {
    let (core, engine, _root) = setup("pfwarn");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    *engine.pf_warning.lock().unwrap() = Some(L10n::new("pf 충돌", "pf conflict"));
    assert_eq!(core.get_status().unwrap().pf_warning, None, "연결 전에는 남은 경고를 보이지 않는다");

    core.connect("a").await.unwrap();
    assert!(core.get_status().unwrap().pf_warning.is_some());
    assert!(core.pf_warning().is_some());

    core.disconnect().await;
    assert_eq!(core.get_status().unwrap().pf_warning, None);
}

fn network(ip: &str, mac: &str) -> CurrentNetwork {
    CurrentNetwork { gateway_ip: ip.into(), gateway_mac: mac.into(), interface: "en0".into() }
}

fn auto_settings(mode: AutoConnectMode, trusted: &[CurrentNetwork]) -> AppSettings {
    AppSettings {
        auto_connect: AutoConnect {
            mode,
            profile_id: Some("a".into()),
            trusted: trusted
                .iter()
                .map(|n| TrustedNetwork {
                    gateway_ip: n.gateway_ip.clone(),
                    gateway_mac: n.gateway_mac.clone(),
                    label: String::new(),
                })
                .collect(),
        },
        ..AppSettings::default()
    }
}

const HOME_NET: (&str, &str) = ("10.9.0.1", "aa:bb:cc:dd:ee:01");
const CAFE_NET: (&str, &str) = ("192.168.0.1", "a4:83:e7:01:02:03");

#[tokio::test]
async fn auto_connect_follows_trust_and_never_fights_the_user() {
    let (core, engine, _root) = setup("auto");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    let home = network(HOME_NET.0, HOME_NET.1);
    let cafe = network(CAFE_NET.0, CAFE_NET.1);
    core.save_settings(&auto_settings(AutoConnectMode::Network, std::slice::from_ref(&home))).unwrap();
    let mut previous = None;

    // 시작할 때 신뢰하지 않는 네트워크면 연결한다.
    let out = core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap();
    assert_eq!(out, AutoOutcome::Connected { profile: "name-a".into() });
    assert_eq!(core.started_by(), Some(Starter::Auto));
    assert_eq!(engine.calls(), vec![Call::Connect("hostA".into(), vec!["10.0.0.0/8".into()])]);

    // 같은 네트워크에서는 아무것도 하지 않고, 기본 경로가 잠시 없어져도 그대로다.
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert_eq!(core.auto_connect_step(None, &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert_eq!(engine.calls().len(), 1);

    // 신뢰 네트워크로 옮기면 자동으로 시작한 연결을 끊는다.
    assert_eq!(core.auto_connect_step(Some(&home), &mut previous).await.unwrap(), AutoOutcome::Disconnected);
    assert_eq!(engine.calls()[1], Call::Disconnect);
    assert_eq!(core.started_by(), None);

    // 직접 끊으면 같은 네트워크에서 다시 연결하지 않고, 네트워크가 바뀌면 다시 연결한다.
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Connected { profile: "name-a".into() });
    core.disconnect().await;
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert_eq!(core.auto_connect_step(Some(&home), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert!(matches!(
        core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(),
        AutoOutcome::Connected { .. }
    ));

    // 직접 연결한 연결은 신뢰 네트워크로 옮겨도 끊지 않는다.
    core.connect("a").await.unwrap();
    assert_eq!(core.started_by(), Some(Starter::Manual));
    assert_eq!(core.auto_connect_step(Some(&home), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert_eq!(engine.state(), State::Connected);
}

#[tokio::test]
async fn launch_mode_connects_once_and_off_does_nothing() {
    let (core, engine, _root) = setup("auto-launch");
    core.save_profile(profile("a", "hostA", &[])).unwrap();
    let cafe = network(CAFE_NET.0, CAFE_NET.1);
    let mut previous = None;

    core.save_settings(&auto_settings(AutoConnectMode::Off, &[])).unwrap();
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert!(engine.calls().is_empty());

    // 꺼져 있는 동안에도 네트워크는 기억하므로, 나중에 켜도 시작 때 한 번 연결하는 동작이 되살아나지 않는다.
    core.save_settings(&auto_settings(AutoConnectMode::Launch, &[])).unwrap();
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Nothing);

    let mut fresh = None;
    assert!(matches!(
        core.auto_connect_step(Some(&cafe), &mut fresh).await.unwrap(),
        AutoOutcome::Connected { .. }
    ));
    core.disconnect().await;
    let other = network("172.16.0.1", "11:22:33:44:55:66");
    assert_eq!(core.auto_connect_step(Some(&other), &mut fresh).await.unwrap(), AutoOutcome::Nothing);
}

#[tokio::test]
async fn saving_auto_connect_requires_an_existing_profile() {
    let (core, _engine, _root) = setup("auto-validate");
    let err = core.save_settings(&auto_settings(AutoConnectMode::Network, &[])).unwrap_err();
    assert!(matches!(err, AppError::InvalidSettings(_)), "{err:?}");
    core.save_profile(profile("a", "hostA", &[])).unwrap();
    core.save_settings(&auto_settings(AutoConnectMode::Network, &[])).unwrap();
    assert_eq!(core.get_settings().unwrap().auto_connect.mode, AutoConnectMode::Network);
    core.save_settings(&AppSettings::default()).unwrap();
}

#[tokio::test]
async fn a_failed_auto_connect_is_not_retried_on_the_same_network() {
    let (core, engine, root) = setup("auto-missing");
    // 다른 앱 버전이나 손으로 고친 파일처럼, 없는 프로필을 가리키는 설정이 디스크에 있는 경우.
    let settings = serde_json::to_string(&auto_settings(AutoConnectMode::Network, &[])).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("config").join(ssh_jumper_core::settings::SETTINGS_FILE), settings).unwrap();
    let cafe = network(CAFE_NET.0, CAFE_NET.1);
    let mut previous = None;
    assert!(core.auto_connect_step(Some(&cafe), &mut previous).await.is_err());
    assert_eq!(core.auto_connect_step(Some(&cafe), &mut previous).await.unwrap(), AutoOutcome::Nothing);
    assert!(engine.calls().is_empty());
}

#[tokio::test]
async fn deleting_the_auto_connect_profile_turns_auto_connect_off() {
    let (core, _engine, _root) = setup("auto-delete");
    core.save_profile(profile("a", "hostA", &[])).unwrap();
    core.save_profile(profile("b", "hostB", &[])).unwrap();
    core.save_settings(&auto_settings(AutoConnectMode::Network, &[])).unwrap();
    core.delete_profile("b").unwrap();
    assert_eq!(core.get_settings().unwrap().auto_connect.mode, AutoConnectMode::Network);
    core.delete_profile("a").unwrap();
    let auto = core.get_settings().unwrap().auto_connect;
    assert_eq!(auto.mode, AutoConnectMode::Off);
    assert_eq!(auto.profile_id, None);
    // 꺼진 뒤에는 다른 설정도 다시 저장할 수 있어야 한다.
    core.save_settings(&core.get_settings().unwrap()).unwrap();
}

#[tokio::test]
async fn helper_cannot_be_removed_while_connected() {
    let (core, engine, _root) = setup("helper-busy");
    core.save_profile(profile("a", "hostA", &[("10.0.0.0/8", true)])).unwrap();
    core.connect("a").await.unwrap();
    engine.clear();

    let err = core.uninstall_helper().await.unwrap_err();

    assert!(matches!(err, AppError::HelperBusy), "{err:?}");
    assert!(engine.calls().is_empty());
}

#[tokio::test]
async fn removing_the_helper_returns_the_new_status() {
    let (core, engine, _root) = setup("helper-remove");

    let status = core.uninstall_helper().await.unwrap();

    assert_eq!(engine.calls(), vec![Call::UninstallHelper]);
    assert_eq!(
        status,
        HelperStatus {
            state: "not_installed".into(),
            message: "상태 not_installed".into(),
            removable: false,
        }
    );
}

#[tokio::test]
async fn helper_is_removable_only_when_present_and_disconnected() {
    let (core, engine, _root) = setup("helper-removable");
    core.save_profile(profile("a", "hostA", &[])).unwrap();

    *engine.helper.lock().unwrap() = helper_report(HelperState::NotInstalled);
    assert!(!core.helper_status().await.unwrap().removable);

    *engine.helper.lock().unwrap() = helper_report(HelperState::Ready);
    let status = core.helper_status().await.unwrap();
    assert_eq!((status.state.as_str(), status.removable), ("ready", true));

    core.connect("a").await.unwrap();
    assert!(!core.helper_status().await.unwrap().removable);
}

#[tokio::test]
async fn helper_message_follows_the_language_setting() {
    let (core, _engine, _root) = setup("helper-language");
    core.save_settings(&AppSettings {
        language: LanguagePref::En,
        ..AppSettings::default()
    })
    .unwrap();
    assert_eq!(core.helper_status().await.unwrap().message, "state ready");
}
