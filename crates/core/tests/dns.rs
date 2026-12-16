use ssh_jumper_core::dns::*;
use ssh_jumper_core::i18n::Localize;

#[test]
fn domains_are_normalized_to_lowercase() {
    assert_eq!(validate_domain("Corp.Example.COM").unwrap(), "corp.example.com");
    assert_eq!(validate_domain("internal").unwrap(), "internal");
    assert_eq!(validate_domain("a-b.c1").unwrap(), "a-b.c1");
    assert_eq!(validate_domain(&"a".repeat(63)).unwrap().len(), 63);
}

#[test]
fn bad_domains_are_rejected() {
    let long_label = "a".repeat(64);
    let long_name = vec!["a".repeat(60); 5].join(".");
    for bad in [
        "",
        ".",
        "a.",
        ".a",
        "a..b",
        "a/b",
        "../etc/passwd",
        "..",
        "a b",
        "x\nnameserver 1.1.1.1",
        "a_b",
        "-a",
        "a-",
        "a.-b.c",
        "한글.com",
        "a\0b",
        "local",
        "LOCAL",
        "foo.local",
        "foo.Local",
        long_label.as_str(),
        long_name.as_str(),
    ] {
        assert!(validate_domain(bad).is_err(), "거부되어야 함: {bad:?}");
    }
    assert!(validate_domain("locale").is_ok());
    assert!(validate_domain("mylocal.com").is_ok());
}

#[test]
fn trailing_dot_is_rejected() {
    assert_eq!(validate_domain("corp.example.com."), Err(DnsError::EmptyLabel("corp.example.com.".into())));
}

#[test]
fn name_length_limit_is_253() {
    let ok = format!("{}.{}.{}.{}", "a".repeat(63), "b".repeat(63), "c".repeat(63), "d".repeat(61));
    assert_eq!(ok.len(), 253);
    assert!(validate_domain(&ok).is_ok());
    assert_eq!(validate_domain(&format!("{ok}x")), Err(DnsError::DomainTooLong(254)));
}

#[test]
fn server_parses_ipv4_with_optional_port() {
    assert_eq!(parse_server("10.0.0.2").unwrap(), "10.0.0.2:53".parse().unwrap());
    assert_eq!(parse_server("10.0.0.2:5353").unwrap(), "10.0.0.2:5353".parse().unwrap());
    assert_eq!(parse_server("10.0.0.2:0"), Err(DnsError::ZeroServerPort));
    for bad in ["", "dns.example.com", "10.0.0.2:", "10.0.0.2:99999", "10.0.0.2:-1", "::1", "[::1]:53", " 10.0.0.2", "10.0.0.2:53:1", "10.0.0.256"] {
        assert!(matches!(parse_server(bad), Err(DnsError::InvalidServer(_))), "거부되어야 함: {bad:?}");
    }
}

#[test]
fn resolver_contents_carry_the_marker() {
    let text = resolver_contents(5300);
    assert_eq!(text, format!("{RESOLVER_MARKER}\nnameserver 127.0.0.1\nport 5300\n"));
    assert!(is_managed(&text));
    assert!(!is_managed("nameserver 10.0.0.1\n"));
    assert!(!is_managed(&format!("nameserver 1.1.1.1\n{RESOLVER_MARKER}\n")));
    assert!(!is_managed(""));
}

#[test]
fn errors_localize_to_english_and_keep_korean_display() {
    let e = validate_domain("a/b").unwrap_err();
    assert_eq!(e.localize().ko, e.to_string());
    assert!(e.localize().en.contains("a/b"));
}

fn name(labels: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for l in labels {
        out.push(l.len() as u8);
        out.extend_from_slice(l.as_bytes());
    }
    out.push(0);
    out
}

fn query(flags: u16, edns: Option<u16>) -> Vec<u8> {
    let mut q = vec![0xAB, 0xCD];
    q.extend_from_slice(&flags.to_be_bytes());
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, if edns.is_some() { 1 } else { 0 }]);
    q.extend(name(&["host", "corp", "example", "com"]));
    q.extend_from_slice(&[0, 1, 0, 1]);
    if let Some(size) = edns {
        q.push(0);
        q.extend_from_slice(&41u16.to_be_bytes());
        q.extend_from_slice(&size.to_be_bytes());
        q.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    }
    q
}

#[test]
fn payload_limit_reads_edns_and_clamps() {
    assert_eq!(udp_payload_limit(&query(0x0100, None)), 512);
    assert_eq!(udp_payload_limit(&query(0x0100, Some(1232))), 1232);
    assert_eq!(udp_payload_limit(&query(0x0100, Some(100))), 512);
    assert_eq!(udp_payload_limit(&query(0x0100, Some(65535))), 4096);
    assert_eq!(udp_payload_limit(&[]), 512);
    assert_eq!(udp_payload_limit(&[0; 12]), 512);
    let mut cut = query(0x0100, Some(4096));
    cut.truncate(cut.len() - 3);
    assert_eq!(udp_payload_limit(&cut), 512);
}

