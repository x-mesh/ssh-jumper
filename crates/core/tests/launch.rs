use std::process::Command;

use ssh_jumper_core::launch::*;

#[test]
fn socket_path() {
    assert_eq!(helper_socket_path(501), "/var/run/ssh-jumper-501.sock");
}

#[test]
fn plain_path() {
    let args = osascript_args("/Applications/ssh-jumper.app/helper", 501);
    assert_eq!(args[0], "-e");
    assert_eq!(
        args[1],
        "do shell script \"'/Applications/ssh-jumper.app/helper' --uid 501 > /dev/null 2>&1 &\" with administrator privileges"
    );
    assert_eq!(args.len(), 2);
}

/// AppleScript 문자열 리터럴을 풀어 셸에 넘기고 인자가 한 개로 남는지 본다.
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
fn awkward_paths_stay_one_argument() {
    let paths = [
        "/tmp/a b/helper",
        "/tmp/it's/helper",
        "/tmp/say \"hi\"/helper",
        r"/tmp/back\slash/helper",
        r#"/tmp/'"\ mix/helper"#,
        "/tmp/$(touch pwned)/`x`/helper",
    ];
    for path in paths {
        let args = osascript_args(path, 501);
        let shell = script_literal(&args[1]);
        let tail = " --uid 501 > /dev/null 2>&1 &";
        let quoted = shell
            .strip_suffix(tail)
            .unwrap_or_else(|| panic!("꼬리 불일치: {shell}"));
        let out = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("set -- {quoted}; printf '%s\\n%s' \"$#\" \"$1\""))
            .output()
            .unwrap();
        assert!(out.status.success(), "{path}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!("1\n{path}"),
            "{path}"
        );
    }
}
