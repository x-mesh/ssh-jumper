//! root 헬퍼의 LaunchDaemon 정의: 설치 경로, plist, 설치·제거 스크립트, 설치본 판정.

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::i18n::L10n;
use crate::launch::shell_quote;

pub const LABEL: &str = "com.sshjumper.helper";
pub const SOCKET_NAME: &str = "Listeners";

const HELPER_MODE: u32 = 0o755;
const PLIST_MODE: u32 = 0o644;
const PLIST_READ_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonPaths {
    pub helper: PathBuf,
    pub plist: PathBuf,
    pub socket: PathBuf,
    pub log: PathBuf,
    pub launchctl: PathBuf,
    pub file_uid: u32,
    pub file_gid: u32,
}

impl DaemonPaths {
    pub fn rooted(root: &Path, launchctl: &Path, file_uid: u32, file_gid: u32) -> Self {
        Self {
            helper: root.join("Library/PrivilegedHelperTools").join(LABEL),
            plist: root
                .join("Library/LaunchDaemons")
                .join(format!("{LABEL}.plist")),
            socket: root.join("var/run").join(format!("{LABEL}.sock")),
            log: root.join("var/log").join(format!("{LABEL}.log")),
            launchctl: launchctl.to_path_buf(),
            file_uid,
            file_gid,
        }
    }

    pub fn system() -> Self {
        Self::rooted(Path::new("/"), Path::new("/bin/launchctl"), 0, 0)
    }
}

fn xml_escape(path: &Path) -> String {
    path.to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn plist(paths: &DaemonPaths, uid: u32) -> String {
    // plist는 8진수를 지원하지 않아 SockPathMode 0600을 10진수 384로 적는다.
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#,
            r#"<plist version="1.0"><dict>"#,
            "<key>Label</key><string>{label}</string>",
            "<key>ProgramArguments</key><array><string>{helper}</string><string>--uid</string><string>{uid}</string></array>",
            "<key>RunAtLoad</key><true/>",
            "<key>Sockets</key><dict><key>{socket_name}</key><dict>",
            "<key>SockPathName</key><string>{socket}</string>",
            "<key>SockPathOwner</key><integer>{uid}</integer>",
            "<key>SockPathMode</key><integer>384</integer>",
            "</dict></dict>",
            "<key>StandardErrorPath</key><string>{log}</string>",
            "</dict></plist>",
        ),
        label = LABEL,
        socket_name = SOCKET_NAME,
        helper = xml_escape(&paths.helper),
        socket = xml_escape(&paths.socket),
        log = xml_escape(&paths.log),
        uid = uid,
    )
}

/// 스크립트는 root로 실행되므로 상대 경로와 제어 문자는 만들기 전에 거부한다.
fn quoted(path: &Path) -> Result<String, L10n> {
    path.to_str()
        .filter(|s| path.is_absolute() && !s.chars().any(|c| c.is_ascii_control()))
        .map(shell_quote)
        .ok_or_else(|| {
            L10n::new(
                format!("스크립트에 쓸 수 없는 경로입니다: {path:?}"),
                format!("This path cannot be used in the script: {path:?}"),
            )
        })
}

/// job이 로드되어 있으면 내리고, `print`가 실패할 때까지 기다린다.
const BOOTOUT: &str = concat!(
    r#"if "$L" print "$T" >/dev/null 2>&1; then "#,
    r#""$L" bootout "$T" >/dev/null 2>&1 || :; "#,
    "n=0; ",
    r#"while "$L" print "$T" >/dev/null 2>&1; do "#,
    r#"if [ "$n" -ge 50 ]; then echo "헬퍼 job이 내려가지 않았습니다 / the helper job did not unload: $T" >&2; exit 70; fi; "#,
    "/bin/sleep 0.2; n=$((n+1)); ",
    "done; ",
    "fi",
);

