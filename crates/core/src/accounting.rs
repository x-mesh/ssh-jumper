use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ipnet::Ipv4Net;

pub const OTHER_LABEL: &str = "기타";

/// 대역 하나가 따로 세는 목적지 IP 수의 상한. 넘으면 그 연결은 대역 합계에만 들어가고
/// `untracked`로 센다. 대역 0.0.0.0/0처럼 IP가 끝없이 늘어날 때 메모리를 묶어 둔다.
pub const MAX_HOSTS_PER_BUCKET: usize = 256;

#[derive(Debug, Default)]
struct Counters {
    bytes_out: AtomicU64,
    bytes_in: AtomicU64,
    active: AtomicU64,
    total: AtomicU64,
}

impl Counters {
    fn begin(&self) {
        self.active.fetch_add(1, Ordering::Relaxed);
        self.total.fetch_add(1, Ordering::Relaxed);
    }

    fn end(&self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }

    /// 바이트를 0으로, 누적 연결 수를 지금 열린 연결 수로 되돌린다. 열린 연결은 끝날 때
    /// active를 줄이므로 active는 그대로 둔다.
    fn reset(&self) {
        self.bytes_out.store(0, Ordering::Relaxed);
        self.bytes_in.store(0, Ordering::Relaxed);
        self.total
            .store(self.active.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    fn load(&self) -> (u64, u64, u64, u64) {
        (
            self.bytes_out.load(Ordering::Relaxed),
            self.bytes_in.load(Ordering::Relaxed),
            self.active.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}

#[derive(Debug)]
pub struct Bucket {
    label: String,
    counters: Counters,
    hosts: Mutex<HashMap<Ipv4Addr, Arc<Counters>>>,
    untracked: AtomicU64,
}

impl Bucket {
    fn new(label: String) -> Self {
        Self {
            label,
            counters: Counters::default(),
            hosts: Mutex::new(HashMap::new()),
            untracked: AtomicU64::new(0),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn add_out(&self, n: u64) {
        self.counters.bytes_out.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_in(&self, n: u64) {
        self.counters.bytes_in.fetch_add(n, Ordering::Relaxed);
    }

    /// `addr`로 가는 연결을 시작으로 센다. 바이트는 반환된 가드로 더하고,
    /// 가드가 드롭되면 active가 줄어든다.
    pub fn begin(self: &Arc<Self>, addr: Ipv4Addr) -> ConnGuard {
        self.counters.begin();
        let host = {
            let mut hosts = self.hosts.lock().expect("IP 집계 잠금이 오염되었습니다");
            let host = match hosts.get(&addr) {
                Some(c) => Some(Arc::clone(c)),
                None if hosts.len() < MAX_HOSTS_PER_BUCKET => {
                    Some(Arc::clone(hosts.entry(addr).or_default()))
                }
                None => None,
            };
            // reset이 active 0인 IP를 지우므로, 잠금을 놓기 전에 active를 올린다.
            if let Some(c) = &host {
                c.begin();
            }
            host
        };
        if host.is_none() {
            self.untracked.fetch_add(1, Ordering::Relaxed);
        }
        ConnGuard {
            bucket: Arc::clone(self),
            host,
        }
    }

    fn reset(&self) {
        let mut hosts = self.hosts.lock().expect("IP 집계 잠금이 오염되었습니다");
        hosts.retain(|_, c| c.active.load(Ordering::Relaxed) > 0);
        hosts.values().for_each(|c| c.reset());
        self.counters.reset();
        self.untracked.store(0, Ordering::Relaxed);
    }

    fn snapshot(&self) -> BucketSnapshot {
        let (bytes_out, bytes_in, active, total) = self.counters.load();
        let mut hosts: Vec<HostSnapshot> = self
            .hosts
            .lock()
            .expect("IP 집계 잠금이 오염되었습니다")
            .iter()
            .map(|(ip, c)| {
                let (bytes_out, bytes_in, active, total) = c.load();
                HostSnapshot {
                    ip: ip.to_string(),
                    name: None,
                    bytes_out,
                    bytes_in,
                    active,
                    total,
                }
            })
            .collect();
        hosts.sort_by(|a, b| {
            (b.bytes_out + b.bytes_in)
                .cmp(&(a.bytes_out + a.bytes_in))
                .then_with(|| a.ip.cmp(&b.ip))
        });
        BucketSnapshot {
            cidr: self.label.clone(),
            bytes_out,
            bytes_in,
            active,
            total,
            hosts,
            untracked: self.untracked.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug)]
pub struct ConnGuard {
    bucket: Arc<Bucket>,
    host: Option<Arc<Counters>>,
}

impl ConnGuard {
    pub fn add_out(&self, n: u64) {
        self.bucket.add_out(n);
        if let Some(c) = &self.host {
            c.bytes_out.fetch_add(n, Ordering::Relaxed);
        }
    }

    pub fn add_in(&self, n: u64) {
        self.bucket.add_in(n);
        if let Some(c) = &self.host {
            c.bytes_in.fetch_add(n, Ordering::Relaxed);
        }
    }
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.bucket.counters.end();
        if let Some(c) = &self.host {
            c.end();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSnapshot {
    pub ip: String,
    /// DNS 릴레이가 본 이름. 집계표는 모르므로 세션이 채운다.
    pub name: Option<String>,
    pub bytes_out: u64,
    pub bytes_in: u64,
    pub active: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BucketSnapshot {
    pub cidr: String,
    pub bytes_out: u64,
    pub bytes_in: u64,
    pub active: u64,
    pub total: u64,
    /// 송수신 바이트 합의 내림차순.
    pub hosts: Vec<HostSnapshot>,
    /// IP 상한을 넘어 IP별로 세지 못한 연결 수.
    pub untracked: u64,
}

#[derive(Debug)]
pub struct Table {
    nets: Vec<(Ipv4Net, Arc<Bucket>)>,
    other: Arc<Bucket>,
}

impl Table {
    pub fn new(nets: &[Ipv4Net]) -> Self {
        let mut nets: Vec<(Ipv4Net, Arc<Bucket>)> = nets
            .iter()
            .map(|net| (*net, Arc::new(Bucket::new(net.to_string()))))
            .collect();
        nets.sort_by_key(|(net, _)| std::cmp::Reverse(net.prefix_len()));
        Self {
            nets,
            other: Arc::new(Bucket::new(OTHER_LABEL.to_string())),
        }
    }

    /// 가장 긴 접두사의 대역 칸. 어느 대역에도 들지 않으면 '기타' 칸.
    pub fn match_cidr(&self, addr: Ipv4Addr) -> Arc<Bucket> {
        self.nets
            .iter()
            .find(|(net, _)| net.contains(&addr))
            .map(|(_, bucket)| Arc::clone(bucket))
            .unwrap_or_else(|| Arc::clone(&self.other))
    }

    /// 모든 칸의 바이트와 누적 연결 수를 지운다. 열린 연결은 그대로 세어진다.
    pub fn reset(&self) {
        self.nets
            .iter()
            .map(|(_, bucket)| bucket)
            .chain(std::iter::once(&self.other))
            .for_each(|bucket| bucket.reset());
    }

    /// 대역 칸을 접두사 길이 내림차순으로, 마지막에 '기타' 칸을 돌려준다.
    pub fn snapshot(&self) -> Vec<BucketSnapshot> {
        self.nets
            .iter()
            .map(|(_, bucket)| bucket)
            .chain(std::iter::once(&self.other))
            .map(|bucket| bucket.snapshot())
            .collect()
    }
}
