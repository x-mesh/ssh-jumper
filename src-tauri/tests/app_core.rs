use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::profile::{CidrEntry, Profile, SshConfig};
use ssh_jumper_core::settings::{AppSettings, SETTINGS_FILE};
use ssh_jumper_core::state::OnExhausted;
use ssh_jumper_lib::app_core::{AppCore, AppError, PROFILES_FILE};
use ssh_jumper_lib::logfile::AppLog;

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ssh-jumper-test-{}-{}-{label}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn core(root: &Path) -> AppCore {
    let log = Arc::new(AppLog::open(&root.join("logs/app.log")));
    AppCore::new(root.join("config"), root.join("home"), log)
}

fn profile(id: &str, cidr: &str) -> Profile {
    Profile {
        id: id.into(),
        name: format!("name-{id}"),
        ssh: SshConfig {
            host: "bastion".into(),
            user: "me".into(),
            port: 22,
            identity_file: None,
            jump: vec![],
            config_file: None,
        },
        cidrs: vec![CidrEntry {
            cidr: cidr.into(),
            enabled: true,
        }],
        forwards: vec![],
        exclude: vec![],
        dns: None,
    }
}

#[test]
fn save_and_reload_round_trip() {
    let root = temp_dir("roundtrip");
    let c = core(&root);
    assert!(c.list_profiles().unwrap().is_empty());

    c.save_profile(profile("a", "10.0.0.0/8")).unwrap();
    c.save_profile(profile("b", "172.16.0.0/12")).unwrap();
    c.save_profile(profile("a", "192.168.0.0/16")).unwrap();

    let reloaded = core(&root).list_profiles().unwrap();
    assert_eq!(reloaded.len(), 2);
    assert_eq!(reloaded[0], profile("a", "192.168.0.0/16"));
    assert_eq!(reloaded[1], profile("b", "172.16.0.0/12"));
    assert!(!root.join("config/profiles.json.tmp").exists());

    c.delete_profile("a").unwrap();
    assert_eq!(
        c.list_profiles().unwrap(),
        vec![profile("b", "172.16.0.0/12")]
    );
    assert!(matches!(c.delete_profile("a"), Err(AppError::NotFound(_))));
}

#[test]
fn onboarding_only_for_a_fresh_install() {
    let root = temp_dir("onboard");
    let c = core(&root);
    assert!(c.should_onboard());

    c.set_onboarding_done(true).unwrap();
    assert!(!c.should_onboard(), "skipped or finished onboarding stays dismissed");
    c.set_onboarding_done(false).unwrap();

    c.save_profile(profile("a", "10.0.0.0/8")).unwrap();
    assert!(!c.should_onboard(), "an existing user with profiles is not onboarded");

    fs::write(root.join("config").join(PROFILES_FILE), "{ not json").unwrap();
    assert!(!c.should_onboard(), "a corrupt profile file is not a fresh install");
}

#[test]
fn onboarding_is_skipped_when_settings_are_unreadable() {
    let root = temp_dir("onboard-settings");
    let c = core(&root);
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("config").join(SETTINGS_FILE), "{ not json").unwrap();
    assert!(!c.should_onboard());
}

#[test]
fn invalid_profile_is_rejected_and_not_stored() {
    let root = temp_dir("invalid");
    let c = core(&root);
    assert!(matches!(
        c.save_profile(profile("a", "not-a-cidr")),
        Err(AppError::Invalid(_))
    ));
    assert!(c.list_profiles().unwrap().is_empty());
    assert!(!root.join("config").join(PROFILES_FILE).exists());
}

