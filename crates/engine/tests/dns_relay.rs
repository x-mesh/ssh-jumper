use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ssh_jumper_core::dns;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::dns::DnsRelay;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

/// 질의 본문을 받아 응답 본문을 만드는 가짜 DNS 서버(TCP, 길이 접두사).
async fn dns_server(answer: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static) -> (SocketAddrV4, Arc<Mutex<Vec<Vec<u8>>>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = match listener.local_addr().unwrap() {
        std::net::SocketAddr::V4(a) => a,
        _ => unreachable!(),
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, answer) = (seen.clone(), Arc::new(answer));
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let (log, answer) = (log.clone(), answer.clone());
            tokio::spawn(async move {
                let mut prefix = [0u8; 2];
                s.read_exact(&mut prefix).await.unwrap();
                let mut query = vec![0u8; dns::frame_len(prefix)];
                s.read_exact(&mut query).await.unwrap();
                let reply = answer(&query);
                log.lock().unwrap().push(query);
                s.write_all(&dns::frame(&reply).unwrap()).await.unwrap();
            });
        }
    });
    (addr, seen)
}

/// 요청한 목적지는 기록만 하고 항상 `target`에 연결해 중계한다. `refuse`면 연결을 거부한다.
async fn socks_server(target: SocketAddrV4, refuse: bool) -> (u16, Arc<Mutex<Vec<SocketAddrV4>>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requested = Arc::new(Mutex::new(Vec::new()));
    let seen = requested.clone();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let seen = seen.clone();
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
                if refuse {
                    s.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                    return;
                }
                let mut up = TcpStream::connect(target).await.unwrap();
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
            });
        }
    });
    (port, requested)
}

type Lines = Arc<Mutex<Vec<(Level, String)>>>;

fn log_sink() -> (LogFn, Lines) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: LogFn = Arc::new(move |level: Level, _: &str, msg: &str| sink.lock().unwrap().push((level, msg.to_string())));
    (log, lines)
}

fn query(id: u8, edns: Option<u16>) -> Vec<u8> {
    let mut q = vec![0, id, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, edns.is_some() as u8];
    q.extend_from_slice(&[4, b'h', b'o', b's', b't', 0, 0, 1, 0, 1]);
    if let Some(size) = edns {
        q.extend_from_slice(&[0, 0, 41]);
        q.extend_from_slice(&size.to_be_bytes());
        q.extend_from_slice(&[0; 6]);
    }
    q
}

/// 질의를 그대로 되돌리고 QR만 켠 짧은 응답.
fn short_answer(q: &[u8]) -> Vec<u8> {
    let mut a = q.to_vec();
    a[2] |= 0x80;
    a
}

async fn udp_exchange(port: u16, query: &[u8]) -> Option<Vec<u8>> {
    let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    client.send_to(query, (Ipv4Addr::LOCALHOST, port)).await.unwrap();
    let mut buf = vec![0u8; 8192];
    let received = tokio::time::timeout(Duration::from_millis(1500), client.recv_from(&mut buf)).await;
    received.ok().map(|r| buf[..r.unwrap().0].to_vec())
}

#[tokio::test]
async fn udp_query_is_relayed_over_tcp_through_socks() {
    let (server, seen) = dns_server(short_answer).await;
    let (socks, requested) = socks_server(server, false).await;
    let wanted: SocketAddrV4 = "10.0.0.2:53".parse().unwrap();
    let (log, _) = log_sink();
    let relay = DnsRelay::start(socks, wanted, Arc::default(), log).await.unwrap();

    let q = query(1, None);
    let answer = udp_exchange(relay.port(), &q).await.expect("응답이 와야 합니다");
    assert_eq!(answer, short_answer(&q));
    assert_eq!(*seen.lock().unwrap(), vec![q]);
    assert_eq!(*requested.lock().unwrap(), vec![wanted]);
}

