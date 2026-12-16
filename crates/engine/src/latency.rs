//! 연결된 동안 터널의 왕복 시간을 주기적으로 잰다.
//!
//! 내부 SOCKS 포트로 서버의 `127.0.0.1:<ssh 포트>`에 CONNECT를 보내고 응답이 올 때까지 걸린 시간을 잰다.
//! 응답이 성공이면 연결을 바로 닫는다.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ssh_jumper_core::latency::Latency;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::socks5::{self, Parse, Socks5Error};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::LogFn;

pub const PROBE_INTERVAL: Duration = Duration::from_secs(10);
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const SOURCE: &str = "latency";

/// 측정값을 세션과 나누어 쓰는 칸.
pub type SharedLatency = Arc<Mutex<Latency>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Rtt(Duration),
    /// SOCKS 서버가 실패 응답을 돌려보냈다. 응답은 터널을 거쳐 왔다.
    Rejected(Socks5Error),
    Timeout,
    /// 내부 SOCKS 포트에 닿지 못하는 등 터널 밖의 문제다.
    Failed(String),
}

/// SOCKS5 CONNECT 요청을 보낸 시점부터 응답이 도착할 때까지 잰다. 내부 SOCKS 포트와의
/// 인사(greeting)는 로컬 통신이라 시간에 넣지 않는다.
pub async fn probe(socks_port: u16, target: SocketAddrV4, timeout: Duration) -> Probe {
    match tokio::time::timeout(timeout, probe_inner(socks_port, target)).await {
        Ok(result) => result,
        Err(_) => Probe::Timeout,
    }
}

async fn probe_inner(socks_port: u16, target: SocketAddrV4) -> Probe {
    match exchange(socks_port, target).await {
        Ok(result) => result,
        Err(e) => Probe::Failed(e),
    }
}

async fn exchange(socks_port: u16, target: SocketAddrV4) -> Result<Probe, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, socks_port)).await.map_err(io)?;
    stream.write_all(&socks5::GREETING).await.map_err(io)?;
    let mut method = [0u8; 2];
    stream.read_exact(&mut method).await.map_err(io)?;
    socks5::check_method_reply(&method).map_err(|e| e.to_string())?;

    let started = Instant::now();
    stream
        .write_all(&socks5::connect_request(*target.ip(), target.port()))
        .await
        .map_err(io)?;
    let mut reply = Vec::new();
    loop {
        match socks5::parse_reply(&reply) {
            Ok(Parse::Complete(_)) => return Ok(Probe::Rtt(started.elapsed())),
            Ok(Parse::Incomplete { needed }) => {
                let start = reply.len();
                reply.resize(needed, 0);
                stream.read_exact(&mut reply[start..]).await.map_err(io)?;
            }
            // 버전이나 주소 유형이 틀린 응답은 서버가 답한 것이 아니라 프로토콜 오류다.
            Err(e @ (Socks5Error::BadVersion(_) | Socks5Error::BadAddressType(_) | Socks5Error::UnsupportedMethod(_))) => {
                return Err(e.to_string());
            }
            Err(e) => return Ok(Probe::Rejected(e)),
        }
    }
}

/// 연결 중에 `interval`마다 재서 `latency`에 적는다. 서버가 실패 응답을 보내면 `Unavailable`로 두고 멈춘다.
/// OpenSSH는 거부된 채널마다 `channel N: open failed`를 stderr에 남기므로 반복하지 않는다.
pub async fn run(
    socks_port: u16,
    target: SocketAddrV4,
    interval: Duration,
    timeout: Duration,
    latency: SharedLatency,
    log: LogFn,
) {
    let set = |value: Latency| *latency.lock().expect("지연 잠금이 오염되었습니다") = value;
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_failed = false;
    loop {
        ticker.tick().await;
        let outcome = probe(socks_port, target, timeout).await;
        let failed = matches!(outcome, Probe::Failed(_));
        match outcome {
            Probe::Rtt(rtt) => set(Latency::Ms(u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX))),
            Probe::Timeout => set(Latency::Timeout),
            Probe::Rejected(reason) => {
                log(
                    Level::Info,
                    SOURCE,
                    &format!(
                        "서버가 {target} 연결을 거부해({reason}) 이번 연결에서는 지연을 재지 않습니다. \
                         측정할 때마다 ssh가 'channel open failed'를 남기기 때문입니다"
                    ),
                );
                set(Latency::Unavailable);
                return;
            }
            Probe::Failed(reason) => {
                // 재연결 중에는 연달아 실패하므로 처음 한 번만 남긴다.
                if !last_failed {
                    log(Level::Warn, SOURCE, &format!("지연 측정에 실패했습니다: {reason}"));
                }
                set(Latency::Timeout);
            }
        }
        last_failed = failed;
    }
}