pub fn install_script(
    paths: &DaemonPaths,
    bundled_helper: &Path,
    uid: u32,
) -> Result<String, L10n> {
    let helper = quoted(&paths.helper)?;
    let plist_path = quoted(&paths.plist)?;
    quoted(&paths.socket)?;
    quoted(&paths.log)?;
    let launchctl = quoted(&paths.launchctl)?;
    let source = quoted(bundled_helper)?;
    let content = shell_quote(&plist(paths, uid));
    let owner = format!("{}:{}", paths.file_uid, paths.file_gid);

    Ok([
        "set -eu".to_string(),
        "umask 022".to_string(),
        format!("B={helper}"),
        format!("P={plist_path}"),
        format!("S={source}"),
        format!("L={launchctl}"),
        format!("T=system/{LABEL}"),
        r#"if [ -d "$B" ] || [ -d "$P" ]; then echo "설치 경로가 디렉터리입니다 / an install path is a directory: $B, $P" >&2; exit 72; fi"#.to_string(),
        r#"trap '/bin/rm -f "$B.new" "$P.new"' EXIT"#.to_string(),
        r#"/bin/rm -f "$B.new" "$P.new""#.to_string(),
        r#"/bin/mkdir -p "${B%/*}""#.to_string(),
        // 새 파일을 bootout 전에 모두 준비한다: 준비가 실패해도 실행 중인 job과 기존 파일은 그대로다.
        // cp와 install은 원본의 ACL·확장 속성을 옮겨 root 사본을 사용자가 쓸 수 있게 만들 수 있다.
        r#"/bin/cat "$S" > "$B.new""#.to_string(),
        format!(r#"/usr/sbin/chown {owner} "$B.new""#),
        format!(r#"/bin/chmod {HELPER_MODE:o} "$B.new""#),
        r#"/bin/chmod -N "$B.new""#.to_string(),
        format!(r#"printf '%s' {content} > "$P.new""#),
        format!(r#"/usr/sbin/chown {owner} "$P.new""#),
        format!(r#"/bin/chmod {PLIST_MODE:o} "$P.new""#),
        r#"/bin/chmod -N "$P.new""#.to_string(),
        BOOTOUT.to_string(),
        // 제자리에서 덮어쓰면 실행 중인 프로세스와 코드 서명 캐시가 깨지므로 rename으로 바꾼다.
        r#"/bin/mv -f "$B.new" "$B""#.to_string(),
        r#"/bin/mv -f "$P.new" "$P""#.to_string(),
        r#""$L" bootstrap system "$P""#.to_string(),
    ]
    .join("; "))
}

pub fn uninstall_script(paths: &DaemonPaths) -> Result<String, L10n> {
    Ok([
        "set -eu".to_string(),
        format!("B={}", quoted(&paths.helper)?),
        format!("P={}", quoted(&paths.plist)?),
        format!("K={}", quoted(&paths.socket)?),
        format!("G={}", quoted(&paths.log)?),
        format!("L={}", quoted(&paths.launchctl)?),
        format!("T=system/{LABEL}"),
        BOOTOUT.to_string(),
        r#"/bin/rm -f "$B" "$P" "$K" "$G" "$B.new" "$P.new""#.to_string(),
    ]
    .join("; "))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskState {
    NotInstalled,
    Ready,
    Outdated,
    OtherUser { uid: u32 },
    Broken { reason: L10n },
}

fn read_error(path: &Path, error: io::Error) -> L10n {
    let path = path.display();
    L10n::new(
        format!("{path}을(를) 읽지 못했습니다: {error}"),
        format!("Could not read {path}: {error}"),
    )
}

fn metadata(path: &Path) -> Result<Option<Metadata>, L10n> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(read_error(path, e)),
    }
}

fn broken(path: &Path, ko: String, en: String) -> DiskState {
    let path = path.display();
    DiskState::Broken {
        reason: L10n::new(format!("{path}: {ko}"), format!("{path}: {en}")),
    }
}

fn socket_owner(content: &str) -> Option<u32> {
    let (_, rest) = content.split_once("<key>SockPathOwner</key><integer>")?;
    rest.split_once("</integer>")?.0.parse().ok()
}

/// 설치본을 읽기만 해서 판정한다.
pub fn inspect(paths: &DaemonPaths, bundled_helper: &Path, uid: u32) -> Result<DiskState, L10n> {
    let (helper, plist_meta) = match (metadata(&paths.helper)?, metadata(&paths.plist)?) {
        (Some(helper), Some(plist)) => (helper, plist),
        (None, None) => return Ok(DiskState::NotInstalled),
        (helper, _) => {
            let missing = if helper.is_none() {
                &paths.helper
            } else {
                &paths.plist
            };
            return Ok(broken(
                missing,
                "파일이 없습니다".into(),
                "the file is missing".into(),
            ));
        }
    };
    let files = [
        (&paths.helper, &helper, HELPER_MODE),
        (&paths.plist, &plist_meta, PLIST_MODE),
    ];

    for (path, meta, _) in files {
        if !meta.file_type().is_file() {
            return Ok(broken(
                path,
                "일반 파일이 아닙니다".into(),
                "not a regular file".into(),
            ));
        }
    }
    for (path, meta, _) in files {
        if (meta.uid(), meta.gid()) != (paths.file_uid, paths.file_gid) {
            let actual = format!("{}:{}", meta.uid(), meta.gid());
            let expected = format!("{}:{}", paths.file_uid, paths.file_gid);
            return Ok(broken(
                path,
                format!("소유자가 {actual}입니다(기대값 {expected})"),
                format!("the owner is {actual} (expected {expected})"),
            ));
        }
    }
    for (path, meta, expected) in files {
        let actual = meta.mode() & 0o7777;
        if actual != expected {
            return Ok(broken(
                path,
                format!("권한이 {actual:o}입니다(기대값 {expected:o})"),
                format!("the mode is {actual:o} (expected {expected:o})"),
            ));
        }
    }

    let mut content = Vec::new();
    File::open(&paths.plist)
        .and_then(|file| file.take(PLIST_READ_LIMIT).read_to_end(&mut content))
        .map_err(|e| read_error(&paths.plist, e))?;
    if content != plist(paths, uid).as_bytes() {
        let content = String::from_utf8_lossy(&content);
        return Ok(match socket_owner(&content) {
            Some(other) if other != uid && content == plist(paths, other) => {
                DiskState::OtherUser { uid: other }
            }
            _ => DiskState::Outdated,
        });
    }

    let installed = fs::read(&paths.helper).map_err(|e| read_error(&paths.helper, e))?;
    let bundled = fs::read(bundled_helper).map_err(|e| read_error(bundled_helper, e))?;
    Ok(if installed == bundled {
        DiskState::Ready
    } else {
        DiskState::Outdated
    })
}
