use ssh_jumper_core::cidr::CidrError;
use ssh_jumper_core::profile::*;

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: "dev".into(),
        ssh: SshConfig {
            host: "bastion.example.com".into(),
            user: "me".into(),
            port: 22,
            identity_file: Some("/keys/id".into()),
            jump: vec!["jump1".into(), "me@jump2:2222".into()],
            config_file: None,
        },
        cidrs: vec![
            CidrEntry {
                cidr: "10.0.0.0/8".into(),
                enabled: true,
            },
            CidrEntry {
                cidr: "172.16.0.0/12".into(),
                enabled: false,
            },
        ],
        forwards: vec![
            Forward {
                kind: ForwardKind::Local,
                bind_addr: "127.0.0.1".into(),
                listen_port: 8080,
                dest_host: Some("db".into()),
                dest_port: Some(5432),
            },
            Forward {
                kind: ForwardKind::Dynamic,
                bind_addr: "127.0.0.1".into(),
                listen_port: 1080,
                dest_host: None,
                dest_port: None,
            },
        ],
    }
}

fn store(profiles: Vec<Profile>) -> ProfileStore {
    ProfileStore {
        version: 1,
        profiles,
    }
}

#[test]
fn json_round_trip_preserves_values() {
    let original = store(vec![profile("a"), profile("b")]);
    original.validate().unwrap();
    let json = serde_json::to_string(&original).unwrap();
    assert!(json.contains("\"kind\":\"local\""));
    assert_eq!(ProfileStore::from_json(&json).unwrap(), original);
}

#[test]
fn empty_store_is_valid() {
    ProfileStore::new().validate().unwrap();
}

#[test]
fn rejects_unknown_version() {
    let mut s = store(vec![]);
    s.version = 2;
    assert_eq!(s.validate(), Err(ProfileError::UnknownVersion(2)));
    assert!(matches!(
        ProfileStore::from_json(r#"{"version":0,"profiles":[]}"#),
        Err(ProfileError::UnknownVersion(0))
    ));
}

#[test]
fn rejects_duplicate_ids() {
    let s = store(vec![profile("a"), profile("a")]);
    assert_eq!(s.validate(), Err(ProfileError::DuplicateId("a".into())));
}

#[test]
fn rejects_forward_without_destination() {
    for kind in [ForwardKind::Local, ForwardKind::Remote] {
        let mut p = profile("a");
        p.forwards = vec![Forward {
            kind,
            bind_addr: "127.0.0.1".into(),
            listen_port: 9000,
            dest_host: None,
            dest_port: None,
        }];
        assert_eq!(p.validate(), Err(ProfileError::MissingDestination { kind }));

        p.forwards[0].dest_host = Some("db".into());
        assert_eq!(p.validate(), Err(ProfileError::MissingDestination { kind }));
    }
}

#[test]
fn rejects_zero_ports() {
    let mut p = profile("a");
    p.ssh.port = 0;
    assert_eq!(
        p.validate(),
        Err(ProfileError::ZeroPort { field: "ssh.port" })
    );

    let mut p = profile("a");
    p.forwards[0].listen_port = 0;
    assert_eq!(
        p.validate(),
        Err(ProfileError::ZeroPort {
            field: "listen_port"
        })
    );

    let mut p = profile("a");
    p.forwards[0].dest_port = Some(0);
    assert_eq!(
        p.validate(),
        Err(ProfileError::ZeroPort { field: "dest_port" })
    );
}

#[test]
fn rejects_invalid_cidr_in_profile() {
    let mut p = profile("a");
    p.cidrs.push(CidrEntry {
        cidr: "127.0.0.0/8".into(),
        enabled: true,
    });
    assert!(matches!(
        p.validate(),
        Err(ProfileError::Cidr(CidrError::Loopback(_)))
    ));
}

#[test]
fn from_json_reports_malformed_input() {
    assert!(matches!(
        ProfileStore::from_json("{"),
        Err(ProfileError::Json(_))
    ));
}
