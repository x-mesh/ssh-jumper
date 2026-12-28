use std::process::{Command, Output};

use ssh_jumper_helper::launchd::activate_listener;
use ssh_jumper_helper::parse_args;

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn helper(values: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ssh-jumper-helper"))
        .args(values)
        .output()
        .unwrap()
}

#[test]
fn parse_args_accepts_only_uid_flag_with_u32() {
    assert_eq!(parse_args(&args(&["--uid", "501"])), Ok(501));
    let rejected: [&[&str]; 8] = [
        &[],
        &["--uid"],
        &["--uid", "abc"],
        &["--uid", "-1"],
        &["--uid", "4294967296"],
        &["--uid", "501", "x"],
        &["--user", "501"],
        &["--uid=501"],
    ];
    for values in rejected {
        assert!(parse_args(&args(values)).is_err(), "{values:?}");
    }
}

#[test]
fn bad_arguments_exit_with_usage() {
    let output = helper(&["--user", "501"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--uid"));
}

#[test]
fn running_outside_launchd_fails() {
    let output = helper(&["--uid", "501"]);
    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
}

#[test]
fn activate_listener_fails_outside_launchd() {
    assert!(activate_listener("Listeners").is_err());
}
