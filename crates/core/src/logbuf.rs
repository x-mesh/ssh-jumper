use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

pub const CAPACITY: usize = 2000;
pub const MAX_MESSAGE_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogEntry {
    pub seq: u64,
    pub ts_ms: u64,
    pub level: Level,
    pub source: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct LogBuffer {
    entries: VecDeque<LogEntry>,
    next_seq: u64,
}

fn truncate_utf8(message: &str) -> &str {
    if message.len() <= MAX_MESSAGE_BYTES {
        return message;
    }
    let mut end = MAX_MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    &message[..end]
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(CAPACITY),
            next_seq: 1,
        }
    }

    /// 항목을 추가하고 부여한 seq를 돌려준다. seq는 1부터 시작한다.
    pub fn push(&mut self, level: Level, source: &str, message: &str) -> u64 {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.push_at(ts_ms, level, source, message)
    }

    pub fn push_at(&mut self, ts_ms: u64, level: Level, source: &str, message: &str) -> u64 {
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back(LogEntry {
            seq,
            ts_ms,
            level,
            source: source.to_string(),
            message: truncate_utf8(message).to_string(),
        });
        seq
    }

    /// `seq`보다 뒤의 항목. 0이면 보관 중인 전체.
    pub fn since(&self, seq: u64) -> Vec<LogEntry> {
        self.entries
            .iter()
            .filter(|e| e.seq > seq)
            .cloned()
            .collect()
    }
}
