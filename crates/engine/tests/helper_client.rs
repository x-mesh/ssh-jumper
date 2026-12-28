use std::net::SocketAddrV4;
use std::sync::{Arc, Mutex};

use ssh_jumper_core::cidr;
use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{self, ErrorCode, Request, Response};
use ssh_jumper_engine::helper_client::{HelperClient, HelperError};
use ssh_jumper_engine::proxy::OrigDst;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

type Seen = Arc<Mutex<Vec<Request>>>;

/// 요청마다 `reply`가 돌려준 응답을 보낸다. None이면 응답하지 않고 연결을 닫는다.
fn fake_helper(
    stream: UnixStream,
    reply: impl Fn(&Request) -> Option<Response> + Send + 'static,
) -> Seen {
    let seen: Seen = Arc::default();
    let log = seen.clone();
    tokio::spawn(async move {
        let (r, mut w) = stream.into_split();
        let mut lines = BufReader::new(r).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            let request = ipc::decode_request(&line).unwrap();
            log.lock().unwrap().push(request.clone());
            match reply(&request) {
                Some(response) => w.write_all(ipc::encode_response(&response).as_bytes()).await.unwrap(),
                None => return,
            }
        }
    });
    seen
}

fn addr(s: &str) -> SocketAddrV4 {
    s.parse().unwrap()
}

#[tokio::test]
async fn sends_requests_and_reads_responses() {
    let (client_end, helper_end) = UnixStream::pair().unwrap();
    let seen = fake_helper(helper_end, |req| {
        Some(match req {
            Request::Natlook { .. } => Response::dst(addr("10.1.2.3:443")),
            _ => Response::ok(),
        })
    });
    let client = HelperClient::new(client_end);

    let set = cidr::validate_set(&["10.0.0.0/8"]).unwrap();
    client.set_rules(&set, 12345, &["192.0.2.7/32".parse().unwrap()]).await.unwrap();
    client.flush().await.unwrap();
    let dst = client.natlook(addr("127.0.0.1:50000"), addr("127.0.0.1:12345")).await.unwrap();
    assert_eq!(dst, addr("10.1.2.3:443"));
    let via_trait = client.lookup(addr("127.0.0.1:50001"), addr("127.0.0.1:12345")).await.unwrap();
    assert_eq!(via_trait, dst);

    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0],
        Request::SetRules {
            cidrs: set.nets.clone(),
            listen_port: 12345,
            exclude: vec!["192.0.2.7/32".parse().unwrap()],
        }
    );
    assert_eq!(seen[1], Request::Flush);
    assert_eq!(
        seen[2],
        Request::Natlook {
            peer: addr("127.0.0.1:50000"),
            local: addr("127.0.0.1:12345"),
        }
    );
}

#[tokio::test]
async fn reports_rejection_without_losing_the_connection() {
    let (client_end, helper_end) = UnixStream::pair().unwrap();
    fake_helper(helper_end, |req| {
        Some(match req {
            Request::Flush => Response::error(ErrorCode::PfctlFailed, L10n::raw("pfctl 실패")),
            _ => Response::ok(),
        })
    });
    let client = HelperClient::new(client_end);

    let err = client.flush().await.unwrap_err();
    assert_eq!(
        err,
        HelperError::Rejected {
            code: Some(ErrorCode::PfctlFailed),
            message: L10n::raw("pfctl 실패")
        }
    );
    let set = cidr::validate_set(&["10.0.0.0/8"]).unwrap();
    client.set_rules(&set, 2000, &[]).await.unwrap();
}

#[tokio::test]
async fn reports_helper_lost_when_the_socket_closes() {
    let (client_end, helper_end) = UnixStream::pair().unwrap();
    fake_helper(helper_end, |_| None);
    let client = HelperClient::new(client_end);

    assert_eq!(client.flush().await.unwrap_err(), HelperError::HelperLost);
    assert_eq!(client.flush().await.unwrap_err(), HelperError::HelperLost);
}

#[tokio::test(start_paused = true)]
async fn times_out_after_five_seconds_and_stops_using_the_stream() {
    let (client_end, _silent_helper) = UnixStream::pair().unwrap();
    let client = HelperClient::new(client_end);

    let started = tokio::time::Instant::now();
    assert_eq!(client.flush().await.unwrap_err(), HelperError::Timeout);
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert_eq!(client.flush().await.unwrap_err(), HelperError::HelperLost);
}

#[tokio::test(start_paused = true)]
async fn wait_ready_waits_longer_than_a_normal_request() {
    let (client_end, helper_end) = UnixStream::pair().unwrap();
    tokio::spawn(async move {
        let (r, mut w) = helper_end.into_split();
        let mut lines = BufReader::new(r).lines();
        let mut delay = std::time::Duration::from_secs(12);
        while lines.next_line().await.unwrap().is_some() {
            tokio::time::sleep(std::mem::take(&mut delay)).await;
            w.write_all(ipc::encode_response(&Response::ok()).as_bytes()).await.unwrap();
        }
    });
    let client = HelperClient::new(client_end);

    let started = tokio::time::Instant::now();
    client.wait_ready().await.unwrap();
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(12));
    client.flush().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn wait_ready_gives_up_after_fifteen_seconds() {
    let (client_end, _silent_helper) = UnixStream::pair().unwrap();
    let client = HelperClient::new(client_end);

    let started = tokio::time::Instant::now();
    assert_eq!(client.wait_ready().await.unwrap_err(), HelperError::NotReady);
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(15));
    assert_eq!(client.flush().await.unwrap_err(), HelperError::HelperLost);
}

#[tokio::test(start_paused = true)]
async fn wait_ready_accepts_a_rejection_as_an_answer() {
    let (client_end, helper_end) = UnixStream::pair().unwrap();
    let seen = fake_helper(helper_end, |_| {
        Some(Response::error(ErrorCode::PfDisabled, L10n::raw("pf 꺼짐")))
    });
    let client = HelperClient::new(client_end);

    client.wait_ready().await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [Request::CheckPf]);
}
