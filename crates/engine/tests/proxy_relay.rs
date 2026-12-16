use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use ssh_jumper_core::accounting::Table;
use ssh_jumper_core::cidr;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_engine::LogFn;
use ssh_jumper_engine::proxy::{OrigDst, Proxy, SharedTable};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Fixed(Result<SocketAddrV4, String>);

struct SocksServer {
    port: u16,
    requested: Arc<std::sync::Mutex<Vec<SocketAddrV4>>>,
}

impl OrigDst for Fixed {
    async fn lookup(&self, _: SocketAddrV4, _: SocketAddrV4) -> Result<SocketAddrV4, String> {
        self.0.clone()
    }
}

fn quiet_log() -> (LogFn, Arc<std::sync::Mutex<Vec<String>>>) {
    let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: LogFn = Arc::new(move |_: Level, _: &str, msg: &str| sink.lock().unwrap().push(msg.to_string()));
    (log, lines)
}

fn table(cidrs: &[&str]) -> SharedTable {
    let set = cidr::validate_set(cidrs).unwrap();
    Arc::new(RwLock::new(Arc::new(Table::new(&set.nets))))
}

async fn echo_server() -> SocketAddrV4 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = match listener.local_addr().unwrap() {
        std::net::SocketAddr::V4(a) => a,
        _ => unreachable!(),
    };
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                loop {
                    match s.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            if s.write_all(&buf[..n]).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });
    addr
}

/// `reply_code`가 0이면 요청한 목적지와 무관하게 `target`(에코 서버)에 연결해 중계한다. 아니면 그 코드로 거부한다.
async fn socks_server(reply_code: u8, target: SocketAddrV4) -> SocksServer {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requested = Arc::new(std::sync::Mutex::new(Vec::new()));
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
                if reply_code != 0 {
                    s.write_all(&[5, reply_code, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                    return;
                }
                let mut up = TcpStream::connect(target).await.unwrap();
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut s, &mut up).await;
            });
        }
    });
    SocksServer { port, requested }
}

async fn eventually<F: Fn() -> bool>(what: &str, check: F) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} 조건이 2초 안에 맞지 않았습니다");
}

async fn expect_closed(client: &mut TcpStream) {
    let mut buf = [0u8; 8];
    let n = tokio::time::timeout(Duration::from_secs(5), client.read(&mut buf))
        .await
        .expect("연결이 닫히지 않았습니다");
    assert!(matches!(n, Ok(0) | Err(_)));
}

fn dst(s: &str) -> SocketAddrV4 {
    s.parse().unwrap()
}

#[tokio::test]
async fn relays_bytes_and_accounts_per_cidr() {
    let echo = echo_server().await;
    let socks = socks_server(0, echo).await;
    let table = table(&["10.0.0.0/8", "10.1.0.0/16"]);
    let (log, _) = quiet_log();

    let to_inner = Proxy::start(Arc::new(Fixed(Ok(dst("10.1.2.3:443")))), table.clone(), socks.port, log.clone())
        .await
        .unwrap();
    let to_other = Proxy::start(Arc::new(Fixed(Ok(dst("192.168.1.1:80")))), table.clone(), socks.port, log)
        .await
        .unwrap();

    let mut a = TcpStream::connect((Ipv4Addr::LOCALHOST, to_inner.port())).await.unwrap();
    a.write_all(b"hello world").await.unwrap();
    let mut back = [0u8; 11];
    a.read_exact(&mut back).await.unwrap();
    assert_eq!(&back, b"hello world");

    let mut b = TcpStream::connect((Ipv4Addr::LOCALHOST, to_other.port())).await.unwrap();
    b.write_all(b"abc").await.unwrap();
    let mut back = [0u8; 3];
    b.read_exact(&mut back).await.unwrap();

    let snap = |label: &str| {
        table
            .read()
            .unwrap()
            .snapshot()
            .into_iter()
            .find(|s| s.cidr == label)
            .unwrap()
    };
    eventually("바이트 집계", || {
        let (inner, other) = (snap("10.1.0.0/16"), snap("기타"));
        (inner.bytes_out, inner.bytes_in, inner.active) == (11, 11, 1)
            && (other.bytes_out, other.bytes_in, other.active) == (3, 3, 1)
    })
    .await;
    assert_eq!(snap("10.0.0.0/8").bytes_out, 0);
    assert_eq!(
        *socks.requested.lock().unwrap(),
        vec![dst("10.1.2.3:443"), dst("192.168.1.1:80")]
    );

    drop(a);
    drop(b);
    eventually("active 0", || snap("10.1.0.0/16").active == 0 && snap("기타").active == 0).await;
    assert_eq!(snap("10.1.0.0/16").total, 1);
}

#[tokio::test]
async fn closes_connection_when_socks_refuses() {
    let echo = echo_server().await;
    let socks = socks_server(5, echo).await;
    let table = table(&["10.0.0.0/8"]);
    let (log, lines) = quiet_log();
    let proxy = Proxy::start(Arc::new(Fixed(Ok(dst("10.1.2.3:443")))), table.clone(), socks.port, log)
        .await
        .unwrap();

    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port())).await.unwrap();
    expect_closed(&mut client).await;
    eventually("거부 로그", || lines.lock().unwrap().iter().any(|l| l.contains("SOCKS 연결 실패"))).await;
    let bucket = table.read().unwrap().snapshot().into_iter().find(|s| s.cidr == "10.0.0.0/8").unwrap();
    assert_eq!((bucket.active, bucket.total, bucket.bytes_out), (0, 0, 0));
}

#[tokio::test]
async fn closes_connection_when_original_destination_lookup_fails() {
    let echo = echo_server().await;
    let socks = socks_server(0, echo).await;
    let (log, lines) = quiet_log();
    let proxy = Proxy::start(Arc::new(Fixed(Err("natlook 실패".into()))), table(&[]), socks.port, log)
        .await
        .unwrap();

    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port())).await.unwrap();
    expect_closed(&mut client).await;
    eventually("조회 실패 로그", || lines.lock().unwrap().iter().any(|l| l.contains("natlook 실패"))).await;
    assert!(socks.requested.lock().unwrap().is_empty());
}

struct OwnAddr(std::sync::Mutex<Option<SocketAddrV4>>);

impl OrigDst for OwnAddr {
    async fn lookup(&self, _: SocketAddrV4, local: SocketAddrV4) -> Result<SocketAddrV4, String> {
        *self.0.lock().unwrap() = Some(local);
        Ok(local)
    }
}

#[tokio::test]
async fn closes_connection_whose_destination_is_the_listener_itself() {
    let echo = echo_server().await;
    let socks = socks_server(0, echo).await;
    let (log, lines) = quiet_log();
    let orig = Arc::new(OwnAddr(std::sync::Mutex::new(None)));
    let proxy = Proxy::start(orig.clone(), table(&[]), socks.port, log).await.unwrap();

    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port())).await.unwrap();
    expect_closed(&mut client).await;
    eventually("자기 자신 로그", || lines.lock().unwrap().iter().any(|l| l.contains("프록시 자신"))).await;
    assert_eq!(orig.0.lock().unwrap().unwrap().port(), proxy.port());
    assert!(socks.requested.lock().unwrap().is_empty());
}
