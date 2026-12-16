use std::net::{Ipv4Addr, SocketAddrV4};

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::*;

fn bad(line: &str) {
    assert!(decode_request(line).is_err(), "거부되어야 함: {line}");
}

#[test]
fn decodes_requests() {
    let r = decode_request(
        r#"{"op":"set_rules","cidrs":["10.0.0.5/8","172.16.0.0/12"],"listen_port":12300,"exclude":["203.0.113.5"]}"#,
    )
    .unwrap();
    let Request::SetRules {
        cidrs,
        listen_port,
        exclude,
    } = r
    else {
        panic!()
    };
    assert_eq!(cidrs[0].to_string(), "10.0.0.0/8");
    assert_eq!(cidrs.len(), 2);
    assert_eq!(listen_port, 12300);
    assert_eq!(exclude, [Ipv4Addr::new(203, 0, 113, 5)]);

    assert_eq!(
        decode_request("{\"op\":\"flush\"}\n").unwrap(),
        Request::Flush
    );
    let r = decode_request(r#"{"op":"natlook","peer":"10.1.2.3:5000","local":"127.0.0.1:12300"}"#)
        .unwrap();
    assert_eq!(
        r,
        Request::Natlook {
            peer: "10.1.2.3:5000".parse().unwrap(),
            local: "127.0.0.1:12300".parse().unwrap()
        }
    );
}

#[test]
fn rejects_bad_requests() {
    bad("");
    bad("not json");
    bad(r#"{"op":"reboot"}"#);
    bad(r#"{"op":"flush","extra":1}"#);
    bad(r#"{"cidrs":[]}"#);
    bad(r#"{"op":"set_rules","cidrs":[],"listen_port":1023,"exclude":[]}"#);
    bad(r#"{"op":"set_rules","cidrs":[],"listen_port":70000,"exclude":[]}"#);
    bad(r#"{"op":"set_rules","cidrs":["127.0.0.0/8"],"listen_port":2000,"exclude":[]}"#);
    bad(r#"{"op":"set_rules","cidrs":["10.0.0.0/8\npass all"],"listen_port":2000,"exclude":[]}"#);
    bad(r#"{"op":"set_rules","cidrs":["::/0"],"listen_port":2000,"exclude":[]}"#);
    bad(r#"{"op":"set_rules","cidrs":[],"listen_port":2000,"exclude":["x"]}"#);
    bad(r#"{"op":"set_rules","cidrs":[],"listen_port":2000}"#);
    bad(r#"{"op":"natlook","peer":"nope","local":"127.0.0.1:1"}"#);
}

#[test]
fn enforces_limits() {
    let cidrs = |n: usize| -> String {
        (0..n)
            .map(|i| format!("\"10.{}.{}.0/24\"", i / 256, i % 256))
            .collect::<Vec<_>>()
            .join(",")
    };
    let ex = |n: usize| -> String {
        (0..n)
            .map(|i| format!("\"192.0.2.{i}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let line = |c: usize, e: usize| {
        format!(
            r#"{{"op":"set_rules","cidrs":[{}],"listen_port":2000,"exclude":[{}]}}"#,
            cidrs(c),
            ex(e)
        )
    };
    assert!(decode_request(&line(256, 64)).is_ok());
    bad(&line(257, 0));
    bad(&line(0, 65));
    let long = format!(r#"{{"op":"flush"{}}}"#, " ".repeat(MAX_LINE_BYTES));
    bad(&long);
}

#[test]
fn request_round_trip() {
    let req = Request::SetRules {
        cidrs: vec!["10.0.0.0/8".parse().unwrap()],
        listen_port: 12300,
        exclude: vec![Ipv4Addr::new(1, 2, 3, 4)],
    };
    let line = encode_request(&req);
    assert!(line.ends_with('\n'));
    assert_eq!(decode_request(&line).unwrap(), req);
    assert_eq!(encode_request(&Request::Flush), "{\"op\":\"flush\"}\n");
    let nl = Request::Natlook {
        peer: "10.1.2.3:5000".parse().unwrap(),
        local: "127.0.0.1:12300".parse().unwrap(),
    };
    assert_eq!(decode_request(&encode_request(&nl)).unwrap(), nl);
}

#[test]
fn response_wire_format() {
    assert_eq!(encode_response(&Response::ok()), "{\"ok\":true}\n");
    let dst = SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 9), 22);
    assert_eq!(
        encode_response(&Response::dst(dst)),
        "{\"ok\":true,\"dst\":\"10.0.0.9:22\"}\n"
    );
    assert_eq!(
        encode_response(&Response::error(ErrorCode::LoSkip, L10n::raw("m"))),
        "{\"ok\":false,\"code\":\"lo_skip\",\"message\":{\"ko\":\"m\",\"en\":\"m\"}}\n"
    );
    for (code, name) in [
        (ErrorCode::BadRequest, "bad_request"),
        (ErrorCode::LoSkip, "lo_skip"),
        (ErrorCode::PfctlFailed, "pfctl_failed"),
        (ErrorCode::NatlookFailed, "natlook_failed"),
    ] {
        let line = encode_response(&Response::error(code, L10n::raw("x")));
        assert!(line.contains(&format!("\"code\":\"{name}\"")));
        assert_eq!(decode_response(&line).unwrap(), Response::error(code, L10n::raw("x")));
    }
    assert_eq!(
        decode_response("{\"ok\":true,\"dst\":\"10.0.0.9:22\"}").unwrap(),
        Response::dst(dst)
    );
    assert!(decode_response("{\"ok\":true,\"zzz\":1}").is_err());
    let resp: Response = decode_request("{}").unwrap_err().into();
    assert_eq!(resp.code, Some(ErrorCode::BadRequest));
    assert!(!resp.ok);
}
