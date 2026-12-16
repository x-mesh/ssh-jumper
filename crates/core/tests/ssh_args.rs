use ssh_jumper_core::profile::*;
use ssh_jumper_core::ssh_args::*;

fn ssh() -> SshConfig {
    SshConfig {
        host: "bastion".into(),
        user: "me".into(),
        port: 2200,
        identity_file: Some("/keys/id rsa".into()),
        jump: vec!["j1".into(), "u@j2:22".into()],
        config_file: None,
    }
}

fn fwd(kind: ForwardKind, bind: &str, port: u16, dest: Option<(&str, u16)>) -> Forward {
    Forward {
        kind,
        bind_addr: bind.into(),
        listen_port: port,
        dest_host: dest.map(|d| d.0.into()),
        dest_port: dest.map(|d| d.1),
    }
}

const BASE: [&str; 11] = [
    "-N",
    "-S",
    "none",
    "-o",
    "BatchMode=yes",
    "-o",
    "ExitOnForwardFailure=yes",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
];

#[test]
fn full_argv_order() {
    let forwards = [
        fwd(ForwardKind::Local, "127.0.0.1", 8080, Some(("db", 5432))),
        fwd(ForwardKind::Remote, "", 9000, Some(("localhost", 3000))),
        fwd(ForwardKind::Dynamic, "127.0.0.1", 1080, None),
    ];
    let args = build(&ssh(), &forwards, 41000).unwrap();
    let mut expected: Vec<String> = BASE.iter().map(|s| s.to_string()).collect();
    expected.extend(
        [
            "-J",
            "j1,u@j2:22",
            "-p",
            "2200",
            "-l",
            "me",
            "-i",
            "/keys/id rsa",
            "-D",
            "127.0.0.1:41000",
            "-L",
            "127.0.0.1:8080:db:5432",
            "-R",
            "9000:localhost:3000",
            "-D",
            "127.0.0.1:1080",
            "--",
            "bastion",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    assert_eq!(args, expected);
}

#[test]
fn optional_items_are_omitted() {
    let mut s = ssh();
    s.jump.clear();
    s.user.clear();
    s.identity_file = None;
    let args = build(&s, &[], 1).unwrap();
    assert!(!args.iter().any(|a| a == "-J" || a == "-l" || a == "-i"));
    assert_eq!(&args[args.len() - 2..], ["--", "bastion"]);
}

#[test]
fn rejects_bad_host_and_jump() {
    for bad in ["", "-oProxyCommand=x", "a b", "a\tb", "a\nb", "a\u{7}"] {
        let mut s = ssh();
        s.host = bad.into();
        assert!(build(&s, &[], 1).is_err(), "host {bad:?}");
        let mut s = ssh();
        s.jump = vec![bad.into()];
        assert!(build(&s, &[], 1).is_err(), "jump {bad:?}");
    }
    let mut s = ssh();
    s.jump = vec!["a,b".into()];
    assert_eq!(
        build(&s, &[], 1),
        Err(SshArgsError::CommaInJump("a,b".into()))
    );
}

#[test]
fn rejects_whitespace_in_forward_addresses() {
    let bad_bind = fwd(ForwardKind::Dynamic, "127.0.0.1 x", 1080, None);
    assert!(build(&ssh(), &[bad_bind], 1).is_err());
    let bad_dest = fwd(ForwardKind::Local, "", 80, Some(("db\n-oX", 1)));
    assert!(build(&ssh(), &[bad_dest], 1).is_err());
}

#[test]
fn dump_and_first_hop() {
    let dump =
        parse_dump("host bastion\nhostname 10.1.1.1\nport 2200\nuser me\nproxyjump a@h1:22,h2\n");
    assert_eq!(dump.hostname.as_deref(), Some("10.1.1.1"));
    assert_eq!(dump.port, Some(2200));
    assert_eq!(dump.proxycommand, None);
    assert_eq!(first_hop(&[], &dump), FirstHop::Host("a@h1:22".into()));
    assert_eq!(
        first_hop(&["pj".into(), "x".into()], &dump),
        FirstHop::Host("pj".into())
    );

    let plain = parse_dump("hostname 10.1.1.1\nproxyjump none\nproxycommand none\n");
    assert_eq!(first_hop(&[], &plain), FirstHop::Host("10.1.1.1".into()));

    let cmd = parse_dump("hostname 10.1.1.1\nproxycommand nc %h %p\n");
    assert_eq!(first_hop(&[], &cmd), FirstHop::Unknown);
}

const BASELINE_DUMP: &str = "user jinwoo\nhostname ssh-jumper-probe.invalid\nport 22\nidentityfile ~/.ssh/id_rsa\nidentityfile ~/.ssh/id_ed25519\nproxyjump none\n";

#[test]
fn host_defaults_takes_user_port_explicit_key_and_jump_chain() {
    let dump = parse_dump(
        "user deploy\nhostname 10.0.0.5\nport 2222\nidentityfile ~/.ssh/id_rsa\nidentityfile ~/.ssh/work_key\nidentityfile ~/.ssh/id_ed25519\nproxyjump bastion, ops@gw:2200\n",
    );
    let d = host_defaults(&dump, &parse_dump(BASELINE_DUMP), |_| false);
    assert_eq!(d.user, "deploy");
    assert_eq!(d.port, 2222);
    assert_eq!(d.identity_file.as_deref(), Some("~/.ssh/work_key"));
    assert_eq!(d.jump, vec!["bastion".to_string(), "ops@gw:2200".to_string()]);
}

#[test]
fn host_defaults_uses_first_existing_default_key_when_config_sets_none() {
    let dump = parse_dump(BASELINE_DUMP);
    let d = host_defaults(&dump, &dump, |f| f == "~/.ssh/id_ed25519");
    assert_eq!(d.user, "jinwoo");
    assert_eq!(d.port, 22);
    assert_eq!(d.identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
    assert!(d.jump.is_empty());
}

#[test]
fn host_defaults_leaves_key_empty_when_no_default_key_exists() {
    let dump = parse_dump(BASELINE_DUMP);
    assert_eq!(host_defaults(&dump, &dump, |_| false).identity_file, None);
}

#[test]
fn query_args_rejects_option_like_or_spaced_alias() {
    assert_eq!(query_args(None, "web-1").unwrap(), vec!["--".to_string(), "web-1".to_string()]);
    assert_eq!(
        query_args(Some("/cfg/work config"), "web-1").unwrap(),
        ["-F", "/cfg/work config", "--", "web-1"]
    );
    assert!(query_args(None, "-oProxyCommand=x").is_err());
    assert!(query_args(None, "a b").is_err());
    assert!(query_args(None, "").is_err());
    assert!(query_args(Some("-oProxyCommand=x"), "web-1").is_err());
    assert!(query_args(Some(""), "web-1").is_err());
}

#[test]
fn build_passes_config_file_before_jump_and_host() {
    let mut s = ssh();
    s.config_file = Some("/cfg/ssh_config".into());
    let args = build(&s, &[], 1080).unwrap();
    let f = args.iter().position(|a| a == "-F").expect("-F가 있어야 한다");
    assert_eq!(args[f + 1], "/cfg/ssh_config");
    assert!(f < args.iter().position(|a| a == "-J").unwrap());
    assert!(!build(&ssh(), &[], 1080).unwrap().contains(&"-F".to_string()));
}
