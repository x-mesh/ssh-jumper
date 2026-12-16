//! `/etc/resolver`의 도메인별 resolver 파일. pf anchor와 달리 파일은 크래시와 재부팅 뒤에도 남으므로
//! 첫 줄 표식이 있는 파일만 만들고 지운다. 내용은 `dns::resolver_contents`가 만든 것뿐이다.

use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use ssh_jumper_core::dns::{self, is_managed, resolver_contents};
use ssh_jumper_core::i18n::{L10n, Localize};
use ssh_jumper_core::ipc::ErrorCode;

pub const SYSTEM_RESOLVER_DIR: &str = "/etc/resolver";
const TMP_SUFFIX: &str = ".sjtmp";
/// 표식을 확인하는 데 필요한 만큼만 읽는다. 남의 큰 파일을 통째로 읽지 않는다.
const PROBE_BYTES: u64 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolverError {
    pub code: ErrorCode,
    pub message: L10n,
}

fn io_error(action: &str, action_en: &str, path: &Path, e: &io::Error) -> ResolverError {
    ResolverError {
        code: ErrorCode::ResolverFailed,
        message: L10n::new(
            format!("{} 실패: {}: {e}", action, path.display()),
            format!("Could not {action_en}: {}: {e}", path.display()),
        ),
    }
}

fn conflict(path: &Path) -> ResolverError {
    ResolverError {
        code: ErrorCode::ResolverConflict,
        message: L10n::new(
            format!("다른 프로그램이 만든 resolver 파일이 있어 건드리지 않습니다: {}", path.display()),
            format!(
                "A resolver file made by another program exists, so it was left alone: {}",
                path.display()
            ),
        ),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Existing {
    Missing,
    Managed,
    Foreign,
}

/// 심볼릭 링크와 일반 파일이 아닌 항목, 표식이 없는 파일은 남의 것으로 본다.
fn inspect(path: &Path) -> Result<Existing, ResolverError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Existing::Missing),
        Err(e) => return Err(io_error("resolver 파일 확인", "inspect the resolver file", path, &e)),
    };
    if !meta.file_type().is_file() {
        return Ok(Existing::Foreign);
    }
    let mut head = Vec::new();
    File::open(path)
        .and_then(|f| f.take(PROBE_BYTES).read_to_end(&mut head))
        .map_err(|e| io_error("resolver 파일 읽기", "read the resolver file", path, &e))?;
    Ok(if is_managed(&String::from_utf8_lossy(&head)) {
        Existing::Managed
    } else {
        Existing::Foreign
    })
}

/// 표식이 있는 파일만 지운다. 없으면 건너뛴다.
fn remove_managed(path: &Path) -> Result<(), ResolverError> {
    match inspect(path)? {
        Existing::Missing => Ok(()),
        Existing::Foreign => Err(conflict(path)),
        Existing::Managed => fs::remove_file(path)
            .or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
            .map_err(|e| io_error("resolver 파일 삭제", "remove the resolver file", path, &e)),
    }
}

pub struct ResolverDir {
    dir: PathBuf,
    /// 이 세션이 쓴 도메인.
    written: BTreeSet<String>,
}

impl ResolverDir {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            written: BTreeSet::new(),
        }
    }

    pub fn system() -> Self {
        Self::new(SYSTEM_RESOLVER_DIR)
    }

    fn path(&self, domain: &str) -> PathBuf {
        self.dir.join(domain)
    }

    fn ensure_dir(&self) -> Result<(), ResolverError> {
        if self.dir.is_dir() {
            return Ok(());
        }
        DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&self.dir)
            .and_then(|()| fs::set_permissions(&self.dir, Permissions::from_mode(0o755)))
            .map_err(|e| io_error("resolver 디렉터리 생성", "create the resolver directory", &self.dir, &e))
    }

    fn write(&self, path: &Path, domain: &str, port: u16) -> Result<(), ResolverError> {
        let tmp = self.dir.join(format!(".{domain}{TMP_SUFFIX}"));
        let written = (|| -> io::Result<()> {
            match fs::remove_file(&tmp) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let mut file = OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
            file.write_all(resolver_contents(port).as_bytes())?;
            file.set_permissions(Permissions::from_mode(0o644))?;
            file.sync_all()?;
            fs::rename(&tmp, path)
        })();
        written.map_err(|e| {
            let _ = fs::remove_file(&tmp);
            io_error("resolver 파일 쓰기", "write the resolver file", path, &e)
        })
    }

    /// 관리하는 파일을 `domains`로 바꾼다. 이름은 다시 검증하고, 남의 파일이 하나라도 있으면 아무것도 바꾸지 않는다.
    pub fn set(&mut self, domains: &[String], port: u16) -> Result<(), ResolverError> {
        let mut names = BTreeSet::new();
        for domain in domains {
            let name = dns::validate_domain(domain).map_err(|e| ResolverError {
                code: ErrorCode::BadRequest,
                message: e.localize(),
            })?;
            names.insert(name);
        }
        for name in &names {
            if inspect(&self.path(name))? == Existing::Foreign {
                return Err(conflict(&self.path(name)));
            }
        }
        if !names.is_empty() {
            self.ensure_dir()?;
        }
        let mut first_error = None;
        for name in &names {
            match self.write(&self.path(name), name, port) {
                Ok(()) => {
                    self.written.insert(name.clone());
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        let stale: Vec<String> = self.written.difference(&names).cloned().collect();
        for name in stale {
            match remove_managed(&self.path(&name)) {
                Ok(()) => {
                    self.written.remove(&name);
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// 이 세션이 쓴 파일을 모두 지운다. 일부가 실패해도 나머지는 시도하고 첫 오류를 돌려준다.
    pub fn clear(&mut self) -> Result<(), ResolverError> {
        let mut first_error = None;
        for name in std::mem::take(&mut self.written) {
            if let Err(e) = remove_managed(&self.path(&name)) {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// 디렉터리에 남은 관리 파일(크래시 흔적)을 모두 지운다. 표식 없는 파일은 건드리지 않는다.
    pub fn remove_stale(&mut self) -> Result<(), ResolverError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(io_error("resolver 디렉터리 읽기", "read the resolver directory", &self.dir, &e));
            }
        };
        let mut first_error = None;
        for entry in entries {
            let result = entry
                .map_err(|e| io_error("resolver 디렉터리 읽기", "read the resolver directory", &self.dir, &e))
                .and_then(|entry| {
                    let path = entry.path();
                    if inspect(&path)? == Existing::Managed {
                        remove_managed(&path)?;
                    }
                    Ok(())
                });
            if let Err(e) = result {
                first_error.get_or_insert(e);
            }
        }
        self.written.clear();
        first_error.map_or(Ok(()), Err)
    }
}
