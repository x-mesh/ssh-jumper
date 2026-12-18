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
    assert_eq!(exclude, ["203.0.113.5/32".parse::<ipnet::Ipv4Net>().unwrap()]);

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
        exclude: vec!["1.2.3.4/32".parse().unwrap(), "10.9.0.0/16".parse().unwrap()],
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
        (ErrorCode::PfDisabled, "pf_disabled"),
        (ErrorCode::RulesMissing, "rules_missing"),
        (ErrorCode::AnchorDetached, "anchor_detached"),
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

#[test]
fn exclude_accepts_ranges_and_rejects_injection() {
    let Request::SetRules { exclude, .. } = decode_request(
        r#"{"op":"set_rules","cidrs":["10.0.0.0/8"],"listen_port":2000,"exclude":["10.0.5.9/24","192.0.2.1"]}"#,
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(exclude[0].to_string(), "10.0.5.0/24");
    assert_eq!(exclude[1].to_string(), "192.0.2.1/32");
    assert!(
        decode_request(r#"{"op":"set_rules","cidrs":[],"listen_port":2000,"exclude":["10.0.0.0/8\npass all"]}"#)
            .is_err()
    );
}

#[test]
fn resolver_requests_round_trip_and_normalize() {
    let req = Request::SetResolvers {
        domains: vec!["corp.example.com".into(), "internal".into()],
        port: 5300,
    };
    let line = encode_request(&req);
    assert_eq!(line, "{\"op\":\"set_resolvers\",\"domains\":[\"corp.example.com\",\"internal\"],\"port\":5300}\n");
    assert_eq!(decode_request(&line).unwrap(), req);
    assert_eq!(encode_request(&Request::ClearResolvers), "{\"op\":\"clear_resolvers\"}\n");
    assert_eq!(decode_request("{\"op\":\"clear_resolvers\"}").unwrap(), Request::ClearResolvers);
    assert_eq!(encode_request(&Request::CheckPf), "{\"op\":\"check_pf\"}\n");
    assert_eq!(decode_request("{\"op\":\"check_pf\"}").unwrap(), Request::CheckPf);

    let upper = decode_request(r#"{"op":"set_resolvers","domains":["Corp.Example.COM","corp.example.com"],"port":2000}"#).unwrap();
    assert_eq!(
        upper,
        Request::SetResolvers {
            domains: vec!["corp.example.com".into()],
            port: 2000
        }
    );
    assert!(matches!(
        decode_request(r#"{"op":"set_resolvers","domains":[],"port":2000}"#),
        Ok(Request::SetResolvers { .. })
    ));
}

#[test]
fn resolver_requests_reject_injection_and_bad_values() {
    for domain in ["../etc/passwd", "a/b", "x\\nnameserver 1.1.1.1", "..", "a..b", "foo.local", "", "a b", "-a.com"] {
        bad(&format!(r#"{{"op":"set_resolvers","domains":["ok.com","{domain}"],"port":2000}}"#));
    }
    bad(r#"{"op":"set_resolvers","domains":["a.com"],"port":1023}"#);
    bad(r#"{"op":"set_resolvers","domains":["a.com"],"port":70000}"#);
    bad(r#"{"op":"set_resolvers","domains":["a.com"]}"#);
    bad(r#"{"op":"clear_resolvers","extra":1}"#);
    bad(r#"{"op":"check_pf","cidrs":["10.0.0.0/8"]}"#);
    let many = |n: usize| {
        let names: Vec<String> = (0..n).map(|i| format!("\"d{i}.com\"")).collect();
        format!(r#"{{"op":"set_resolvers","domains":[{}],"port":2000}}"#, names.join(","))
    };
    assert!(decode_request(&many(16)).is_ok());
    bad(&many(17));
}
