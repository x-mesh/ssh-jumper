use std::fs;
use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{self, Request, Response};
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::profile::SshConfig;
use ssh_jumper_core::state::{OnExhausted, ReconnectPolicy, State};
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::session::{ConnectParams, HelperLauncher, Session, SessionConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::watch;

struct CountingLauncher(Arc<AtomicUsize>, Option<L10n>);

impl HelperLauncher for CountingLauncher {
    async fn launch(&self) -> Result<(), L10n> {
        self.0.fetch_add(1, Ordering::SeqCst);
        self.1.clone().map_or(Ok(()), Err)
    }
}

struct Fixture {
    dir: PathBuf,
    launches: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Request>>>,
    logs: Arc<Mutex<Vec<String>>>,
    session: Session,
    socks: Option<TcpListener>,
}

impl Fixture {
    fn marker(&self) -> PathBuf {
        self.dir.join("marker")
    }

    fn ssh_runs(&self) -> usize {
        fs::read_to_string(self.dir.join("runs")).map_or(0, |s| s.lines().count())
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

/// 가짜 ssh: `-G`는 인자의 마지막 값(호스트)에 따라 고정된 설정을 출력한다.
/// 그 밖의 호출은 기록을 남기고, marker 파일이 생길 때까지 살아 있다가 255로 끝난다.
fn write_fake_ssh(dir: &Path) -> PathBuf {
    let path = dir.join("ssh");
    let body = format!(
        r#"#!/bin/sh
if [ "$1" = "-G" ]; then
  for a; do last=$a; done
  echo "$*" >> '{dir}/dumps'
  case "$last" in
    target) echo "hostname 10.9.9.9"; echo "proxyjump alice@hopa:2222" ;;
    hopa) echo "hostname 10.9.9.8"; echo "proxyjump hopb" ;;
    *) echo "hostname 127.0.0.1" ;;
  esac
  exit 0
fi
echo run >> '{dir}/runs'
while [ ! -e '{dir}/marker' ]; do sleep 0.05; done
exit 255
"#,
        dir = dir.display()
    );
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

async fn fixture(name: &str) -> Fixture {
    fixture_with(name, None).await
}

async fn fixture_with(name: &str, launch_error: Option<&str>) -> Fixture {
    // 상태 대기에는 제한 시간이 없어서, 버그가 있으면 테스트가 멈추는 대신 프로세스를 끝낸다.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        eprintln!("session 테스트가 120초 안에 끝나지 않았습니다");
        std::process::exit(1);
    });
    let dir = std::env::temp_dir().join(format!("sj-ses-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let requests: Arc<Mutex<Vec<Request>>> = Arc::default();
    let socket = dir.join("h.sock");
    let helper = UnixListener::bind(&socket).unwrap();
    let seen = requests.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = helper.accept().await.unwrap();
            let seen = seen.clone();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = BufReader::new(r).lines();
                while let Some(line) = lines.next_line().await.unwrap() {
                    let request = ipc::decode_request(&line).unwrap();
                    let response = match &request {
                        Request::Natlook { .. } => Response::dst("10.0.0.1:80".parse().unwrap()),
                        _ => Response::ok(),
                    };
                    seen.lock().unwrap().push(request);
                    w.write_all(ipc::encode_response(&response).as_bytes()).await.unwrap();
                }
            });
        }
    });

    let socks = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let logs: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = logs.clone();
    let log: LogFn = Arc::new(move |_: Level, _: &str, msg: &str| sink.lock().unwrap().push(msg.to_string()));
    let launches = Arc::new(AtomicUsize::new(0));
    let session = Session::start(
        SessionConfig {
            ssh_path: write_fake_ssh(&dir),
            helper_socket: socket,
            socks_port: socks.local_addr().unwrap().port(),
        },
        CountingLauncher(launches.clone(), launch_error.map(|ko| L10n::new(ko, "The administrator password prompt was canceled"))),
        log,
    );
    Fixture {
        dir,
        launches,
        requests,
        logs,
        session,
        socks: Some(socks),
    }
}

fn params(jump: &[&str], cidrs: &[&str]) -> ConnectParams {
    ConnectParams {
        ssh: SshConfig {
            host: "target".into(),
            user: String::new(),
            port: 0,
            identity_file: None,
            jump: jump.iter().map(|s| s.to_string()).collect(),
            config_file: None,
        },
        forwards: Vec::new(),
        cidrs: cidrs.iter().map(|s| s.to_string()).collect(),
        reconnect: ReconnectPolicy::default(),
    }
}

async fn wait_for(rx: &mut watch::Receiver<State>, want: impl Fn(&State) -> bool) -> State {
    rx.wait_for(want).await.expect("상태 채널이 닫혔습니다").clone()
}

async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..2000 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} 조건이 맞지 않았습니다");
}

fn set_rules(req: &Request) -> (&[impl std::fmt::Debug], &[Ipv4Addr]) {
    match req {
        Request::SetRules { cidrs, exclude, .. } => (cidrs, exclude),
        other => panic!("SetRules가 아닙니다: {other:?}"),
    }
}

