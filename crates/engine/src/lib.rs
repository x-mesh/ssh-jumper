use std::sync::Arc;

use ssh_jumper_core::logbuf::Level;

pub mod dns;
pub mod helper_client;
pub mod latency;
pub mod proxy;
pub mod session;
pub mod ssh;

/// 인자는 순서대로 수준, 출처, 메시지다.
pub type LogFn = Arc<dyn Fn(Level, &str, &str) + Send + Sync>;
