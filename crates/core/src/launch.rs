use crate::i18n::L10n;

pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn applescript_escape(s: &str) -> String {
    s.replace('\\', r"\\").replace('"', r#"\""#)
}

/// 설치·제거 스크립트를 관리자 권한으로 실행하는 `osascript` 인자.
pub fn admin_shell_args(script: &str, prompt: &str) -> Result<Vec<String>, L10n> {
    if script
        .chars()
        .chain(prompt.chars())
        .any(|c| c.is_ascii_control())
    {
        return Err(L10n::new(
            "관리자 실행 스크립트와 문구에는 제어 문자를 쓸 수 없습니다",
            "The administrator script and prompt cannot contain control characters",
        ));
    }
    Ok(vec![
        "-e".into(),
        format!(
            "do shell script \"{}\" with prompt \"{}\" with administrator privileges",
            applescript_escape(script),
            applescript_escape(prompt)
        ),
    ])
}
