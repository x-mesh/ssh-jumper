//! 도메인별 DNS 릴레이. macOS가 `/etc/resolver` 파일에 따라 127.0.0.1로 보낸 질의를
//! SSH SOCKS 터널 너머의 DNS 서버에 DNS-over-TCP로 전달한다.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh_jumper_core::dns::{self, MAX_UDP_PAYLOAD};
use ssh_jumper_core::hostnames::HostNames;
use ssh_jumper_core::logbuf::Level;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use crate::LogFn;
use crate::proxy::socks_connect;

pub const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_CONCURRENT: usize = 64;
const BIND_ATTEMPTS: usize = 5;
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const WARN_INTERVAL: Duration = Duration::from_secs(10);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(100);
const SOURCE: &str = "dns";

pub struct DnsRelay {
    port: u16,
    tasks: [JoinHandle<()>; 2],
}

impl DnsRelay {
    /// 127.0.0.1의 같은 포트에 UDP와 TCP를 연다. TCP 바인드가 실패하면 새 UDP 포트로 몇 번 다시 시도한다.
    pub async fn start(
        socks_port: u16,
        server: SocketAddrV4,
        names: Arc<HostNames>,
        log: LogFn,
    ) -> std::io::Result<Self> {
        let mut last = None;
        for _ in 0..BIND_ATTEMPTS {
            let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let port = udp.local_addr()?.port();
            match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                Ok(tcp) => {
                    let shared = Arc::new(Shared {
                        socks_port,
                        server,
                        names,
                        log,
                        permits: Arc::new(Semaphore::new(MAX_CONCURRENT)),
                        last_warn: Mutex::new(None),
                    });
                    let tasks = [
                        tokio::spawn(udp_loop(udp, shared.clone())),
                        tokio::spawn(tcp_loop(tcp, shared)),
                    ];
                    return Ok(Self { port, tasks });
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("바인드를 한 번 이상 시도했다"))
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for DnsRelay {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct Shared {
    socks_port: u16,
    server: SocketAddrV4,
    /// 응답에서 읽은 A 레코드를 쌓는 표. 트래픽 화면이 IP 옆에 이름을 보여 준다.
    names: Arc<HostNames>,
    log: LogFn,
    /// UDP 질의와 TCP 연결이 함께 쓰는 동시 처리 한도.
    permits: Arc<Semaphore>,
    last_warn: Mutex<Option<Instant>>,
}

impl Shared {
    /// 터널이 끊기면 질의마다 실패하므로 경고는 일정 간격으로만 남기고 나머지는 debug로 낮춘다.
    fn failed(&self, message: &str) {
        let mut last = self.last_warn.lock().expect("경고 시각 잠금이 오염되었습니다");
        let warn = last.is_none_or(|at| at.elapsed() >= WARN_INTERVAL);
        if warn {
            *last = Some(Instant::now());
        }
        let level = if warn { Level::Warn } else { Level::Debug };
        (self.log)(level, SOURCE, message);
    }

    fn debug(&self, message: &str) {
        (self.log)(Level::Debug, SOURCE, message);
    }

    /// 질의 하나를 터널 너머의 서버에 묻고 응답 본문을 돌려준다.
    async fn resolve(&self, query: &[u8]) -> Result<Vec<u8>, String> {
        let framed = dns::frame(query).ok_or("질의가 너무 깁니다")?;
        let exchange = async {
            let mut stream = socks_connect(self.socks_port, self.server)
                .await
                .map_err(|e| format!("SOCKS 연결 실패: {e}"))?;
            let io = |e: std::io::Error| e.to_string();
            stream.write_all(&framed).await.map_err(io)?;
            let mut prefix = [0u8; 2];
            stream.read_exact(&mut prefix).await.map_err(io)?;
            let len = dns::frame_len(prefix);
            if len == 0 {
                return Err("서버가 빈 응답을 보냈습니다".to_string());
            }
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body).await.map_err(io)?;
            Ok(body)
        };
        let body = tokio::time::timeout(QUERY_TIMEOUT, exchange)
            .await
            .map_err(|_| format!("응답이 {}초 안에 오지 않았습니다", QUERY_TIMEOUT.as_secs()))?
            .map_err(|e| format!("{}에 묻지 못했습니다: {e}", self.server))?;
        self.names.record_response(&body);
        Ok(body)
    }
}

async fn udp_loop(socket: UdpSocket, shared: Arc<Shared>) {
    let socket = Arc::new(socket);
    let mut queries = JoinSet::new();
    let mut buf = vec![0u8; MAX_UDP_PAYLOAD];
    loop {
        tokio::select! {
            received = socket.recv_from(&mut buf) => match received {
                Ok((n, peer)) => {
                    let Ok(permit) = shared.permits.clone().try_acquire_owned() else {
                        shared.debug("동시 질의 한도를 넘어 UDP 질의를 버렸습니다");
                        continue;
                    };
                    let query = buf[..n].to_vec();
                    let (socket, shared) = (socket.clone(), shared.clone());
                    queries.spawn(async move {
                        let _permit = permit;
                        match shared.resolve(&query).await {
                            Ok(answer) => {
                                let reply = if answer.len() > dns::udp_payload_limit(&query) {
                                    dns::truncated_reply(&query)
                                } else {
                                    Some(answer)
                                };
                                match reply {
                                    Some(reply) => {
                                        if let Err(e) = socket.send_to(&reply, peer).await {
                                            shared.failed(&format!("UDP 응답을 보내지 못했습니다: {e}"));
                                        }
                                    }
                                    None => shared.failed("질의를 해석하지 못해 잘린 응답을 만들지 못했습니다"),
                                }
                            }
                            Err(e) => shared.failed(&format!("DNS 질의 실패: {e}")),
                        }
                    });
                }
                // 이전 응답이 도달하지 못한 포트의 ICMP 오류가 올 수 있어 계속 받는다.
                Err(e) => {
                    shared.debug(&format!("UDP 수신 오류: {e}"));
                    tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                }
            },
            Some(_) = queries.join_next(), if !queries.is_empty() => {}
        }
    }
}

async fn tcp_loop(listener: TcpListener, shared: Arc<Shared>) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let Ok(permit) = shared.permits.clone().try_acquire_owned() else {
                        shared.debug("동시 질의 한도를 넘어 TCP 연결을 닫았습니다");
                        continue;
                    };
                    let shared = shared.clone();
                    conns.spawn(async move {
                        let _permit = permit;
                        serve_tcp(stream, &shared).await;
                    });
                }
                Err(e) => {
                    shared.failed(&format!("TCP accept 실패: {e}"));
                    tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                }
            },
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
}

/// 연결 하나에서 길이 접두사가 붙은 질의를 차례로 처리한다. 실패하면 응답 없이 연결을 닫는다.
async fn serve_tcp(mut stream: tokio::net::TcpStream, shared: &Shared) {
    loop {
        let mut prefix = [0u8; 2];
        match tokio::time::timeout(TCP_IDLE_TIMEOUT, stream.read_exact(&mut prefix)).await {
            Ok(Ok(_)) => {}
            // 클라이언트가 닫았거나 한동안 질의가 없다.
            Ok(Err(_)) | Err(_) => return,
        }
        let mut query = vec![0u8; dns::frame_len(prefix)];
        if tokio::time::timeout(QUERY_TIMEOUT, stream.read_exact(&mut query)).await.is_err() {
            return;
        }
        let answer = match shared.resolve(&query).await {
            Ok(answer) => answer,
            Err(e) => {
                shared.failed(&format!("DNS 질의 실패: {e}"));
                return;
            }
        };
        let Some(framed) = dns::frame(&answer) else {
            return;
        };
        if stream.write_all(&framed).await.is_err() {
            return;
        }
    }
}
