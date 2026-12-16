use ssh_jumper_core::cidr::{self, CidrError, MAX_CIDRS};

#[test]
fn accepts_and_normalizes() {
    assert_eq!(cidr::parse("10.0.0.0/8").unwrap().to_string(), "10.0.0.0/8");
    assert_eq!(
        cidr::parse("192.168.1.77/24").unwrap().to_string(),
        "192.168.1.0/24"
    );
    assert_eq!(cidr::parse("0.0.0.0/0").unwrap().to_string(), "0.0.0.0/0");
    assert_eq!(cidr::parse("1.2.3.4/32").unwrap().to_string(), "1.2.3.4/32");
    assert_eq!(
        cidr::parse("127.0.0.0/7").unwrap().to_string(),
        "126.0.0.0/7"
    );
}

#[test]
fn rejects_with_distinct_errors() {
    assert!(matches!(cidr::parse(""), Err(CidrError::Empty)));
    assert!(matches!(
        cidr::parse("10.0.0.1"),
        Err(CidrError::MissingPrefix(_))
    ));
    assert!(matches!(cidr::parse("fe80::/10"), Err(CidrError::Ipv6(_))));
    assert!(matches!(cidr::parse("::1"), Err(CidrError::Ipv6(_))));
    assert!(matches!(
        cidr::parse("10.0.0.0/33"),
        Err(CidrError::InvalidPrefix(_))
    ));
    assert!(matches!(
        cidr::parse("10.0.0.0/"),
        Err(CidrError::InvalidPrefix(_))
    ));
    assert!(matches!(
        cidr::parse("10.0.0.0/-1"),
        Err(CidrError::InvalidPrefix(_))
    ));
    assert!(matches!(
        cidr::parse("10.0.0/8"),
        Err(CidrError::InvalidAddress(_))
    ));
    assert!(matches!(
        cidr::parse(" 10.0.0.0/8"),
        Err(CidrError::Whitespace(_))
    ));
    assert!(matches!(
        cidr::parse("10.0.0.0/8\n"),
        Err(CidrError::Whitespace(_))
    ));
    assert!(matches!(
        cidr::parse("10.0.0.0/8\0"),
        Err(CidrError::Whitespace(_))
    ));
    assert!(matches!(
        cidr::parse("127.0.0.0/8"),
        Err(CidrError::Loopback(_))
    ));
    assert!(matches!(
        cidr::parse("127.0.0.1/32"),
        Err(CidrError::Loopback(_))
    ));
    assert!(matches!(
        cidr::parse("127.5.0.0/16"),
        Err(CidrError::Loopback(_))
    ));
}

#[test]
fn set_rejects_duplicates_after_normalizing() {
    let err = cidr::validate_set(&["10.0.0.0/24", "10.0.0.9/24"]).unwrap_err();
    assert!(matches!(err, CidrError::Duplicate(_)));
}

#[test]
fn set_warns_on_containment() {
    let set = cidr::validate_set(&["10.1.0.0/16", "10.0.0.0/8", "192.168.0.0/24"]).unwrap();
    assert_eq!(set.nets.len(), 3);
    assert_eq!(set.warnings.len(), 1);
    assert_eq!(set.warnings[0].outer.to_string(), "10.0.0.0/8");
    assert_eq!(set.warnings[0].inner.to_string(), "10.1.0.0/16");
    assert!(
        cidr::validate_set(&["10.0.0.0/8", "172.16.0.0/12"])
            .unwrap()
            .warnings
            .is_empty()
    );
}

#[test]
fn set_limit_is_256() {
    let at_limit: Vec<String> = (0..MAX_CIDRS)
        .map(|i| format!("10.{}.{}.0/24", i / 256, i % 256))
        .collect();
    assert_eq!(cidr::validate_set(&at_limit).unwrap().nets.len(), MAX_CIDRS);
    let mut over = at_limit;
    over.push("11.0.0.0/24".into());
    assert!(matches!(
        cidr::validate_set(&over),
        Err(CidrError::TooMany(257))
    ));
}

#[test]
fn set_propagates_parse_errors() {
    assert!(matches!(
        cidr::validate_set(&["10.0.0.0/8", "bad"]),
        Err(CidrError::MissingPrefix(_))
    ));
}
