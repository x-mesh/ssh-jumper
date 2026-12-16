use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use ssh_jumper_core::accounting::Table;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::socks5::{self, Parse};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

use crate::LogFn;

pub const MAX_CONNECTIONS: usize = 1024;
pub const SOCKS_TIMEOUT: Duration = Duration::from_secs(10);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(100);
const RELAY_BUFFER_BYTES: usize = 16 * 1024;
const SOURCE: &str = "proxy";

/// 리다이렉트된 연결의 원래 목적지를 구한다.
pub trait OrigDst: Send + Sync + 'static {
    fn lookup(
        &self,
        peer: SocketAddrV4,
        local: SocketAddrV4,
    ) -> impl Future<Output = Result<SocketAddrV4, String>> + Send;
}

/// 대역 목록이 바뀌면 통째로 교체하는 집계표.
pub type SharedTable = Arc<RwLock<Arc<Table>>>;

pub struct Proxy {
    addr: SocketAddrV4,
    task: tokio::task::JoinHandle<()>,
}

impl Proxy {
    pub async fn start<O: OrigDst>(
        orig: Arc<O>,
        table: SharedTable,
        socks_port: u16,
        log: LogFn,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let SocketAddr::V4(addr) = listener.local_addr()? else {
            unreachable!("IPv4 주소에 바인드했다");
        };
        let task = tokio::spawn(accept_loop(listener, addr, orig, table, socks_port, log));
        Ok(Self { addr, task })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept_loop<O: OrigDst>(
    listener: TcpListener,
    addr: SocketAddrV4,
    orig: Arc<O>,
    table: SharedTable,
    socks_port: u16,
    log: LogFn,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    // 연결 작업은 JoinSet이 소유하므로 프록시를 드롭하면 함께 중단된다.
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => match permits.clone().try_acquire_owned() {
                    Ok(permit) => {
                        let (orig, table, log) = (orig.clone(), table.clone(), log.clone());
                        conns.spawn(async move {
                            if let Err(e) = serve(stream, addr, &*orig, &table, socks_port, &log, permit).await {
                                log(Level::Warn, SOURCE, &e);
                            }
                        });
                    }
                    Err(_) => log(
                        Level::Warn,
                        SOURCE,
                        &format!("동시 연결이 {MAX_CONNECTIONS}개를 넘어 새 연결을 닫았습니다"),
                    ),
                },
                Err(e) => {
                    log(Level::Error, SOURCE, &format!("accept 실패: {e}"));
                    tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                }
            },
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
}

fn v4(addr: SocketAddr) -> Result<SocketAddrV4, String> {
    match addr {
        SocketAddr::V4(a) => Ok(a),
        SocketAddr::V6(a) => Err(format!("IPv4가 아닌 주소입니다: {a}")),
    }
}

async fn serve<O: OrigDst>(
    client: TcpStream,
    listener_addr: SocketAddrV4,
    orig: &O,
    table: &SharedTable,
    socks_port: u16,
    log: &LogFn,
    _permit: OwnedSemaphorePermit,
) -> Result<(), String> {
    let peer = v4(client.peer_addr().map_err(|e| e.to_string())?)?;
    let local = v4(client.local_addr().map_err(|e| e.to_string())?)?;
    let dst = orig
        .lookup(peer, local)
        .await
        .map_err(|e| format!("{peer}의 원래 목적지를 구하지 못했습니다: {e}"))?;
    if dst == listener_addr {
        return Err(format!("{peer}의 목적지가 프록시 자신({dst})이라 연결을 닫았습니다"));
    }
    let upstream = tokio::time::timeout(SOCKS_TIMEOUT, socks_connect(socks_port, dst))
        .await
        .map_err(|_| format!("{dst}: SOCKS 협상이 {}초 안에 끝나지 않았습니다", SOCKS_TIMEOUT.as_secs()))?
        .map_err(|e| format!("{dst}: SOCKS 연결 실패: {e}"))?;

    let bucket = table.read().expect("집계표 잠금이 오염되었습니다").match_cidr(*dst.ip());
    let conn = bucket.begin(*dst.ip());
    log(Level::Debug, SOURCE, &format!("{peer} -> {dst} 중계 시작"));
    let (client_r, client_w) = client.into_split();
    let (up_r, up_w) = upstream.into_split();
    let relayed = tokio::try_join!(
        pump(client_r, up_w, |n| conn.add_out(n)),
        pump(up_r, client_w, |n| conn.add_in(n)),
    );
    if let Err(e) = relayed {
        log(Level::Debug, SOURCE, &format!("{dst} 중계 종료: {e}"));
    }
    Ok(())
}

pub(crate) async fn socks_connect(socks_port: u16, dst: SocketAddrV4) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, socks_port))
        .await
        .map_err(|e| e.to_string())?;
    let io = |e: std::io::Error| e.to_string();
    stream.write_all(&socks5::GREETING).await.map_err(io)?;
    let mut method = [0u8; 2];
    stream.read_exact(&mut method).await.map_err(io)?;
    match socks5::check_method_reply(&method).map_err(|e| e.to_string())? {
        Parse::Complete(()) => {}
        Parse::Incomplete { .. } => unreachable!("두 바이트를 모두 읽었다"),
    }
    stream
        .write_all(&socks5::connect_request(*dst.ip(), dst.port()))
        .await
        .map_err(io)?;
    // 필요한 길이만큼만 읽어서 응답 뒤의 터널 데이터를 소비하지 않는다.
    let mut reply = Vec::new();
    loop {
        match socks5::parse_reply(&reply).map_err(|e| e.to_string())? {
            Parse::Complete(_) => return Ok(stream),
            Parse::Incomplete { needed } => {
                let start = reply.len();
                reply.resize(needed, 0);
                stream.read_exact(&mut reply[start..]).await.map_err(io)?;
            }
        }
    }
}

async fn pump<R, W>(mut reader: R, mut writer: W, count: impl Fn(u64)) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; RELAY_BUFFER_BYTES];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            // 상대가 이미 닫았을 수 있어 반쪽 닫기 실패는 오류로 보지 않는다.
            let _ = writer.shutdown().await;
            return Ok(());
        }
        writer.write_all(&buf[..n]).await?;
        count(n as u64);
    }
}