#[test]
fn corrupt_or_unknown_version_file_is_preserved() {
    for (label, content) in [
        ("corrupt", "{ this is not json"),
        ("version", r#"{"version": 99, "profiles": []}"#),
    ] {
        let root = temp_dir(label);
        let path = root.join("config").join(PROFILES_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        let c = core(&root);

        assert!(matches!(
            c.list_profiles(),
            Err(AppError::CorruptStore { .. })
        ));
        assert!(matches!(
            c.save_profile(profile("a", "10.0.0.0/8")),
            Err(AppError::CorruptStore { .. })
        ));
        assert!(matches!(
            c.delete_profile("a"),
            Err(AppError::CorruptStore { .. })
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
    }
}

#[test]
fn ssh_hosts_follow_includes() {
    let root = temp_dir("hosts");
    let ssh = root.join("home/.ssh");
    fs::create_dir_all(ssh.join("conf.d")).unwrap();
    fs::write(
        ssh.join("config"),
        "Host main *.wild\n  HostName x\nInclude conf.d/*.conf\nInclude extra\nHost last\n",
    )
    .unwrap();
    fs::write(ssh.join("conf.d/a.conf"), "Host alpha\n").unwrap();
    fs::write(ssh.join("conf.d/b.conf"), "Host beta main\n").unwrap();
    fs::write(ssh.join("conf.d/skip.txt"), "Host skipped\n").unwrap();
    fs::write(ssh.join("extra"), "Host extra-host\n").unwrap();

    let c = core(&root);
    assert_eq!(
        c.list_ssh_hosts(None),
        ["main", "last", "alpha", "beta", "extra-host"]
    );
}

#[test]
fn ssh_include_depth_is_limited_and_cycles_end() {
    let root = temp_dir("depth");
    let ssh = root.join("home/.ssh");
    fs::create_dir_all(&ssh).unwrap();
    fs::write(ssh.join("config"), "Host top\nInclude loop\n").unwrap();
    fs::write(ssh.join("loop"), "Host looped\nInclude loop\n").unwrap();

    let c = core(&root);
    assert_eq!(c.list_ssh_hosts(None), ["top", "looped"]);
    assert!(
        c.get_logs(0)
            .iter()
            .any(|e| e.level == Level::Warn && e.message.contains("깊이"))
    );
}

#[test]
fn missing_ssh_config_gives_empty_list_and_warning() {
    let root = temp_dir("nossh");
    let c = core(&root);
    assert!(c.list_ssh_hosts(None).is_empty());
    assert!(c.get_logs(0).iter().any(|e| e.level == Level::Warn));
}

#[test]
fn log_file_is_truncated_and_appended() {
    let root = temp_dir("logfile");
    let path = root.join("nested/dir/app.log");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "old content\n").unwrap();

    let log = AppLog::open(&path);
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
    log.push(Level::Info, "test", "first");
    log.push(Level::Error, "test", "line one\nline two");

    let text = fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].ends_with("INFO [test] first"));
    assert!(lines[1].ends_with("ERROR [test] line one line two"));
    assert_eq!(log.since(1).len(), 1);
}

#[test]
fn log_file_open_failure_keeps_memory_log() {
    let root = temp_dir("logfail");
    let blocker = root.join("file");
    fs::write(&blocker, "x").unwrap();

    let log = AppLog::open(&blocker.join("sub/app.log"));
    let entries = log.since(0);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].level, Level::Error);

    log.push(Level::Info, "test", "still works");
    assert_eq!(log.since(0).len(), 2);
}

#[test]
fn identity_files_lists_private_keys_that_have_a_pub_pair() {
    let root = temp_dir("keys");
    let ssh = root.join("home/.ssh");
    fs::create_dir_all(&ssh).unwrap();
    for name in ["id_ed25519", "id_ed25519.pub", "work_key", "work_key.pub", "known_hosts", "orphan.pub", "config"] {
        fs::write(ssh.join(name), "").unwrap();
    }
    let c = core(&root);
    assert_eq!(c.list_identity_files(), ["~/.ssh/id_ed25519", "~/.ssh/work_key"]);
}

#[test]
fn identity_files_without_ssh_dir_is_empty_with_warning() {
    let root = temp_dir("nokeys");
    let c = core(&root);
    assert!(c.list_identity_files().is_empty());
    assert!(c.get_logs(0).iter().any(|e| e.level == Level::Warn));
}

