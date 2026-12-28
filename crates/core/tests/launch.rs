use std::path::Path;
use std::process::Command;

use ssh_jumper_core::daemon::{DaemonPaths, install_script};
use ssh_jumper_core::launch::*;

/// AppleScript 문자열 리터럴을 푼다.
fn script_literal(arg: &str) -> String {
    let body = arg
        .strip_prefix("do shell script \"")
        .and_then(|s| s.strip_suffix("\" with administrator privileges"))
        .expect("AppleScript 형태");
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(chars.next().expect("이스케이프 뒤 문자"));
        } else {
            assert_ne!(c, '"', "이스케이프되지 않은 큰따옴표");
            out.push(c);
        }
    }
    out
}

#[test]
fn admin_args_exact() {
    assert_eq!(
        admin_shell_args("echo hi", "p").unwrap(),
        [
            "-e",
            "do shell script \"echo hi\" with prompt \"p\" with administrator privileges"
        ]
    );
}

#[test]
fn admin_args_reject_control_characters() {
    for bad in ["a\nb", "a\rb", "a\tb", "a\0b", "a\u{7f}b"] {
        assert!(admin_shell_args(bad, "p").is_err(), "{bad:?}");
        assert!(admin_shell_args("echo hi", bad).is_err(), "{bad:?}");
    }
}

#[test]
fn admin_args_keep_quotes_and_backslashes() {
    let script = r#"printf '%s' "a\b" 'c"d' '\"' \\"#;
    let prompt = r#"따옴표 " 와 역슬래시 \"#;
    let args = admin_shell_args(script, prompt).unwrap();
    let joined = args[1].replacen(
        "\" with prompt \"",
        "\" with administrator privileges\u{0}\"",
        1,
    );
    let (head, tail) = joined.split_once('\u{0}').unwrap();
    assert_eq!(script_literal(head), script);
    assert_eq!(script_literal(&format!("do shell script {tail}")), prompt);
}

#[test]
fn install_script_compiles_as_applescript() {
    let script = install_script(
        &DaemonPaths::system(),
        Path::new("/Applications/ssh-jumper.app/Contents/MacOS/ssh-jumper-helper"),
        501,
    )
    .unwrap();
    let args = admin_shell_args(&script, r#"헬퍼를 "설치"합니다 \ 'x'"#).unwrap();
    let dir = std::env::temp_dir().join(format!("ssh-jumper-osacompile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 컴파일만 한다. 이 스크립트는 실제 시스템 경로를 가리키므로 실행하지 않는다.
    let out = Command::new("/usr/bin/osacompile")
        .arg("-o")
        .arg(dir.join("x.scpt"))
        .args(&args)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
