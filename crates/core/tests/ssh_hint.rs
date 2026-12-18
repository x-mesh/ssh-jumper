use ssh_jumper_core::ssh_hint::failure_hint;

#[test]
fn host_key_points_to_a_terminal_login() {
    let hint = failure_hint("Host key verification failed.").unwrap();
    assert!(hint.ko.contains("호스트 키"), "{}", hint.ko);
    assert!(hint.en.contains("host key"), "{}", hint.en);
}

#[test]
fn permission_denied_mentions_keys_and_no_password() {
    let hint = failure_hint("ubuntu@10.0.0.5: Permission denied (publickey).").unwrap();
    assert!(hint.ko.contains("ssh-agent"), "{}", hint.ko);
    assert!(hint.en.contains("cannot type a password"), "{}", hint.en);
}

#[test]
fn network_failures_have_their_own_hints() {
    let dns = failure_hint("ssh: Could not resolve hostname nope: nodename nor servname provided").unwrap();
    let refused = failure_hint("ssh: connect to host 10.0.0.5 port 2222: Connection refused").unwrap();
    let timeout = failure_hint("ssh: connect to host 10.0.0.5 port 22: Operation timed out").unwrap();
    assert!(dns.en.contains("resolved"));
    assert!(refused.en.contains("port"));
    assert!(timeout.en.contains("did not answer"));
}

#[test]
fn unknown_errors_get_no_hint() {
    assert!(failure_hint("kex_exchange_identification: read: Connection reset by peer").is_none());
    assert!(failure_hint("").is_none());
}
