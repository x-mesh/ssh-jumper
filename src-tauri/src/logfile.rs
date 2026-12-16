use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use ssh_jumper_core::logbuf::{Level, LogBuffer, LogEntry};

const SOURCE: &str = "logfile";

/// 메모리 로그 버퍼에 들어가는 항목을 로그 파일에도 한 줄씩 덧붙인다.
pub struct AppLog {
    buffer: Mutex<LogBuffer>,
    file: Mutex<Option<File>>,
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Debug => "DEBUG",
        Level::Info => "INFO",
        Level::Warn => "WARN",
        Level::Error => "ERROR",
    }
}

/// 시작할 때마다 새 파일을 쓰되, 이전 실행의 로그는 `.1`~`.{KEEP}`로 밀어 남긴다.
pub const KEEP: usize = 3;

fn rotated(path: &Path, n: usize) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{n}"));
    name.into()
}

fn rotate(path: &Path) -> std::io::Result<()> {
    for n in (1..KEEP).rev() {
        let from = rotated(path, n);
        if from.exists() {
            fs::rename(&from, rotated(path, n + 1))?;
        }
    }
    if path.exists() {
        fs::rename(path, rotated(path, 1))?;
    }
    Ok(())
}

fn open_fresh(path: &Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    rotate(path)?;
    File::create(path)
}

impl AppLog {
    /// 이전 파일을 밀어 두고 새로 만든다. 열 수 없으면 오류 한 줄을
    /// 메모리 로그에만 남기고 파일 기록 없이 계속한다.
    pub fn open(path: &Path) -> Self {
        let mut buffer = LogBuffer::new();
        let file = match open_fresh(path) {
            Ok(file) => Some(file),
            Err(e) => {
                buffer.push(
                    Level::Error,
                    SOURCE,
                    &format!("로그 파일을 열 수 없습니다 ({}): {e}", path.display()),
                );
                None
            }
        };
        Self {
            buffer: Mutex::new(buffer),
            file: Mutex::new(file),
        }
    }

    pub fn push(&self, level: Level, source: &str, message: &str) -> u64 {
        let mut buffer = self.buffer.lock().expect("로그 버퍼 잠금이 오염되었습니다");
        let seq = buffer.push(level, source, message);
        let mut file = self.file.lock().expect("로그 파일 잠금이 오염되었습니다");
        if let Some(handle) = file.as_mut() {
            let entry = buffer.since(seq - 1).pop().expect("방금 추가한 항목");
            if let Err(e) = writeln!(handle, "{}", format_line(&entry)) {
                *file = None;
                buffer.push(
                    Level::Error,
                    SOURCE,
                    &format!("로그 파일 기록에 실패해 파일 기록을 중단합니다: {e}"),
                );
            }
        }
        seq
    }

    pub fn since(&self, seq: u64) -> Vec<LogEntry> {
        self.buffer
            .lock()
            .expect("로그 버퍼 잠금이 오염되었습니다")
            .since(seq)
    }
}

fn format_line(entry: &LogEntry) -> String {
    format!(
        "{} {} [{}] {}",
        entry.ts_ms,
        level_name(entry.level),
        entry.source,
        entry.message.replace('\n', " ")
    )
}
