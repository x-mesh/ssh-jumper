use std::path::Path;
use std::time::Duration;

use ssh_jumper_engine::ssh::run_remote;

fn sh(script: &str) -> Vec<String> {
    vec!["-c".into(), script.into()]
}

const SH: &str = "/bin/sh";

#[tokio::test]
async fn returns_stdout() {
    let out = run_remote(Path::new(SH), &sh("printf '10.0.0.0/24 dev eth0\\n'"), Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(out, "10.0.0.0/24 dev eth0\n");
}

#[tokio::test]
async fn failure_carries_last_stderr_line() {
    let err = run_remote(
        Path::new(SH),
        &sh("echo 'debug1: x' >&2; echo 'Permission denied (publickey).' >&2; exit 255"),
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();
    assert!(err.ko.contains("(ssh: Permission denied (publickey).)"), "{}", err.ko);
    assert!(err.en.starts_with("Key authentication failed"), "{}", err.en);
}

#[tokio::test]
async fn unknown_failure_keeps_the_exit_status() {
    let err = run_remote(
        Path::new(SH),
        &sh("echo 'kex_exchange_identification: Connection closed by remote host' >&2; exit 255"),
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();
    assert!(err.en.starts_with("ssh failed"), "{}", err.en);
    assert!(err.en.contains("Connection closed by remote host"), "{}", err.en);
}

#[tokio::test]
async fn failure_adds_a_fix_hint_for_known_errors() {
    let err = run_remote(
        Path::new(SH),
        &sh("echo 'Host key verification failed.' >&2; exit 255"),
        Duration::from_secs(5),
    )
    .await
    .unwrap_err();
    assert!(err.ko.contains("Host key verification failed.") && err.ko.contains("터미널에서"), "{}", err.ko);
    assert!(err.en.contains("in a terminal"), "{}", err.en);
}

#[tokio::test]
async fn output_wins_over_nonzero_exit() {
    // `ip`이 없어 첫 명령이 실패해도 netstat 출력이 있으면 그 출력을 쓴다.
    let out = run_remote(Path::new(SH), &sh("echo 10.8/16 gw UGS en0; exit 1"), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(out.starts_with("10.8/16"));
}

#[tokio::test]
async fn times_out() {
    let err = run_remote(Path::new(SH), &sh("sleep 5"), Duration::from_millis(200))
        .await
        .unwrap_err();
    assert!(err.en.contains("No response"), "{}", err.en);
}
