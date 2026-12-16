pub fn helper_socket_path(uid: u32) -> String {
    format!("/var/run/ssh-jumper-{uid}.sock")
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', r"\\").replace('"', r#"\""#)
}

/// `osascript`에 넘길 인자. 경로는 셸 인용 뒤 AppleScript 문자열로 한 번 더 이스케이프한다.
pub fn osascript_args(helper_path: &str, uid: u32) -> Vec<String> {
    let shell = format!(
        "{} --uid {uid} > /dev/null 2>&1 &",
        shell_quote(helper_path)
    );
    vec![
        "-e".into(),
        format!(
            "do shell script \"{}\" with administrator privileges",
            applescript_escape(&shell)
        ),
    ]
}