#[tokio::test]
async fn oversized_answer_becomes_a_truncated_reply() {
    let big = |q: &[u8]| {
        let mut a = short_answer(q);
        a.resize(1000, 7);
        a
    };
    let (server, _) = dns_server(big).await;
    let (socks, _) = socks_server(server, false).await;
    let (log, _) = log_sink();
    let relay = DnsRelay::start(socks, "10.0.0.2:53".parse().unwrap(), Arc::default(), log).await.unwrap();

    let plain = query(2, None);
    let answer = udp_exchange(relay.port(), &plain).await.unwrap();
    assert_eq!(answer, dns::truncated_reply(&plain).unwrap());
    assert_eq!(answer[2] & 0x02, 0x02, "TC 비트");

    let edns = query(3, Some(1232));
    let answer = udp_exchange(relay.port(), &edns).await.unwrap();
    assert_eq!(answer.len(), 1000, "EDNS0 한도 안이면 그대로 전달합니다");
}

#[tokio::test]
async fn tcp_clients_get_framed_answers_on_one_connection() {
    let big = |q: &[u8]| {
        let mut a = short_answer(q);
        a.resize(3000, 7);
        a
    };
    let (server, seen) = dns_server(big).await;
    let (socks, _) = socks_server(server, false).await;
    let (log, _) = log_sink();
    let relay = DnsRelay::start(socks, "10.0.0.2:53".parse().unwrap(), Arc::default(), log).await.unwrap();

    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, relay.port())).await.unwrap();
    for id in [4u8, 5] {
        let q = query(id, None);
        client.write_all(&dns::frame(&q).unwrap()).await.unwrap();
        let mut prefix = [0u8; 2];
        client.read_exact(&mut prefix).await.unwrap();
        let mut body = vec![0u8; dns::frame_len(prefix)];
        client.read_exact(&mut body).await.unwrap();
        assert_eq!(body.len(), 3000, "TCP에는 한도가 없어 잘리지 않습니다");
        assert_eq!(body[1], id);
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn failed_lookups_get_no_reply_and_are_logged_once_per_interval() {
    let (server, seen) = dns_server(short_answer).await;
    let (socks, requested) = socks_server(server, true).await;
    let (log, lines) = log_sink();
    let relay = DnsRelay::start(socks, "10.0.0.2:53".parse().unwrap(), Arc::default(), log).await.unwrap();

    assert!(udp_exchange(relay.port(), &query(6, None)).await.is_none());
    assert!(udp_exchange(relay.port(), &query(7, None)).await.is_none());

    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(requested.lock().unwrap().len(), 2);
    let lines = lines.lock().unwrap();
    let warns: Vec<_> = lines.iter().filter(|(l, _)| *l == Level::Warn).collect();
    assert_eq!(warns.len(), 1, "{lines:?}");
    assert!(warns[0].1.contains("DNS 질의 실패") && warns[0].1.contains("10.0.0.2:53"));
    assert!(lines.iter().filter(|(l, _)| *l == Level::Debug).count() >= 1);
}

#[tokio::test]
async fn dropping_the_relay_closes_its_ports() {
    let (server, _) = dns_server(short_answer).await;
    let (socks, _) = socks_server(server, false).await;
    let (log, _) = log_sink();
    let relay = DnsRelay::start(socks, "10.0.0.2:53".parse().unwrap(), Arc::default(), log).await.unwrap();
    let port = relay.port();
    drop(relay);
    for _ in 0..100 {
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("릴레이를 드롭해도 포트가 열려 있습니다");
}

#[tokio::test]
async fn a_records_in_relayed_answers_are_recorded_by_name() {
    // 질의의 이름("host")에 A 레코드 하나를 붙인 응답.
    let with_a = |q: &[u8]| {
        let mut a = short_answer(q);
        a[7] = 1;
        a.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 20, 20, 0, 20]);
        a
    };
    let (server, _) = dns_server(with_a).await;
    let (socks, _) = socks_server(server, false).await;
    let (log, _) = log_sink();
    let names: Arc<ssh_jumper_core::hostnames::HostNames> = Arc::default();
    let relay = DnsRelay::start(socks, "10.0.0.2:53".parse().unwrap(), names.clone(), log).await.unwrap();

    udp_exchange(relay.port(), &query(3, None)).await.expect("응답이 와야 합니다");
    assert_eq!(names.get(Ipv4Addr::new(20, 20, 0, 20)).as_deref(), Some("host"));
}