#[tokio::test]
async fn connect_without_cidrs_skips_launcher_and_toggle_only_resends_rules() {
    let f = fixture("toggle").await;
    let mut state = f.session.subscribe();

    f.session.connect(params(&[], &[])).await;
    wait_for(&mut state, |s| *s == State::Connected).await;
    until("ssh 실행", || f.ssh_runs() == 1).await;
    assert_eq!(f.launches.load(Ordering::SeqCst), 0);
    assert!(f.requests().is_empty());

    f.session.set_enabled(&["10.0.0.0/8".into()]).await.unwrap();
    assert_eq!(f.launches.load(Ordering::SeqCst), 1);
    f.session
        .set_enabled(&["10.0.0.0/8".into(), "172.16.0.0/12".into()])
        .await
        .unwrap();
    f.session.set_enabled(&[]).await.unwrap();

    assert_eq!(f.launches.load(Ordering::SeqCst), 1);
    assert_eq!(f.ssh_runs(), 1, "토글은 ssh를 다시 띄우지 않아야 합니다");
    assert_eq!(f.session.state(), State::Connected);

    let requests = f.requests();
    assert_eq!(requests.len(), 3);
    let (first, exclude) = set_rules(&requests[0]);
    assert_eq!(first.len(), 1);
    assert_eq!(exclude, [Ipv4Addr::LOCALHOST], "첫 홉 체인 target -> hopa -> hopb의 주소여야 합니다");
    assert_eq!(set_rules(&requests[1]).0.len(), 2);
    assert_eq!(requests[2], Request::Flush);

    let snapshot = f.session.snapshot();
    assert_eq!(snapshot.len(), 1, "대역이 없으면 '기타'만 남아야 합니다");

    f.session.disconnect().await;
    assert_eq!(f.session.state(), State::Disconnected);
    assert_eq!(f.requests().len(), 4, "disconnect는 flush를 한 번 더 보냅니다");
    fs::write(f.marker(), "").unwrap();
}

#[tokio::test]
async fn jump_hosts_are_passed_to_the_first_hop_lookup() {
    let f = fixture("jump").await;
    let mut state = f.session.subscribe();

    f.session.connect(params(&["bob@hopb:22"], &["10.0.0.0/8"])).await;
    wait_for(&mut state, |s| *s == State::Connected).await;

    until("set_rules", || !f.requests().is_empty()).await;
    assert_eq!(f.launches.load(Ordering::SeqCst), 1);
    let requests = f.requests();
    assert_eq!(set_rules(&requests[0]).1, [Ipv4Addr::LOCALHOST]);
    let dumps = fs::read_to_string(f.dir.join("dumps")).unwrap();
    assert!(dumps.lines().any(|l| l == "-G -J bob@hopb:22 -- target"), "{dumps}");
    assert!(dumps.lines().any(|l| l == "-G -- hopb"), "{dumps}");

    f.session.disconnect().await;
    assert_eq!(f.requests().last(), Some(&Request::Flush));
    fs::write(f.marker(), "").unwrap();
}

#[tokio::test(start_paused = true)]
async fn three_failed_reconnects_flush_rules_and_end_in_error() {
    let mut f = fixture("retry").await;
    let mut state = f.session.subscribe();
    let started = tokio::time::Instant::now();

    f.session.connect(params(&[], &["10.0.0.0/8"])).await;
    wait_for(&mut state, |s| *s == State::Connected).await;
    assert_eq!(f.launches.load(Ordering::SeqCst), 1);

    // 이후의 ssh는 준비되지 못하고 곧바로 끝난다.
    drop(f.socks.take());
    fs::write(f.marker(), "").unwrap();

    let last = wait_for(&mut state, |s| matches!(s, State::Error { .. })).await;
    assert_eq!(
        last,
        State::Error {
            message: L10n::new("재연결에 실패했습니다", "Reconnection failed")
        }
    );
    assert!(started.elapsed() >= Duration::from_secs(1 + 3 + 9));
    let exits = f.logs.lock().unwrap().iter().filter(|l| l.contains("종료되었습니다")).count();
    assert_eq!(exits, 4, "처음 한 번과 재시도 세 번");
    until("flush", || f.requests().last() == Some(&Request::Flush)).await;
    let requests = f.requests();
    assert_eq!(requests.iter().filter(|r| **r == Request::Flush).count(), 1);
}

#[tokio::test]
async fn helper_launch_failure_reports_the_reason_without_starting_ssh_or_retrying() {
    let f = fixture_with("launchfail", Some("관리자 암호 입력이 취소되었습니다")).await;
    let mut state = f.session.subscribe();

    f.session.connect(params(&[], &["10.0.0.0/8"])).await;
    let State::Error { message } = wait_for(&mut state, |s| matches!(s, State::Error { .. })).await else {
        unreachable!()
    };

    assert!(message.ko.contains("관리자 암호 입력이 취소되었습니다"), "{message}");
    assert_eq!(
        message.en,
        "Could not prepare the helper: The administrator password prompt was canceled"
    );
    assert_eq!(f.launches.load(Ordering::SeqCst), 1);
    assert_eq!(f.ssh_runs(), 0);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.session.state(), State::Error { message });
    assert_eq!(f.launches.load(Ordering::SeqCst), 1, "재시도하지 않아야 합니다");
    assert!(f.requests().is_empty());
}

#[tokio::test]
async fn block_policy_keeps_rules_until_disconnect() {
    let mut f = fixture("block").await;
    let mut state = f.session.subscribe();
    let mut p = params(&[], &["10.0.0.0/8"]);
    p.reconnect = ReconnectPolicy {
        max_retries: 1,
        on_exhausted: OnExhausted::Block,
    };

    f.session.connect(p).await;
    wait_for(&mut state, |s| *s == State::Connected).await;
    drop(f.socks.take());
    fs::write(f.marker(), "").unwrap();

    wait_for(&mut state, |s| matches!(s, State::Blocked { .. })).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(matches!(f.session.state(), State::Blocked { .. }));
    assert!(
        !f.requests().contains(&Request::Flush),
        "차단 중에는 규칙을 비우지 않아야 합니다: {:?}",
        f.requests()
    );

    f.session.disconnect().await;
    assert_eq!(f.session.state(), State::Disconnected);
    until("flush", || f.requests().last() == Some(&Request::Flush)).await;
}
