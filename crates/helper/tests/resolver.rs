use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use ssh_jumper_core::dns::{RESOLVER_MARKER, resolver_contents};
use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::ipc::{ErrorCode, Response};
use ssh_jumper_core::natlook::PfiocNatlook;
use ssh_jumper_core::pf_rules::PfShow;
use ssh_jumper_helper::resolver::ResolverDir;
use ssh_jumper_helper::{PfBackend, Session};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-resolver-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn domains(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    out.sort();
    out
}

#[test]
fn writes_managed_files_with_mode_0644() {
    let base = temp("write");
    let dir = base.join("resolver");
    let mut r = ResolverDir::new(&dir);
    r.set(&domains(&["Corp.Example.com", "internal"]), 5300).unwrap();

    assert_eq!(names(&dir), ["corp.example.com", "internal"]);
    let file = dir.join("corp.example.com");
    assert_eq!(fs::read_to_string(&file).unwrap(), resolver_contents(5300));
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644);
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o755);
}

#[test]
fn set_replaces_the_managed_set_and_updates_the_port() {
    let dir = temp("replace");
    let mut r = ResolverDir::new(&dir);
    r.set(&domains(&["a.com", "b.com"]), 5300).unwrap();
    r.set(&domains(&["b.com", "c.com"]), 5400).unwrap();

    assert_eq!(names(&dir), ["b.com", "c.com"]);
    assert_eq!(fs::read_to_string(dir.join("b.com")).unwrap(), resolver_contents(5400));
}

#[test]
fn clear_removes_only_files_this_session_wrote() {
    let dir = temp("clear");
    let stale = dir.join("stale.com");
    fs::write(&stale, resolver_contents(1)).unwrap();
    let mut r = ResolverDir::new(&dir);
    r.set(&domains(&["a.com"]), 5300).unwrap();
    r.clear().unwrap();

    assert_eq!(names(&dir), ["stale.com"]);
    r.clear().unwrap();
}

#[test]
fn remove_stale_deletes_managed_files_and_keeps_others() {
    let dir = temp("stale");
    fs::write(dir.join("old.com"), resolver_contents(1234)).unwrap();
    fs::write(dir.join(".left.com.sjtmp"), resolver_contents(1234)).unwrap();
    fs::write(dir.join("mine.com"), "nameserver 10.0.0.1\n").unwrap();
    fs::write(dir.join("tricky.com"), format!("nameserver 1.1.1.1\n{RESOLVER_MARKER}\n")).unwrap();
    let mut r = ResolverDir::new(&dir);
    r.remove_stale().unwrap();

    assert_eq!(names(&dir), ["mine.com", "tricky.com"]);
    ResolverDir::new(dir.join("missing")).remove_stale().unwrap();
}

#[test]
fn refuses_to_touch_an_unmanaged_file_and_changes_nothing() {
    let dir = temp("foreign");
    let foreign = dir.join("corp.example.com");
    fs::write(&foreign, "nameserver 10.9.9.9\n").unwrap();
    let mut r = ResolverDir::new(&dir);
    let err = r.set(&domains(&["a.com", "corp.example.com"]), 5300).unwrap_err();

    assert_eq!(err.code, ErrorCode::ResolverConflict);
    assert_eq!(
        err.message.ko,
        format!("다른 프로그램이 만든 resolver 파일이 있어 건드리지 않습니다: {}", foreign.display())
    );
    assert!(err.message.en.contains(&foreign.display().to_string()));
    assert_eq!(fs::read_to_string(&foreign).unwrap(), "nameserver 10.9.9.9\n");
    assert_eq!(names(&dir), ["corp.example.com"], "충돌이 있으면 다른 도메인도 쓰지 않아야 합니다");
    r.clear().unwrap();
    assert_eq!(fs::read_to_string(&foreign).unwrap(), "nameserver 10.9.9.9\n");
}

#[test]
fn does_not_follow_symlinks() {
    let dir = temp("symlink");
    let target = dir.join("target.txt");
    fs::write(&target, resolver_contents(1)).unwrap();
    let link_dir = dir.join("resolver");
    fs::create_dir(&link_dir).unwrap();
    symlink(&target, link_dir.join("a.com")).unwrap();
    let mut r = ResolverDir::new(&link_dir);

    assert_eq!(r.set(&domains(&["a.com"]), 5300).unwrap_err().code, ErrorCode::ResolverConflict);
    r.remove_stale().unwrap();
    assert!(link_dir.join("a.com").symlink_metadata().is_ok(), "링크는 지우지 않아야 합니다");
    assert_eq!(fs::read_to_string(&target).unwrap(), resolver_contents(1));
}

#[test]
fn names_cannot_escape_the_directory() {
    let base = temp("escape");
    let dir = base.join("resolver");
    let mut r = ResolverDir::new(&dir);
    for bad in ["../outside", "a/b", "/abs", "..", ".", "a/../../b", "x\ny"] {
        let err = r.set(&domains(&["ok.com", bad]), 5300).unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest, "{bad}");
    }
    assert!(!dir.exists(), "거부되면 디렉터리도 만들지 않아야 합니다");
    assert_eq!(names(&base), Vec::<String>::new());
}

#[derive(Default)]
struct NoPf;

impl PfBackend for NoPf {
    fn load_rules(&mut self, _: &str) -> Result<(), L10n> {
        Ok(())
    }
    fn flush(&mut self) -> Result<(), L10n> {
        Ok(())
    }
    fn enable(&mut self) -> Result<u64, L10n> {
        Ok(1)
    }
    fn release(&mut self, _: u64) -> Result<(), L10n> {
        Ok(())
    }
    fn lo_skip(&mut self) -> Result<bool, L10n> {
        Ok(false)
    }
    fn show(&mut self, _: PfShow) -> Result<String, L10n> {
        Ok(String::new())
    }
    fn natlook(&mut self, q: &PfiocNatlook) -> Result<PfiocNatlook, L10n> {
        Ok(*q)
    }
}

#[test]
fn session_handles_resolver_requests_and_clears_on_shutdown() {
    let dir = temp("session");
    let mut s = Session::new(NoPf, ResolverDir::new(&dir));
    let set = br#"{"op":"set_resolvers","domains":["Corp.Example.com"],"port":5300}"#;
    assert_eq!(s.handle_line(set), Response::ok());
    assert_eq!(names(&dir), ["corp.example.com"]);

    assert_eq!(s.handle_line(br#"{"op":"clear_resolvers"}"#), Response::ok());
    assert!(names(&dir).is_empty());

    s.handle_line(set);
    s.shutdown().unwrap();
    assert!(names(&dir).is_empty(), "종료하면 resolver 파일도 지워야 합니다");
}

#[test]
fn session_reports_a_conflict_with_its_error_code() {
    let dir = temp("session-conflict");
    fs::write(dir.join("a.com"), "nameserver 10.0.0.1\n").unwrap();
    let mut s = Session::new(NoPf, ResolverDir::new(&dir));
    let r = s.handle_line(br#"{"op":"set_resolvers","domains":["a.com"],"port":5300}"#);
    assert!(!r.ok);
    assert_eq!(r.code, Some(ErrorCode::ResolverConflict));
}

#[test]
fn session_removes_stale_files_on_request() {
    let dir = temp("session-stale");
    fs::write(dir.join("old.com"), resolver_contents(1)).unwrap();
    let mut s = Session::new(NoPf, ResolverDir::new(&dir));
    s.remove_stale_resolvers().unwrap();
    assert!(names(&dir).is_empty());
}
