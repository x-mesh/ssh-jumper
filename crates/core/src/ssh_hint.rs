use crate::i18n::L10n;

/// ssh 오류 줄에 맞는 해결 안내. 앱은 BatchMode로 ssh를 띄워 암호·호스트 키 질문에 답할 수 없어서,
/// 터미널에서는 되던 접속이 여기서만 실패하는 경우를 사용자가 스스로 고칠 수 있게 알려준다.
pub fn failure_hint(detail: &str) -> Option<L10n> {
    let text = detail.to_ascii_lowercase();
    let hint = if text.contains("host key verification failed") {
        L10n::new(
            "호스트 키가 아직 등록되지 않았거나 바뀌었습니다. 터미널에서 같은 호스트로 한 번 ssh 접속해 키를 확인하세요.",
            "The host key is not known yet or has changed. Connect to the same host once with ssh in a terminal and check the key.",
        )
    } else if text.contains("permission denied") {
        L10n::new(
            "키 인증에 실패했습니다. 서버에 공개 키가 등록돼 있는지, 키가 ssh-agent에 올라가 있는지 확인하세요. 이 앱은 암호를 입력할 수 없습니다.",
            "Key authentication failed. Check that the public key is on the server and the key is loaded in ssh-agent. This app cannot type a password.",
        )
    } else if text.contains("could not resolve hostname") {
        L10n::new(
            "호스트 이름을 찾을 수 없습니다. 이름이나 ~/.ssh/config 별칭을 확인하세요.",
            "The host name could not be resolved. Check the name or the ~/.ssh/config alias.",
        )
    } else if text.contains("connection refused") {
        L10n::new(
            "서버가 접속을 거부했습니다. 포트 번호와 서버의 sshd 실행 여부를 확인하세요.",
            "The server refused the connection. Check the port and that sshd is running.",
        )
    } else if text.contains("timed out") {
        L10n::new(
            "서버가 응답하지 않습니다. 주소, 방화벽, VPN 연결을 확인하세요.",
            "The server did not answer. Check the address, firewall and VPN.",
        )
    } else {
        return None;
    };
    Some(hint)
}
