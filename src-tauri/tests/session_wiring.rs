use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use ssh_jumper_core::accounting::BucketSnapshot;
use ssh_jumper_core::i18n::{L10n, LanguagePref};
use ssh_jumper_core::profile::{CidrEntry, Profile, SshConfig};
use ssh_jumper_core::settings::AppSettings;
use ssh_jumper_core::state::{OnExhausted, ReconnectPolicy, State};
use ssh_jumper_engine::session::ConnectParams;
use ssh_jumper_lib::app_core::{AppCore, AppError};
use ssh_jumper_lib::logfile::AppLog;
use ssh_jumper_lib::session::{BoxFuture, Engine};

#[derive(Debug, Clone, PartialEq)]
enum Call {
    Connect(String, Vec<String>),
    Disconnect,
    SetEnabled(Vec<String>),
    ResetTraffic,
}

struct FakeEngine {
    calls: Mutex<Vec<Call>>,
    state: Mutex<State>,
    policies: Mutex<Vec<ReconnectPolicy>>,
}

impl FakeEngine {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            state: Mutex::new(State::Disconnected),
            policies: Mutex::new(Vec::new()),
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

    fn reset_traffic(&self) {
        self.calls.lock().unwrap().push(Call::ResetTraffic);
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