#[test]
fn custom_config_file_is_listed_and_default_path_maps_to_none() {
    let root = temp_dir("customcfg");
    let ssh = root.join("home/.ssh");
    fs::create_dir_all(&ssh).unwrap();
    fs::write(ssh.join("config"), "Host default-only\n").unwrap();
    fs::write(ssh.join("work_config"), "Host work-a work-b\n").unwrap();
    let c = core(&root);
    assert_eq!(c.list_ssh_hosts(Some("~/.ssh/work_config")), ["work-a", "work-b"]);
    assert_eq!(c.list_ssh_hosts(Some("~/.ssh/config")), ["default-only"]);
    assert_eq!(c.config_path(Some("~/.ssh/config")), None);
    assert_eq!(c.config_path(Some("  ")), None);
    assert_eq!(c.config_path(None), None);
    assert_eq!(
        c.config_path(Some("~/.ssh/work_config")),
        Some(ssh.join("work_config").to_string_lossy().into_owned())
    );
}

#[test]
fn settings_default_then_round_trip() {
    let root = temp_dir("settings");
    let core = core(&root);
    assert_eq!(core.get_settings().unwrap(), AppSettings::default());

    let mut s = AppSettings::default();
    s.reconnect.max_retries = 0;
    s.reconnect.on_exhausted = OnExhausted::Block;
    s.notify = false;
    core.save_settings(&s).unwrap();
    assert_eq!(core.get_settings().unwrap(), s);
    assert!(root.join("config").join(SETTINGS_FILE).is_file());
}

#[test]
fn invalid_or_corrupt_settings_are_errors() {
    let root = temp_dir("settings-bad");
    let core = core(&root);
    let mut s = AppSettings::default();
    s.reconnect.max_retries = 11;
    assert!(matches!(core.save_settings(&s), Err(AppError::InvalidSettings(_))));

    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("config").join(SETTINGS_FILE), "{not json").unwrap();
    assert!(matches!(core.get_settings(), Err(AppError::CorruptSettings { .. })));
}

#[test]
fn login_item_writes_and_removes_a_launch_agent_in_home() {
    let root = temp_dir("login");
    let core = core(&root);
    let plist = root.join("home/Library/LaunchAgents/com.sshjumper.app.plist");
    let dev = Path::new("/repo/target/debug/ssh-jumper");
    let app = Path::new("/Applications/ssh-jumper.app/Contents/MacOS/ssh-jumper");

    let status = core.login_item_status(dev);
    assert!(!status.enabled && !status.available && status.reason.is_some());
    assert!(matches!(core.set_login_item(dev, true), Err(AppError::LoginItem(_))));
    assert!(!plist.exists());

    let status = core.set_login_item(app, true).unwrap();
    assert!(status.enabled && status.available);
    let text = fs::read_to_string(&plist).unwrap();
    assert!(text.contains("<string>/Applications/ssh-jumper.app/Contents/MacOS/ssh-jumper</string>"));

    let status = core.set_login_item(app, false).unwrap();
    assert!(!status.enabled);
    assert!(!plist.exists());
    // 이미 꺼져 있어도 오류가 아니다.
    assert!(core.set_login_item(app, false).is_ok());
}

#[test]
fn app_errors_localize_to_english_with_inner_errors() {
    use ssh_jumper_core::i18n::Localize;
    let root = temp_dir("localize");
    let core = core(&root);
    let mut s = AppSettings::default();
    s.reconnect.max_retries = 11;
    let err = core.save_settings(&s).unwrap_err();
    assert!(err.localize().ko.starts_with("설정이 올바르지 않습니다: "));
    assert_eq!(
        err.localize().en,
        "The settings are invalid: Reconnect attempts must be between 0 and 10"
    );

    let not_found = core.delete_profile("nope").unwrap_err();
    assert_eq!(not_found.localize().en, "Profile not found: nope");
    assert_eq!(not_found.to_string(), not_found.localize().ko);

    let dev = Path::new("/repo/target/debug/ssh-jumper");
    let err = core.set_login_item(dev, true).unwrap_err();
    assert_eq!(
        err.localize().en,
        "Could not change launch at login: Available only when running from the installed app (.app)"
    );
}
