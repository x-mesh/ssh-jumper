use ssh_jumper_core::logbuf::{CAPACITY, Level, LogBuffer, MAX_MESSAGE_BYTES};

#[test]
fn seq_is_monotonic_and_since_filters() {
    let mut b = LogBuffer::new();
    let a = b.push(Level::Info, "app", "one");
    let c = b.push(Level::Warn, "ssh", "two");
    assert!(c > a);
    assert_eq!(b.since(0).len(), 2);
    let rest = b.since(a);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].message, "two");
    assert_eq!(rest[0].source, "ssh");
    assert!(b.since(c).is_empty());
}

#[test]
fn overflow_drops_oldest() {
    let mut b = LogBuffer::new();
    for i in 0..CAPACITY + 5 {
        b.push(Level::Debug, "t", &i.to_string());
    }
    let all = b.since(0);
    assert_eq!(all.len(), CAPACITY);
    assert_eq!(all[0].message, "5");
    assert_eq!(all.last().unwrap().seq, (CAPACITY + 5) as u64);
}

#[test]
fn message_truncated_at_char_boundary() {
    let mut b = LogBuffer::new();
    b.push(Level::Info, "t", &"a".repeat(5000));
    // 3바이트 문자가 4096 경계를 걸친다.
    b.push(Level::Info, "t", &"가".repeat(2000));
    let all = b.since(0);
    assert_eq!(all[0].message.len(), MAX_MESSAGE_BYTES);
    assert_eq!(all[1].message.len(), 4095);
    assert!(all[1].message.chars().all(|c| c == '가'));
}
