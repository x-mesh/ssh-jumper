use std::net::Ipv4Addr;
use std::sync::Arc;
use std::thread;

use ipnet::Ipv4Net;
use ssh_jumper_core::accounting::{MAX_HOSTS_PER_BUCKET, OTHER_LABEL, Table};

fn net(s: &str) -> Ipv4Net {
    s.parse().unwrap()
}

#[test]
fn longest_prefix_wins() {
    let t = Table::new(&[net("10.0.0.0/8"), net("10.1.0.0/16")]);
    assert_eq!(
        t.match_cidr(Ipv4Addr::new(10, 1, 2, 3)).label(),
        "10.1.0.0/16"
    );
    assert_eq!(
        t.match_cidr(Ipv4Addr::new(10, 2, 2, 3)).label(),
        "10.0.0.0/8"
    );
}

#[test]
fn unmatched_goes_to_other() {
    let t = Table::new(&[net("10.0.0.0/8")]);
    t.match_cidr(Ipv4Addr::new(8, 8, 8, 8)).add_out(5);
    let snap = t.snapshot();
    let other = snap.last().unwrap();
    assert_eq!(other.cidr, OTHER_LABEL);
    assert_eq!(other.bytes_out, 5);
    assert_eq!(snap[0].bytes_out, 0);
}

#[test]
fn guard_drop_decrements_active() {
    let t = Table::new(&[net("10.0.0.0/8")]);
    let b = t.match_cidr(Ipv4Addr::new(10, 0, 0, 1));
    let g1 = b.begin(Ipv4Addr::new(10, 0, 0, 1));
    let g2 = b.begin(Ipv4Addr::new(10, 0, 0, 1));
    assert_eq!(t.snapshot()[0].active, 2);
    drop(g1);
    assert_eq!(t.snapshot()[0].active, 1);
    drop(g2);
    let s = &t.snapshot()[0];
    assert_eq!((s.active, s.total), (0, 2));
}

#[test]
fn concurrent_sums_are_exact() {
    let t = Arc::new(Table::new(&[net("10.0.0.0/8")]));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let t = Arc::clone(&t);
            thread::spawn(move || {
                for _ in 0..1000 {
                    let b = t.match_cidr(Ipv4Addr::new(10, 0, 0, 1));
                    let g = b.begin(Ipv4Addr::new(10, 0, 0, 1));
                    g.add_out(3);
                    g.add_in(2);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let s = &t.snapshot()[0];
    assert_eq!(s.cidr, "10.0.0.0/8");
    assert_eq!(s.bytes_out, 24_000);
    assert_eq!(s.bytes_in, 16_000);
    assert_eq!(s.total, 8000);
    assert_eq!(s.active, 0);
    assert_eq!(s.hosts.len(), 1);
    assert_eq!((s.hosts[0].bytes_out, s.hosts[0].bytes_in, s.hosts[0].total), (24_000, 16_000, 8000));
}

#[test]
fn per_ip_counters_split_a_cidr_and_sort_by_bytes() {
    let t = Table::new(&[net("20.20.0.0/16")]);
    let b = t.match_cidr(Ipv4Addr::new(20, 20, 0, 10));
    let small = b.begin(Ipv4Addr::new(20, 20, 0, 10));
    small.add_out(10);
    let big = b.begin(Ipv4Addr::new(20, 20, 0, 20));
    big.add_in(500);
    drop(small);

    let s = &t.snapshot()[0];
    assert_eq!((s.bytes_out, s.bytes_in, s.active, s.total), (10, 500, 1, 2));
    let ips: Vec<&str> = s.hosts.iter().map(|h| h.ip.as_str()).collect();
    assert_eq!(ips, ["20.20.0.20", "20.20.0.10"]);
    assert_eq!((s.hosts[0].bytes_in, s.hosts[0].active), (500, 1));
    assert_eq!((s.hosts[1].bytes_out, s.hosts[1].active, s.hosts[1].total), (10, 0, 1));
    assert_eq!(s.untracked, 0);
}

#[test]
fn ips_beyond_the_cap_count_as_untracked_but_stay_in_the_cidr_total() {
    let t = Table::new(&[net("10.0.0.0/8")]);
    let b = t.match_cidr(Ipv4Addr::new(10, 0, 0, 1));
    for i in 0..(MAX_HOSTS_PER_BUCKET as u32 + 3) {
        let g = b.begin(Ipv4Addr::from(0x0A00_0000 + i + 1));
        g.add_out(1);
    }
    let s = &t.snapshot()[0];
    assert_eq!(s.hosts.len(), MAX_HOSTS_PER_BUCKET);
    assert_eq!(s.untracked, 3);
    assert_eq!(s.total, MAX_HOSTS_PER_BUCKET as u64 + 3);
    assert_eq!(s.bytes_out, MAX_HOSTS_PER_BUCKET as u64 + 3);
    assert_eq!(s.active, 0);
}

#[test]
fn reset_clears_counts_but_keeps_live_connections() {
    let t = Table::new(&[net("10.0.0.0/8")]);
    let live = t.match_cidr(Ipv4Addr::new(10, 0, 0, 1)).begin(Ipv4Addr::new(10, 0, 0, 1));
    live.add_out(100);
    {
        let done = t.match_cidr(Ipv4Addr::new(10, 0, 0, 2)).begin(Ipv4Addr::new(10, 0, 0, 2));
        done.add_in(50);
    }
    t.match_cidr(Ipv4Addr::new(8, 8, 8, 8)).add_out(7);

    t.reset();

    let snap = t.snapshot();
    let b = &snap[0];
    assert_eq!((b.bytes_out, b.bytes_in, b.active, b.total, b.untracked), (0, 0, 1, 1, 0));
    // 끝난 연결의 IP는 지우고, 열린 연결의 IP는 값만 되돌린다.
    assert_eq!(b.hosts.len(), 1);
    let h = &b.hosts[0];
    assert_eq!((h.ip.as_str(), h.bytes_out, h.active, h.total), ("10.0.0.1", 0, 1, 1));
    let other = snap.last().unwrap();
    assert_eq!(other.bytes_out, 0);

    // 초기화 뒤에도 열린 연결의 바이트는 대역과 IP에 계속 쌓이고, 끝나면 active가 0이 된다.
    live.add_in(9);
    drop(live);
    let b = &t.snapshot()[0];
    assert_eq!((b.bytes_in, b.active, b.total), (9, 0, 1));
    assert_eq!((b.hosts[0].bytes_in, b.hosts[0].active), (9, 0));
}

#[test]
fn reset_lets_ips_beyond_the_cap_be_tracked_again() {
    let t = Table::new(&[net("10.0.0.0/8")]);
    let bucket = t.match_cidr(Ipv4Addr::new(10, 0, 0, 1));
    for i in 0..=MAX_HOSTS_PER_BUCKET as u32 {
        drop(bucket.begin(Ipv4Addr::from(0x0A00_0000 + i)));
    }
    assert_eq!(t.snapshot()[0].untracked, 1);
    t.reset();
    drop(bucket.begin(Ipv4Addr::new(10, 9, 9, 9)));
    let b = &t.snapshot()[0];
    assert_eq!((b.hosts.len(), b.untracked), (1, 0));
}
