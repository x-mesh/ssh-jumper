use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::socks5::Socks5Error;
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::latency::{Probe, probe, run};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TARGET: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, 1), 22);

enum Reply {
    Success,
    Failure(u8),
    Never,
}

/// 인사에는 바로 답하고 CONNECT에는 `delay` 뒤에 `reply`로 답하는 가짜 SOCKS 서버.
/// 포트, 받은 요청 목적지, 연결 수를 돌려준다.
async fn socks_server(delay: Duration, reply: Reply) -> (u16, Arc<Mutex<Vec<SocketAddrV4>>>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requested = Arc::new(Mutex::new(Vec::new()));
    let accepted = Arc::new(AtomicUsize::new(0));
    let reply = Arc::new(reply);
    let (seen, count) = (requested.clone(), accepted.clone());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            count.fetch_add(1, Ordering::SeqCst);
            let (seen, reply) = (seen.clone(), reply.clone());
            tokio::spawn(async move {
                let mut greeting = [0u8; 3];
                s.read_exact(&mut greeting).await.unwrap();
                s.write_all(&[5, 0]).await.unwrap();
                let mut req = [0u8; 10];
                s.read_exact(&mut req).await.unwrap();
                seen.lock().unwrap().push(SocketAddrV4::new(
                    Ipv4Addr::new(req[4], req[5], req[6], req[7]),
                    u16::from_be_bytes([req[8], req[9]]),
                ));
                tokio::time::sleep(delay).await;
                match *reply {
                    Reply::Success => s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap(),
                    Reply::Failure(code) => s.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap(),
                    Reply::Never => std::future::pending::<()>().await,
                }
                // 클라이언트가 닫을 때까지 연결을 유지한다.
                let mut rest = Vec::new();
                let _ = s.read_to_end(&mut rest).await;
            });
        }
    });
    (port, requested, accepted)
}

type Lines = Arc<Mutex<Vec<(Level, String)>>>;

fn log_sink() -> (LogFn, Lines) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: LogFn = Arc::new(move |level: Level, _: &str, msg: &str| sink.lock().unwrap().push((level, msg.to_string())));
    (log, lines)
}

#[tokio::test]
async fn probe_measures_the_time_until_the_socks_reply() {
    let (port, requested, _) = socks_server(Duration::from_millis(120), Reply::Success).await;
    let Probe::Rtt(rtt) = probe(port, TARGET, Duration::from_secs(5)).await else {
        panic!("성공 응답을 측정해야 합니다");
    };
    assert!(rtt >= Duration::from_millis(115), "응답 지연보다 짧습니다: {rtt:?}");
    assert!(rtt < Duration::from_millis(400), "응답 지연보다 너무 깁니다: {rtt:?}");
    assert_eq!(*requested.lock().unwrap(), vec![TARGET]);
}

#[tokio::test]
async fn probe_reports_a_failure_reply_as_rejected() {
    let (port, _, _) = socks_server(Duration::ZERO, Reply::Failure(2)).await;
    assert_eq!(
        probe(port, TARGET, Duration::from_secs(5)).await,
        Probe::Rejected(Socks5Error::NotAllowed)
    );
}

#[tokio::test]
async fn probe_times_out_when_the_reply_never_comes() {
    let (port, _, _) = socks_server(Duration::ZERO, Reply::Never).await;
    assert_eq!(probe(port, TARGET, Duration::from_millis(200)).await, Probe::Timeout);
}

#[tokio::test]
async fn probe_fails_when_the_socks_port_is_closed() {
    let port = {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        listener.local_addr().unwrap().port()
    };
    assert!(matches!(probe(port, TARGET, Duration::from_secs(5)).await, Probe::Failed(_)));
}

#[tokio::test]
async fn run_records_the_round_trip_and_keeps_probing() {
    let (port, _, accepted) = socks_server(Duration::from_millis(30), Reply::Success).await;
    let latency = Arc::new(Mutex::new(Latency::Pending));
    let (log, _) = log_sink();
    let task = tokio::spawn(run(port, TARGET, Duration::from_millis(60), Duration::from_secs(5), latency.clone(), log));
    tokio::time::sleep(Duration::from_millis(400)).await;
    task.abort();
    let Latency::Ms(ms) = *latency.lock().unwrap() else {
        panic!("지연이 기록되어야 합니다");
    };
    assert!((25..300).contains(&ms), "{ms}ms");
    assert!(accepted.load(Ordering::SeqCst) >= 3, "계속 측정해야 합니다");
}

#[tokio::test]
async fn run_stops_after_the_first_failure_reply_and_logs_once() {
    let (port, _, accepted) = socks_server(Duration::ZERO, Reply::Failure(5)).await;
    let latency = Arc::new(Mutex::new(Latency::Pending));
    let (log, lines) = log_sink();
    let task = tokio::spawn(run(port, TARGET, Duration::from_millis(50), Duration::from_secs(5), latency.clone(), log));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(task.is_finished(), "실패 응답 뒤에는 측정이 끝나야 합니다");
    assert_eq!(accepted.load(Ordering::SeqCst), 1, "실패 뒤에 다시 연결하면 안 됩니다");
    assert_eq!(*latency.lock().unwrap(), Latency::Unavailable);
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0, Level::Info);
    assert!(lines[0].1.contains("channel open failed"));
}

#[tokio::test]
async fn run_records_timeout_and_keeps_probing() {
    let (port, _, accepted) = socks_server(Duration::ZERO, Reply::Never).await;
    let latency = Arc::new(Mutex::new(Latency::Pending));
    let (log, _) = log_sink();
    let task = tokio::spawn(run(port, TARGET, Duration::from_millis(60), Duration::from_millis(100), latency.clone(), log));
    tokio::time::sleep(Duration::from_millis(500)).await;
    task.abort();
    assert_eq!(*latency.lock().unwrap(), Latency::Timeout);
    assert!(accepted.load(Ordering::SeqCst) >= 2, "시간 초과 뒤에도 계속 측정해야 합니다");
}
