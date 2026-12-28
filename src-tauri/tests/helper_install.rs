use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ssh_jumper_core::daemon::{self, DaemonPaths};
use ssh_jumper_core::i18n::{L10n, Lang};
use ssh_jumper_lib::helper_install::{
    AdminError, HelperInstaller, HelperState, PrivilegedRunner, install_prompt, replace_prompt,
    uninstall_prompt,
};
use ssh_jumper_lib::logfile::AppLog;
use ssh_jumper_lib::session::BoxFuture;

const UID: u32 = 501;

const FAKE_LAUNCHCTL: &str = r#"#!/bin/sh
D=${0%/*}
case "$1" in
print) [ -f "$D/loaded" ] && exit 0; exit 113;;
bootstrap) [ -f "$D/fail_bootstrap" ] && exit 5; : > "$D/loaded";;
bootout) /bin/rm -f "$D/loaded";;
esac
exit 0
"#;

/// 관리자 권한 없이 임시 폴더 안에서만 스크립트를 실행한다.
struct FakeRunner {
    root: PathBuf,
    paths: DaemonPaths,
    prompts: Mutex<Vec<String>>,
    cancel: AtomicBool,
}

impl PrivilegedRunner for FakeRunner {
    fn run_admin<'a>(
        &'a self,
        script: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AdminError>> {
        Box::pin(async move {
            self.prompts.lock().unwrap().push(prompt.to_string());
            if self.cancel.load(Ordering::SeqCst) {
                return Err(AdminError::Canceled);
            }
            assert!(self.root.starts_with(std::env::temp_dir()));
            let p = &self.paths;
            for path in [&p.helper, &p.plist, &p.log, &p.launchctl] {
                assert!(path.starts_with(&self.root), "{path:?}");
            }
            assert!(p.socket.starts_with(std::env::temp_dir()), "{:?}", p.socket);
            for system in ["'/Library", "'/var/run", "'/var/log", "'/bin/launchctl'"] {
                assert!(!script.contains(system), "{system}");
            }
            let out = Command::new("/bin/sh")
                .arg("-c")
                .arg(script)
                .current_dir(&self.root)
                .output()
                .unwrap();
            if out.status.success() {
                Ok(())
            } else {
                Err(AdminError::Failed(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ))
            }
        })
    }

    fn is_loaded(&self) -> BoxFuture<'_, Result<bool, L10n>> {
        Box::pin(async move {
            let status = Command::new(&self.paths.launchctl)
                .args(["print", "system/com.sshjumper.helper"])
                .status()
                .unwrap();
            Ok(status.success())
        })
    }
}

struct Fixture {
    root: PathBuf,
    paths: DaemonPaths,
    bundled: PathBuf,
    runner: Arc<FakeRunner>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn fixture(name: &str) -> Fixture {
    fixture_with(name, None)
}

fn fixture_with(name: &str, socket: Option<PathBuf>) -> Fixture {
    let root =
        std::env::temp_dir().join(format!("ssh-jumper-install-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for dir in ["Library/LaunchDaemons", "var/run", "var/log"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let launchctl = root.join("launchctl");
    fs::write(&launchctl, FAKE_LAUNCHCTL).unwrap();
    set_mode(&launchctl, 0o755);
    let bundled = root.join("bundled-helper");
    fs::write(&bundled, b"helper v1").unwrap();
    let meta = fs::metadata(&root).unwrap();
    let mut paths = DaemonPaths::rooted(&root, &launchctl, meta.uid(), meta.gid());
    if let Some(socket) = socket {
        paths.socket = socket;
    }
    let runner = Arc::new(FakeRunner {
        root: root.clone(),
        paths: paths.clone(),
        prompts: Mutex::new(Vec::new()),
        cancel: AtomicBool::new(false),
    });
    Fixture {
        root,
        paths,
        bundled,
        runner,
    }
}

impl Fixture {
    fn installer_for(&self, uid: u32, replace_outdated: bool) -> HelperInstaller {
        HelperInstaller::new(
            self.paths.clone(),
            self.bundled.clone(),
            uid,
            replace_outdated,
            self.runner.clone(),
            Arc::new(AppLog::open(&self.root.join("logs/app.log"))),
        )
    }

    fn installer(&self) -> HelperInstaller {
        self.installer_for(UID, true)
    }

    fn prompts(&self) -> Vec<String> {
        self.runner.prompts.lock().unwrap().clone()
    }

    fn loaded(&self) -> bool {
        self.root.join("loaded").exists()
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn outdated_reason() -> L10n {
    L10n::new(
        "설치된 헬퍼가 이 앱에 들어 있는 헬퍼와 다릅니다",
        "The installed helper differs from the helper inside this app",
    )
}

#[tokio::test]
async fn fresh_install_asks_once() {
    let f = fixture("fresh");
    let installer = f.installer();
    assert_eq!(installer.state().await.unwrap(), HelperState::NotInstalled);

    installer.ensure().await.unwrap();
    assert_eq!(f.prompts(), [install_prompt().ko]);
    assert_eq!(installer.state().await.unwrap(), HelperState::Ready);

    installer.ensure().await.unwrap();
    assert_eq!(f.prompts().len(), 1);
}

#[tokio::test]
async fn changed_bundled_helper_is_replaced_with_its_own_prompt() {
    let f = fixture("replace");
    let installer = f.installer();
    installer.ensure().await.unwrap();
    // 이전 inode가 재사용되지 않도록 붙잡아 둔다.
    let old = fs::File::open(&f.paths.helper).unwrap();
    fs::write(&f.bundled, b"helper v2").unwrap();
    assert_eq!(installer.state().await.unwrap(), HelperState::Outdated);

    installer.ensure().await.unwrap();

    let prompt = f.prompts().pop().unwrap();
    assert_eq!(prompt, replace_prompt(&outdated_reason()).ko);
    assert_ne!(prompt, install_prompt().ko);
    assert_ne!(
        fs::metadata(&f.paths.helper).unwrap().ino(),
        old.metadata().unwrap().ino()
    );
}

#[tokio::test]
async fn unbundled_build_keeps_a_loaded_outdated_helper() {
    let f = fixture("dev");
    f.installer().ensure().await.unwrap();
    fs::write(&f.bundled, b"helper v2").unwrap();
    let installer = f.installer_for(UID, false);
    assert_eq!(installer.state().await.unwrap(), HelperState::Outdated);

    installer.ensure().await.unwrap();

    assert_eq!(f.prompts().len(), 1);
    assert_eq!(fs::read(&f.paths.helper).unwrap(), b"helper v1");
}

#[tokio::test]
async fn writable_helper_is_broken_and_reinstalled() {
    let f = fixture("mode");
    let installer = f.installer();
    installer.ensure().await.unwrap();
    set_mode(&f.paths.helper, 0o777);
    assert!(matches!(
        installer.state().await.unwrap(),
        HelperState::Broken { .. }
    ));

    installer.ensure().await.unwrap();

    assert_eq!(mode(&f.paths.helper), 0o755);
}

#[tokio::test]
async fn symlinked_helper_is_broken_and_reinstalled() {
    let f = fixture("symlink");
    let installer = f.installer();
    installer.ensure().await.unwrap();
    fs::remove_file(&f.paths.helper).unwrap();
    symlink(&f.bundled, &f.paths.helper).unwrap();
    assert!(matches!(
        installer.state().await.unwrap(),
        HelperState::Broken { .. }
    ));

    installer.ensure().await.unwrap();

    assert!(
        fs::symlink_metadata(&f.paths.helper)
            .unwrap()
            .file_type()
            .is_file()
    );
}

#[tokio::test]
async fn helper_of_another_user_is_replaced_after_asking() {
    let f = fixture("other-user");
    f.installer().ensure().await.unwrap();
    let installer = f.installer_for(502, true);
    assert_eq!(
        installer.state().await.unwrap(),
        HelperState::OtherUser { uid: UID }
    );

    installer.ensure().await.unwrap();

    assert!(f.prompts()[1].contains("501"), "{}", f.prompts()[1]);
    assert_eq!(
        fs::read_to_string(&f.paths.plist).unwrap(),
        daemon::plist(&f.paths, 502)
    );
}

#[tokio::test]
async fn bootstrap_failure_reports_how_to_turn_the_helper_on() {
    let f = fixture("bootstrap-fail");
    fs::write(f.root.join("fail_bootstrap"), "").unwrap();
    let installer = f.installer();

    let err = installer.ensure().await.unwrap_err();

    assert!(err.ko.contains("com.sshjumper.helper") && err.ko.contains("로그인 항목"), "{}", err.ko);
    assert!(err.en.contains("Login Items"), "{}", err.en);
    assert_eq!(installer.state().await.unwrap(), HelperState::NotLoaded);

    fs::remove_file(f.root.join("fail_bootstrap")).unwrap();
    installer.ensure().await.unwrap();
    assert_eq!(installer.state().await.unwrap(), HelperState::Ready);
}

#[tokio::test]
async fn canceled_prompt_changes_nothing() {
    let f = fixture("cancel");
    f.runner.cancel.store(true, Ordering::SeqCst);

    let err = f.installer().ensure().await.unwrap_err();

    assert_eq!(
        err.ko,
        "관리자 암호 입력이 취소되었습니다. 대역과 DNS를 쓰려면 관리자가 헬퍼 설치를 한 번 승인해야 합니다"
    );
    assert!(!f.paths.helper.exists() && !f.paths.plist.exists());
    assert!(!f.loaded());
}

#[tokio::test]
async fn ensure_never_connects_to_the_socket() {
    // 유닉스 소켓 경로는 104바이트 제한이 있다.
    let socket = std::env::temp_dir().join(format!("sj-{}.sock", std::process::id()));
    let _ = fs::remove_file(&socket);
    let f = fixture_with("socket", Some(socket.clone()));
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let installer = f.installer();

    installer.ensure().await.unwrap();
    installer.ensure().await.unwrap();

    let accepted = listener.accept().map(|_| ()).unwrap_err();
    assert_eq!(accepted.kind(), std::io::ErrorKind::WouldBlock);
    fs::remove_file(&socket).unwrap();
}

#[tokio::test]
async fn uninstall_removes_the_helper_and_skips_when_absent() {
    let f = fixture("uninstall");
    let installer = f.installer();
    installer.uninstall().await.unwrap();
    assert!(f.prompts().is_empty());

    installer.ensure().await.unwrap();
    installer.uninstall().await.unwrap();

    assert_eq!(f.prompts()[1], uninstall_prompt().ko);
    assert_eq!(installer.state().await.unwrap(), HelperState::NotInstalled);
    assert!(!f.loaded());
}

#[tokio::test]
async fn prompts_follow_the_language() {
    let f = fixture("english");
    let installer = f.installer();
    installer.set_lang(Lang::En);

    installer.ensure().await.unwrap();

    assert_eq!(f.prompts(), [install_prompt().en]);
}
