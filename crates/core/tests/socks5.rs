use std::net::Ipv4Addr;

use ssh_jumper_core::socks5::*;

#[test]
fn greeting_and_request_bytes() {
    assert_eq!(GREETING, [5, 1, 0]);
    assert_eq!(
        connect_request(Ipv4Addr::new(10, 1, 2, 3), 0x1F90),
        [5, 1, 0, 1, 10, 1, 2, 3, 0x1F, 0x90]
    );
}

#[test]
fn method_reply() {
    assert_eq!(check_method_reply(&[]), Ok(Parse::Incomplete { needed: 2 }));
    assert_eq!(
        check_method_reply(&[5]),
        Ok(Parse::Incomplete { needed: 2 })
    );
    assert_eq!(check_method_reply(&[5, 0]), Ok(Parse::Complete(())));
    assert_eq!(check_method_reply(&[4, 0]), Err(Socks5Error::BadVersion(4)));
    assert_eq!(
        check_method_reply(&[5, 0xFF]),
        Err(Socks5Error::UnsupportedMethod(0xFF))
    );
    assert_eq!(
        check_method_reply(&[5, 2]),
        Err(Socks5Error::UnsupportedMethod(2))
    );
}

#[test]
fn reply_lengths_by_atyp() {
    let v4 = [5, 0, 0, 1, 1, 2, 3, 4, 0, 80];
    assert_eq!(
        parse_reply(&v4),
        Ok(Parse::Complete(ConnectReply { consumed: 10 }))
    );
    let mut v6 = vec![5, 0, 0, 4];
    v6.extend([0u8; 18]);
    assert_eq!(
        parse_reply(&v6),
        Ok(Parse::Complete(ConnectReply { consumed: 22 }))
    );
    let mut dom = vec![5, 0, 0, 3, 3, b'a', b'b', b'c', 0, 80];
    assert_eq!(
        parse_reply(&dom),
        Ok(Parse::Complete(ConnectReply { consumed: 10 }))
    );
    dom.extend([9, 9]);
    assert_eq!(
        parse_reply(&dom),
        Ok(Parse::Complete(ConnectReply { consumed: 10 }))
    );
}

#[test]
fn truncated_reply_needs_more_and_never_panics() {
    assert_eq!(parse_reply(&[]), Ok(Parse::Incomplete { needed: 2 }));
    assert_eq!(parse_reply(&[5, 0]), Ok(Parse::Incomplete { needed: 4 }));
    assert_eq!(
        parse_reply(&[5, 0, 0, 3]),
        Ok(Parse::Incomplete { needed: 5 })
    );
    assert_eq!(
        parse_reply(&[5, 0, 0, 3, 3, 1]),
        Ok(Parse::Incomplete { needed: 10 })
    );
    assert_eq!(
        parse_reply(&[5, 0, 0, 4, 0]),
        Ok(Parse::Incomplete { needed: 22 })
    );
    let full = [5, 0, 0, 1, 1, 2, 3, 4, 0, 80];
    for n in 0..full.len() {
        assert!(matches!(
            parse_reply(&full[..n]),
            Ok(Parse::Incomplete { .. })
        ));
    }
}

#[test]
fn reply_errors() {
    assert_eq!(parse_reply(&[4, 0, 0, 1]), Err(Socks5Error::BadVersion(4)));
    assert_eq!(parse_reply(&[5, 5]), Err(Socks5Error::ConnectionRefused));
    assert_eq!(parse_reply(&[5, 1]), Err(Socks5Error::GeneralFailure));
    assert_eq!(parse_reply(&[5, 2]), Err(Socks5Error::NotAllowed));
    assert_eq!(parse_reply(&[5, 3]), Err(Socks5Error::NetworkUnreachable));
    assert_eq!(parse_reply(&[5, 4]), Err(Socks5Error::HostUnreachable));
    assert_eq!(parse_reply(&[5, 6]), Err(Socks5Error::TtlExpired));
    assert_eq!(parse_reply(&[5, 7]), Err(Socks5Error::CommandNotSupported));
    assert_eq!(
        parse_reply(&[5, 8]),
        Err(Socks5Error::AddressTypeNotSupported)
    );
    assert_eq!(parse_reply(&[5, 99]), Err(Socks5Error::UnknownReply(99)));
    assert_eq!(
        parse_reply(&[5, 0, 0, 9]),
        Err(Socks5Error::BadAddressType(9))
    );
}