#[test]
fn truncated_reply_copies_id_question_and_flags() {
    let q = query(0x0100 | 0x2800, Some(1232));
    let r = truncated_reply(&q).unwrap();
    assert_eq!(&r[..2], &[0xAB, 0xCD]);
    let flags = u16::from_be_bytes([r[2], r[3]]);
    assert_eq!(flags, 0x8000 | 0x0200 | 0x2800 | 0x0100, "QR, TC, opcode, RD");
    assert_eq!(&r[4..12], &[0, 1, 0, 0, 0, 0, 0, 0], "질문 1개, 나머지 0");
    let question = name(&["host", "corp", "example", "com"]);
    assert_eq!(&r[12..], [question.as_slice(), &[0, 1, 0, 1]].concat());
}

#[test]
fn truncated_reply_clears_rd_when_not_asked_and_rejects_garbage() {
    let r = truncated_reply(&query(0, None)).unwrap();
    assert_eq!(u16::from_be_bytes([r[2], r[3]]), 0x8200);
    assert!(truncated_reply(&[]).is_none());
    assert!(truncated_reply(&[0; 11]).is_none());
    let mut cut = query(0x0100, None);
    cut.truncate(20);
    assert!(truncated_reply(&cut).is_none());
    let no_question = vec![0, 7, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(truncated_reply(&no_question).unwrap().len(), 12);
}

#[test]
fn framing_uses_a_big_endian_length_prefix() {
    assert_eq!(frame(&[1, 2, 3]).unwrap(), vec![0, 3, 1, 2, 3]);
    assert_eq!(frame_len([0x01, 0x02]), 258);
    assert!(frame(&vec![0; 65535]).is_some());
    assert!(frame(&vec![0; 65536]).is_none());
}

mod a_records {
    use std::net::Ipv4Addr;

    use ssh_jumper_core::dns::a_records;
    use ssh_jumper_core::hostnames::HostNames;

    fn name(labels: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for label in labels {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    fn header(flags: u16, qd: u16, an: u16) -> Vec<u8> {
        let mut h = vec![0x12, 0x34];
        h.extend_from_slice(&flags.to_be_bytes());
        h.extend_from_slice(&qd.to_be_bytes());
        h.extend_from_slice(&an.to_be_bytes());
        h.extend_from_slice(&[0; 4]);
        h
    }

    /// 이름 필드 뒤에 type, class, ttl, rdlength, rdata를 붙인 레코드.
    fn record(owner: &[u8], kind: u16, class: u16, rdata: &[u8]) -> Vec<u8> {
        let mut r = owner.to_vec();
        r.extend_from_slice(&kind.to_be_bytes());
        r.extend_from_slice(&class.to_be_bytes());
        r.extend_from_slice(&[0, 0, 0, 60]);
        r.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        r.extend_from_slice(rdata);
        r
    }

    fn question(labels: &[&str]) -> Vec<u8> {
        let mut q = name(labels);
        q.extend_from_slice(&[0, 1, 0, 1]);
        q
    }

    const RESPONSE: u16 = 0x8180;

    #[test]
    fn plain_a_answer_maps_question_name_to_ip() {
        let mut msg = header(RESPONSE, 1, 1);
        msg.extend(question(&["Grafana", "internal"]));
        msg.extend(record(&[0xC0, 0x0C], 1, 1, &[20, 20, 0, 20]));
        assert_eq!(a_records(&msg), vec![("grafana.internal".to_string(), Ipv4Addr::new(20, 20, 0, 20))]);
    }

    #[test]
    fn compressed_cname_chain_ends_in_a_record_under_question_name() {
        let mut msg = header(RESPONSE, 1, 3);
        msg.extend(question(&["grafana", "internal"]));
        // 질문의 "internal"은 오프셋 12 + 1 + 7 = 20에 있다.
        let cname_target = [&[2u8, b'l', b'b'][..], &[0xC0, 20][..]].concat();
        let cname_target_offset = msg.len() + 2 + 10; // 소유자 포인터(2) + 고정 필드(10) 뒤
        msg.extend(record(&[0xC0, 0x0C], 5, 1, &cname_target));
        // A 레코드의 소유자는 CNAME 대상 이름을 가리키는 포인터다.
        let owner = [0xC0 | (cname_target_offset >> 8) as u8, cname_target_offset as u8];
        msg.extend(record(&owner, 1, 1, &[10, 1, 2, 3]));
        msg.extend(record(&owner, 1, 1, &[10, 1, 2, 4]));
        assert_eq!(
            a_records(&msg),
            vec![
                ("grafana.internal".to_string(), Ipv4Addr::new(10, 1, 2, 3)),
                ("grafana.internal".to_string(), Ipv4Addr::new(10, 1, 2, 4)),
            ]
        );
    }

    #[test]
    fn non_a_and_non_in_records_are_ignored() {
        let mut msg = header(RESPONSE, 1, 3);
        msg.extend(question(&["a", "internal"]));
        msg.extend(record(&[0xC0, 0x0C], 28, 1, &[0; 16]));
        msg.extend(record(&[0xC0, 0x0C], 1, 3, &[1, 2, 3, 4]));
        msg.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3, 5]));
        assert_eq!(a_records(&msg), vec![("a.internal".to_string(), Ipv4Addr::new(1, 2, 3, 5))]);
    }

    #[test]
    fn query_or_error_response_has_no_records() {
        let mut query = header(0x0100, 1, 1);
        query.extend(question(&["a", "internal"]));
        query.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3, 4]));
        assert!(a_records(&query).is_empty());
        let mut nx = header(0x8183, 1, 1);
        nx.extend(question(&["a", "internal"]));
        nx.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3, 4]));
        assert!(a_records(&nx).is_empty());
    }

    #[test]
    fn truncated_or_garbage_packets_return_empty_without_panicking() {
        let mut msg = header(RESPONSE, 1, 1);
        msg.extend(question(&["grafana", "internal"]));
        msg.extend(record(&[0xC0, 0x0C], 1, 1, &[20, 20, 0, 20]));
        for len in 0..msg.len() {
            assert!(a_records(&msg[..len]).is_empty(), "{len}바이트에서 잘린 메시지");
        }
        assert!(a_records(&[]).is_empty());
        assert!(a_records(&[0xFF; 64]).is_empty());
        let mut bad_rdlen = header(RESPONSE, 1, 1);
        bad_rdlen.extend(question(&["a"]));
        bad_rdlen.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3]));
        assert!(a_records(&bad_rdlen).is_empty());
        let mut huge_count = header(RESPONSE, 1, 0xFFFF);
        huge_count.extend(question(&["a"]));
        assert!(a_records(&huge_count).is_empty());
    }

    #[test]
    fn pointer_loop_in_question_name_returns_empty() {
        let mut self_loop = header(RESPONSE, 1, 1);
        self_loop.extend([0xC0, 12, 0, 1, 0, 1]);
        self_loop.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3, 4]));
        assert!(a_records(&self_loop).is_empty());

        // 12: 라벨 "a" 뒤에 14의 포인터가 12를 가리키는 두 단계 순환.
        let mut two_step = header(RESPONSE, 1, 1);
        two_step.extend([1, b'a', 0xC0, 12, 0, 1, 0, 1]);
        two_step.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3, 4]));
        assert!(a_records(&two_step).is_empty());
    }

    #[test]
    fn names_with_unexpected_bytes_are_rejected() {
        let mut msg = header(RESPONSE, 1, 1);
        msg.extend(question(&["a b", "internal"]));
        msg.extend(record(&[0xC0, 0x0C], 1, 1, &[1, 2, 3, 4]));
        assert!(a_records(&msg).is_empty());
    }

    #[test]
    fn host_names_evict_the_oldest_entry_and_refresh_on_reinsert() {
        let names = HostNames::with_capacity(2);
        let (a, b, c) = (Ipv4Addr::new(10, 0, 0, 1), Ipv4Addr::new(10, 0, 0, 2), Ipv4Addr::new(10, 0, 0, 3));
        names.insert(a, "a.internal");
        names.insert(b, "b.internal");
        names.insert(a, "a2.internal");
        names.insert(c, "c.internal");
        assert_eq!(names.get(a).as_deref(), Some("a2.internal"));
        assert_eq!(names.get(b), None);
        assert_eq!(names.get(c).as_deref(), Some("c.internal"));
        names.clear();
        assert_eq!(names.get(a), None);
    }

    #[test]
    fn host_names_record_response_stores_a_records() {
        let mut msg = header(RESPONSE, 1, 1);
        msg.extend(question(&["grafana", "internal"]));
        msg.extend(record(&[0xC0, 0x0C], 1, 1, &[20, 20, 0, 20]));
        let names = HostNames::default();
        names.record_response(&msg);
        assert_eq!(names.get(Ipv4Addr::new(20, 20, 0, 20)).as_deref(), Some("grafana.internal"));
    }
}
