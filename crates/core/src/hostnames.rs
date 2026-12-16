//! DNS 릴레이가 본 응답에서 얻은 IP → 이름 표. 트래픽 화면에서 IP 옆에 이름을 보여 주는 데 쓴다.
//! 릴레이를 거친 질의의 이름만 알 수 있고, 역방향 조회는 하지 않는다.

use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::sync::Mutex;

use crate::dns;

pub const MAX_NAMES: usize = 4096;

#[derive(Debug, Default)]
struct Inner {
    names: HashMap<Ipv4Addr, String>,
    /// 오래된 순서. 같은 IP를 다시 보면 맨 뒤로 옮긴다.
    order: VecDeque<Ipv4Addr>,
}

#[derive(Debug)]
pub struct HostNames {
    capacity: usize,
    inner: Mutex<Inner>,
}

impl Default for HostNames {
    fn default() -> Self {
        Self::with_capacity(MAX_NAMES)
    }
}

impl HostNames {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Mutex::new(Inner::default()),
        }
    }

    /// 가득 차 있으면 가장 오래 전에 본 IP부터 지운다.
    pub fn insert(&self, ip: Ipv4Addr, name: &str) {
        let mut inner = self.inner.lock().expect("이름 표 잠금이 오염되었습니다");
        if inner.names.insert(ip, name.to_string()).is_some()
            && let Some(pos) = inner.order.iter().position(|seen| *seen == ip)
        {
            inner.order.remove(pos);
        }
        inner.order.push_back(ip);
        while inner.names.len() > self.capacity {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            inner.names.remove(&oldest);
        }
    }

    /// DNS 응답 메시지의 A 레코드를 모두 기록한다.
    pub fn record_response(&self, response: &[u8]) {
        for (name, ip) in dns::a_records(response) {
            self.insert(ip, &name);
        }
    }

    pub fn get(&self, ip: Ipv4Addr) -> Option<String> {
        self.inner.lock().expect("이름 표 잠금이 오염되었습니다").names.get(&ip).cloned()
    }

    pub fn clear(&self) {
        *self.inner.lock().expect("이름 표 잠금이 오염되었습니다") = Inner::default();
    }
}
