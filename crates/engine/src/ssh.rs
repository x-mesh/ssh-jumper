use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::logbuf::Level;
use ssh_jumper_core::ssh_args::{self, SshDump};
use ssh_jumper_core::ssh_hint::failure_hint;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStderr, Command};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::LogFn;

pub const DEFAULT_SSH_PATH: &str = "/usr/bin/ssh";
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);
pub const TERM_GRACE: Duration = Duration::from_secs(3);
const READY_POLL: Duration = Duration::from_millis(100);
const STDERR_DRAIN: Duration = Duration::from_millis(500);
const SOURCE: &str = "ssh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshEvent {
    Ready,
    /// 신호로 끝났으면 `code`는 None이다.
    Exited { code: Option<i32> },
}

pub type EventFn = Arc<dyn Fn(SshEvent) + Send + Sync>;

pub struct Supervisor {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Supervisor {
    pub fn spawn(
        ssh_path: &Path,
        args: &[String],
        socks_port: u16,
        log: LogFn,
        on_event: EventFn,
    ) -> std::io::Result<Self> {
        let mut child = Command::new(ssh_path)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stderr = child.stderr.take().expect("stderr를 piped로 지정했다");
        let (stop, stop_rx) = oneshot::channel();
        let task = tokio::spawn(supervise(child, stderr, socks_port, log, on_event, stop_rx));
        Ok(Self {
            stop: Some(stop),
            task,
        })
    }

    /// SIGTERM을 보내고 `TERM_GRACE` 뒤에도 살아 있으면 SIGKILL을 보낸 다음, 프로세스가 끝날 때까지 기다린다.
    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = (&mut self.task).await;
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn supervise(
    mut child: Child,
    stderr: ChildStderr,
    socks_port: u16,
    log: LogFn,
    on_event: EventFn,
    mut stop_rx: oneshot::Receiver<()>,
) {
    let mut stderr_task = tokio::spawn(forward_stderr(stderr, log.clone()));
    let mut ready = false;
    let mut poll = tokio::time::interval(READY_POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let deadline = tokio::time::sleep(READY_TIMEOUT);
    tokio::pin!(deadline);

    let status = loop {
        tokio::select! {
            status = child.wait() => break status,
            _ = &mut stop_rx => break terminate(&mut child, &log).await,
            _ = poll.tick(), if !ready => {
                if TcpStream::connect((Ipv4Addr::LOCALHOST, socks_port)).await.is_ok() {
                    ready = true;
                    on_event(SshEvent::Ready);
                }
            }
            _ = &mut deadline, if !ready => {
                log(
                    Level::Error,
                    SOURCE,
                    &format!("ssh가 {}초 안에 준비되지 않아 종료합니다", READY_TIMEOUT.as_secs()),
                );
                break terminate(&mut child, &log).await;
            }
        }
    };

    let code = match status {
        Ok(status) => status.code(),
        Err(e) => {
            log(Level::Error, SOURCE, &format!("ssh 종료 상태를 얻지 못했습니다: {e}"));
            None
        }
    };
    if tokio::time::timeout(STDERR_DRAIN, &mut stderr_task).await.is_err() {
        stderr_task.abort();
    }
    on_event(SshEvent::Exited { code });
}

async fn forward_stderr(stderr: ChildStderr, log: LogFn) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) => return,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line);
                log(Level::Info, SOURCE, text.trim_end_matches(['\n', '\r']));
            }
            Err(e) => {
                log(Level::Error, SOURCE, &format!("ssh 표준 오류를 읽지 못했습니다: {e}"));
                return;
            }
        }
    }
}

async fn terminate(child: &mut Child, log: &LogFn) -> std::io::Result<ExitStatus> {
    if let Some(pid) = child.id() {
        match Command::new("/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .status()
            .await
        {
            Ok(status) if status.success() => {}
            Ok(status) => log(Level::Warn, SOURCE, &format!("SIGTERM 전송이 실패했습니다: {status}")),
            Err(e) => log(Level::Warn, SOURCE, &format!("SIGTERM 전송이 실패했습니다: {e}")),
        }
    }
    match tokio::time::timeout(TERM_GRACE, child.wait()).await {
        Ok(status) => status,
        Err(_) => {
            log(
                Level::Warn,
                SOURCE,
                &format!("ssh가 {}초 안에 끝나지 않아 SIGKILL을 보냅니다", TERM_GRACE.as_secs()),
            );
            child.kill().await?;
            child.wait().await
        }
    }
}

/// `<ssh_path> -G <args>`의 출력을 해석한다. 사용자의 ssh 설정은 ssh가 읽는다.
pub async fn query_config(ssh_path: &Path, args: &[String]) -> Result<SshDump, L10n> {
    let output = Command::new(ssh_path)
        .arg("-G")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| {
            L10n::new(
                format!("{} 실행 실패: {e}", ssh_path.display()),
                format!("Could not run {}: {e}", ssh_path.display()),
            )
        })?;
    if !output.status.success() {
        return Err(L10n::new(
            format!("ssh -G가 실패했습니다: {}", output.status),
            format!("ssh -G failed: {}", output.status),
        ));
    }
    Ok(ssh_args::parse_dump(&String::from_utf8_lossy(&output.stdout)))
}

/// 원격 명령 하나를 실행하고 표준 출력을 돌려준다. 실패하면 ssh가 남긴 마지막 오류 줄을 붙인다.
pub async fn run_remote(ssh_path: &Path, args: &[String], timeout: Duration) -> Result<String, L10n> {
    let child = Command::new(ssh_path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let output = match tokio::time::timeout(timeout, child).await {
        Ok(result) => result.map_err(|e| {
            L10n::new(
                format!("{} 실행 실패: {e}", ssh_path.display()),
                format!("Could not run {}: {e}", ssh_path.display()),
            )
        })?,
        Err(_) => {
            return Err(L10n::new(
                format!("{}초 안에 응답이 없습니다", timeout.as_secs()),
                format!("No response within {} seconds", timeout.as_secs()),
            ));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() || !stdout.trim().is_empty() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    Err(match failure_hint(detail) {
        Some(hint) => L10n::new(format!("{} (ssh: {detail})", hint.ko), format!("{} (ssh: {detail})", hint.en)),
        None => L10n::new(
            format!("ssh가 실패했습니다({}): {detail}", output.status),
            format!("ssh failed ({}): {detail}", output.status),
        ),
    })
}
