use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh_jumper_core::logbuf::Level;
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::ssh::{EventFn, SshEvent, Supervisor, TERM_GRACE, query_config};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

fn script_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-sup-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_ssh(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("ssh");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct Harness {
    lines: Arc<Mutex<Vec<String>>>,
    log: LogFn,
    events: mpsc::UnboundedReceiver<SshEvent>,
    on_event: EventFn,
}

fn harness() -> Harness {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: LogFn = Arc::new(move |_: Level, source: &str, msg: &str| {
        if source == "ssh" {
            sink.lock().unwrap().push(msg.to_string());
        }
    });
    let (tx, events) = mpsc::unbounded_channel();
    let on_event: EventFn = Arc::new(move |e| {
        let _ = tx.send(e);
    });
    Harness {
        lines,
        log,
        events,
        on_event,
    }
}

async fn next(events: &mut mpsc::UnboundedReceiver<SshEvent>) -> SshEvent {
    tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("이벤트가 오지 않았습니다")
        .expect("이벤트 채널이 닫혔습니다")
}

#[tokio::test]
async fn reports_stderr_lines_and_exit_code() {
    let dir = script_dir("exit");
    let ssh = fake_ssh(&dir, "echo 'first line' >&2\necho 'second line' >&2\nexit 3");
    let mut h = harness();
    let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = unused.local_addr().unwrap().port();
    drop(unused);

    let _sup = Supervisor::spawn(&ssh, &["-N".into()], port, h.log.clone(), h.on_event.clone()).unwrap();

    // A parallel test can bind the port just released here, which makes the supervisor report Ready first.
    let exited = loop {
        match next(&mut h.events).await {
            SshEvent::Ready => continue,
            other => break other,
        }
    };
    assert_eq!(exited, SshEvent::Exited { code: Some(3) });
    assert_eq!(*h.lines.lock().unwrap(), vec!["first line", "second line"]);
}

#[tokio::test]
async fn reports_ready_when_socks_port_accepts_then_stop_terminates() {
    let dir = script_dir("ready");
    let ssh = fake_ssh(&dir, "exec sleep 30");
    let mut h = harness();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let sup = Supervisor::spawn(&ssh, &[], port, h.log.clone(), h.on_event.clone()).unwrap();
    assert_eq!(next(&mut h.events).await, SshEvent::Ready);

    let started = Instant::now();
    sup.stop().await;
    assert!(started.elapsed() < TERM_GRACE);
    assert_eq!(next(&mut h.events).await, SshEvent::Exited { code: None });
}

#[tokio::test]
async fn stop_escalates_to_sigkill_after_three_seconds() {
    let dir = script_dir("kill");
    let armed = dir.join("armed");
    let ssh = fake_ssh(
        &dir,
        &format!("trap '' TERM\ntouch '{}'\nwhile :; do sleep 0.05; done", armed.display()),
    );
    let mut h = harness();
    let sup = Supervisor::spawn(&ssh, &[], 1, h.log.clone(), h.on_event.clone()).unwrap();
    for _ in 0..500 {
        if armed.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(armed.exists(), "가짜 ssh가 TERM 무시를 설정하지 못했습니다");

    let started = Instant::now();
    sup.stop().await;
    assert!(started.elapsed() >= TERM_GRACE);
    assert_eq!(next(&mut h.events).await, SshEvent::Exited { code: None });
}

#[tokio::test]
async fn query_config_runs_the_configured_program_with_dash_g() {
    let dir = script_dir("dump");
    let ssh = fake_ssh(
        &dir,
        "[ \"$1\" = -G ] || exit 9\necho \"hostname 192.0.2.1\"\necho \"proxyjump bastion\"",
    );
    let dump = query_config(&ssh, &["--".into(), "target".into()]).await.unwrap();
    assert_eq!(dump.hostname.as_deref(), Some("192.0.2.1"));
    assert_eq!(dump.proxyjump.as_deref(), Some("bastion"));
}
