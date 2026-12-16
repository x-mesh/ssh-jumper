//! 기본 게이트웨이의 IP와 MAC을 `route`와 `arp`로 읽는다. 헬퍼가 아니라 앱이 사용자 권한으로 실행한다.

use std::time::Duration;

use ssh_jumper_core::network::{self, CurrentNetwork, NetworkError};
use tokio::process::Command;

const ROUTE_PATH: &str = "/sbin/route";
const ARP_PATH: &str = "/usr/sbin/arp";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);

/// 표준 출력과 표준 오류를 이어 돌려준다. `route`는 기본 경로가 없을 때 표준 오류에 쓰고 실패 코드로 끝나므로
/// 종료 코드는 보지 않고 출력을 해석한다.
async fn run(command: &'static str, path: &str, args: &[&str]) -> Result<String, NetworkError> {
    let failed = |reason: String| NetworkError::Command { command, reason };
    let output = tokio::time::timeout(
        COMMAND_TIMEOUT,
        Command::new(path).args(args).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| failed(format!("{}초 안에 끝나지 않았습니다", COMMAND_TIMEOUT.as_secs())))?
    .map_err(|e| failed(e.to_string()))?;
    Ok(format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

/// 지금 네트워크의 지문. 쓸 수 있는 네트워크가 없으면(`NetworkError::is_unavailable`) 오류로 돌려준다.
pub async fn current_network() -> Result<CurrentNetwork, NetworkError> {
    let route = network::parse_default_route(&run("route", ROUTE_PATH, &["-n", "get", "default"]).await?)?;
    let gateway = route.gateway.to_string();
    let mac = network::parse_arp(&run("arp", ARP_PATH, &["-n", &gateway]).await?, route.gateway, &route.interface)?;
    Ok(network::fingerprint(&route, mac))
}
