use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ssh_jumper_core::daemon::*;

const UID: u32 = 501;

const FAKE_LAUNCHCTL: &str = r#"#!/bin/sh
D=${0%/*}
echo "$*" >> "$D/calls"
case "$1" in
print)
  if [ -f "$D/lingering" ]; then
    n=$(/bin/cat "$D/lingering")
    if [ "$n" -gt 0 ]; then echo $((n-1)) > "$D/lingering"; exit 0; fi
  fi
  [ -f "$D/loaded" ] && exit 0
  echo 'Could not find service' >&2
  exit 113;;
bootstrap)
  [ -f "$D/fail_bootstrap" ] && exit 5
  : > "$D/loaded";;
bootout)
  [ -f "$D/stuck" ] || /bin/rm -f "$D/loaded"
  if [ -f "$D/delay" ]; then /bin/cat "$D/delay" > "$D/lingering"; fi;;
esac
exit 0
"#;

struct Fixture {
    root: PathBuf,
    paths: DaemonPaths,
    bundled: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// helper의 부모 폴더는 만들지 않는다. 설치 스크립트가 만들어야 한다.
fn fixture(name: &str) -> Fixture {
    let root =
        std::env::temp_dir().join(format!("ssh-jumper-daemon-{}-{name}", std::process::id()));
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
    let paths = DaemonPaths::rooted(&root, &launchctl, meta.uid(), meta.gid());
    Fixture {
        root,
        paths,
        bundled,
    }
}

impl Fixture {
    fn sh(&self, script: &str) -> Output {
        // 실제 시스템 경로를 가리키는 스크립트는 실행하지 않는다.
        assert!(self.root.starts_with(std::env::temp_dir()));
        let p = &self.paths;
        for path in [&p.helper, &p.plist, &p.socket, &p.log, &p.launchctl] {
            assert!(path.starts_with(&self.root), "{path:?}");
        }
        Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .current_dir(&self.root)
            .output()
            .unwrap()
    }

    fn install_from(&self, bundled: &Path) -> Output {
        self.sh(&install_script(&self.paths, bundled, UID).unwrap())
    }

    fn install(&self) -> Output {
        self.install_from(&self.bundled)
    }

    fn install_ok(&self) {
        let out = self.install();
        assert!(out.status.success(), "{out:?}");
    }

    fn uninstall(&self) -> Output {
        self.sh(&uninstall_script(&self.paths).unwrap())
    }

    fn inspect(&self) -> DiskState {
        inspect(&self.paths, &self.bundled, UID).unwrap()
    }

    fn mark(&self, name: &str, content: &str) {
        fs::write(self.root.join(name), content).unwrap();
    }

    fn loaded(&self) -> bool {
        self.root.join("loaded").exists()
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.root.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn assert_no_temp_files(&self) {
        for path in [&self.paths.helper, &self.paths.plist] {
            let temp = PathBuf::from(format!("{}.new", path.display()));
            assert!(fs::symlink_metadata(&temp).is_err(), "{temp:?}");
        }
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn ino(path: &Path) -> u64 {
    fs::symlink_metadata(path).unwrap().ino()
}

fn assert_broken(f: &Fixture) {
    let state = f.inspect();
    assert!(matches!(state, DiskState::Broken { .. }), "{state:?}");
}

#[test]
fn system_and_rooted_paths() {
    let system = DaemonPaths::system();
    assert_eq!(
        system.helper,
        Path::new("/Library/PrivilegedHelperTools/com.sshjumper.helper")
    );
    assert_eq!(
        system.plist,
        Path::new("/Library/LaunchDaemons/com.sshjumper.helper.plist")
    );
    assert_eq!(
        system.socket,
        Path::new("/var/run/com.sshjumper.helper.sock")
    );
    assert_eq!(system.log, Path::new("/var/log/com.sshjumper.helper.log"));
    assert_eq!(system.launchctl, Path::new("/bin/launchctl"));
    assert_eq!((system.file_uid, system.file_gid), (0, 0));

    let rooted = DaemonPaths::rooted(Path::new("/r"), Path::new("/l"), 1, 2);
    assert_eq!(
        rooted.helper,
        Path::new("/r/Library/PrivilegedHelperTools/com.sshjumper.helper")
    );
    assert_eq!(
        rooted.plist,
        Path::new("/r/Library/LaunchDaemons/com.sshjumper.helper.plist")
    );
    assert_eq!(
        rooted.socket,
        Path::new("/r/var/run/com.sshjumper.helper.sock")
    );
    assert_eq!(rooted.log, Path::new("/r/var/log/com.sshjumper.helper.log"));
    assert_eq!(rooted.launchctl, Path::new("/l"));
    assert_eq!((rooted.file_uid, rooted.file_gid), (1, 2));
}

#[test]
fn plist_content() {
    let f = fixture("plist");
    let text = plist(&DaemonPaths::system(), UID);
    assert!(!text.contains('\n') && !text.contains('\r'));
    for part in [
        "<key>Label</key><string>com.sshjumper.helper</string>",
        "<key>ProgramArguments</key><array><string>/Library/PrivilegedHelperTools/com.sshjumper.helper</string><string>--uid</string><string>501</string></array>",
        "<key>RunAtLoad</key><true/>",
        "<key>Listeners</key><dict><key>SockPathName</key><string>/var/run/com.sshjumper.helper.sock</string>",
        "<key>SockPathOwner</key><integer>501</integer>",
        "<key>SockPathMode</key><integer>384</integer>",
        "<key>StandardErrorPath</key><string>/var/log/com.sshjumper.helper.log</string>",
    ] {
        assert!(text.contains(part), "{part}");
    }
    assert!(!text.contains("ThrottleInterval") && !text.contains("KeepAlive"));
    let file = f.root.join("x.plist");
    fs::write(&file, text).unwrap();
    let out = Command::new("/usr/bin/plutil")
        .arg("-lint")
        .arg(&file)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn unsafe_paths_are_rejected() {
    let relative = DaemonPaths::rooted(Path::new(""), Path::new("/l"), 0, 0);
    let ok = Path::new("/x/helper");
    assert!(install_script(&relative, ok, UID).is_err());
    assert!(uninstall_script(&relative).is_err());
    let system = DaemonPaths::system();
    for bad in ["/x/a\nb", "/x/a\0b", "relative/helper", ""] {
        assert!(
            install_script(&system, Path::new(bad), UID).is_err(),
            "{bad:?}"
        );
    }
    let mut paths = DaemonPaths::system();
    paths.launchctl = PathBuf::from("launchctl");
    assert!(install_script(&paths, ok, UID).is_err());
    assert!(uninstall_script(&paths).is_err());
}

#[test]
fn system_install_script_text() {
    let script = install_script(
        &DaemonPaths::system(),
        Path::new("/Applications/ssh-jumper.app/Contents/MacOS/ssh-jumper-helper"),
        UID,
    )
    .unwrap();
    println!("{script}");
    assert!(!script.contains('\n') && !script.contains('\r'));
    for part in [
        "/usr/sbin/chown 0:0",
        "/bin/chmod 755",
        "/bin/chmod -N",
        "bootstrap system",
    ] {
        assert!(script.contains(part), "{part}");
    }
    let uninstall = uninstall_script(&DaemonPaths::system()).unwrap();
    assert!(!uninstall.contains('\n'));
    for script in [&script, &uninstall] {
        for banned in ["/usr/bin/install", "kill", "/bin/cp "] {
            assert!(!script.contains(banned), "{banned}");
        }
    }
}

#[test]
fn fresh_install() {
    let f = fixture("fresh");
    assert!(!f.paths.helper.parent().unwrap().exists());
    let out = f.install();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(mode(&f.paths.helper), 0o755);
    assert_eq!(mode(&f.paths.plist), 0o644);
    assert_eq!(fs::read(&f.paths.helper).unwrap(), b"helper v1");
    assert_eq!(
        fs::read_to_string(&f.paths.plist).unwrap(),
        plist(&f.paths, UID)
    );
    assert_eq!(
        f.calls(),
        [
            "print system/com.sshjumper.helper".to_string(),
            format!("bootstrap system {}", f.paths.plist.display()),
        ]
    );
    f.assert_no_temp_files();
    assert_eq!(f.inspect(), DiskState::Ready);
}

#[test]
fn replace_uses_rename_and_bootout_first() {
    let f = fixture("replace");
    f.install_ok();
    let before = ino(&f.paths.helper);
    // 이전 inode가 재사용되지 않도록 붙잡아 둔다.
    let _old = fs::File::open(&f.paths.helper).unwrap();
    fs::write(&f.bundled, b"helper v2").unwrap();
    fs::remove_file(f.root.join("calls")).unwrap();
    f.install_ok();
    assert_ne!(ino(&f.paths.helper), before);
    let calls = f.calls();
    let position = |prefix: &str| calls.iter().position(|c| c.starts_with(prefix)).unwrap();
    assert!(position("bootout") < position("bootstrap"));
    assert_eq!(f.inspect(), DiskState::Ready);
}

#[test]
fn waits_for_slow_bootout() {
    let f = fixture("slow");
    f.install_ok();
    f.mark("delay", "3");
    fs::remove_file(f.root.join("calls")).unwrap();
    f.install_ok();
    let prints = f.calls().iter().filter(|c| c.starts_with("print")).count();
    assert_eq!(prints, 5);
}

#[test]
fn stuck_job_exits_70_and_changes_nothing() {
    let f = fixture("stuck");
    f.install_ok();
    let before = (ino(&f.paths.helper), ino(&f.paths.plist));
    f.mark("stuck", "");
    fs::write(&f.bundled, b"helper v2").unwrap();
    fs::remove_file(f.root.join("calls")).unwrap();
    let out = f.install();
    assert_eq!(out.status.code(), Some(70), "{out:?}");
    assert!(!out.stderr.is_empty());
    assert_eq!((ino(&f.paths.helper), ino(&f.paths.plist)), before);
    assert_eq!(fs::read(&f.paths.helper).unwrap(), b"helper v1");
    assert!(!f.calls().iter().any(|c| c.starts_with("bootstrap")));
    f.assert_no_temp_files();

    let out = f.uninstall();
    assert_eq!(out.status.code(), Some(70), "{out:?}");
    assert!(f.paths.helper.exists() && f.paths.plist.exists());
}

#[test]
fn bootstrap_failure_leaves_new_files() {
    let f = fixture("bootstrap-fail");
    f.install_ok();
    f.mark("fail_bootstrap", "");
    fs::write(&f.bundled, b"helper v2").unwrap();
    let out = f.install();
    assert_eq!(out.status.code(), Some(5), "{out:?}");
    assert_eq!(fs::read(&f.paths.helper).unwrap(), b"helper v2");
    assert!(!f.loaded());
    f.assert_no_temp_files();
    assert_eq!(f.inspect(), DiskState::Ready);
}

#[test]
fn missing_bundled_helper_changes_nothing() {
    let f = fixture("missing");
    f.install_ok();
    let before = (ino(&f.paths.helper), ino(&f.paths.plist));
    fs::remove_file(f.root.join("calls")).unwrap();
    let out = f.install_from(&f.root.join("nope"));
    assert!(!out.status.success(), "{out:?}");
    assert_eq!((ino(&f.paths.helper), ino(&f.paths.plist)), before);
    assert_eq!(fs::read(&f.paths.helper).unwrap(), b"helper v1");
    assert!(f.calls().is_empty());
    assert!(f.loaded());
    f.assert_no_temp_files();
}

#[test]
fn directory_target_exits_72() {
    for (name, pick) in [("dir-helper", 0), ("dir-plist", 1)] {
        let f = fixture(name);
        let target = [&f.paths.helper, &f.paths.plist][pick];
        fs::create_dir_all(target).unwrap();
        let out = f.install();
        assert_eq!(out.status.code(), Some(72), "{out:?}");
        assert!(!out.stderr.is_empty());
        assert!(target.is_dir());
        assert_eq!(fs::read_dir(target).unwrap().count(), 0);
        assert!(f.calls().is_empty());
    }
}

#[test]
fn symlink_helper_is_replaced_not_followed() {
    let f = fixture("symlink");
    let victim = f.root.join("victim");
    fs::write(&victim, b"keep me").unwrap();
    fs::create_dir_all(f.paths.helper.parent().unwrap()).unwrap();
    symlink(&victim, &f.paths.helper).unwrap();
    f.install_ok();
    assert!(
        fs::symlink_metadata(&f.paths.helper)
            .unwrap()
            .file_type()
            .is_file()
    );
    assert_eq!(fs::read(&victim).unwrap(), b"keep me");
}

fn find_named(dir: &Path, name: &str) -> bool {
    fs::read_dir(dir).unwrap().any(|entry| {
        let entry = entry.unwrap();
        entry.file_name() == name
            || (entry.file_type().unwrap().is_dir() && find_named(&entry.path(), name))
    })
}

#[test]
fn awkward_paths_are_not_interpreted() {
    // root 이름에도 같은 문자를 넣어 helper·plist·launchctl 경로의 인용까지 본다.
    let f = fixture(r#"awkward ' " \ & < $(touch pwned) `touch pwned`"#);
    let dir = f.root.join(r#"a b ' " \ $(touch pwned) `touch pwned`"#);
    fs::create_dir_all(&dir).unwrap();
    let bundled = dir.join("helper");
    fs::write(&bundled, b"awkward").unwrap();
    let out = f.install_from(&bundled);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(&f.paths.helper).unwrap(), b"awkward");
    assert_eq!(
        fs::read_to_string(&f.paths.plist).unwrap(),
        plist(&f.paths, UID)
    );
    let lint = Command::new("/usr/bin/plutil")
        .arg("-lint")
        .arg(&f.paths.plist)
        .output()
        .unwrap();
    assert!(lint.status.success(), "{lint:?}");
    assert!(f.uninstall().status.success());
    assert!(!find_named(&f.root, "pwned"));
}

#[test]
fn uninstall_removes_everything() {
    let f = fixture("uninstall");
    let out = f.uninstall();
    assert!(out.status.success(), "{out:?}");

    f.install_ok();
    let temps =
        [&f.paths.helper, &f.paths.plist].map(|p| PathBuf::from(format!("{}.new", p.display())));
    let extra = [&f.paths.socket, &f.paths.log, &temps[0], &temps[1]];
    for path in extra {
        fs::write(path, b"x").unwrap();
    }
    let out = f.uninstall();
    assert!(out.status.success(), "{out:?}");
    for path in extra.into_iter().chain([&f.paths.helper, &f.paths.plist]) {
        assert!(fs::symlink_metadata(path).is_err(), "{path:?}");
    }
    assert!(!f.loaded());
}

#[test]
fn inspect_not_installed_and_ready() {
    let f = fixture("inspect-ready");
    assert_eq!(f.inspect(), DiskState::NotInstalled);
    f.install_ok();
    assert_eq!(f.inspect(), DiskState::Ready);
    assert!(inspect(&f.paths, &f.root.join("nope"), UID).is_err());
}

#[test]
fn inspect_broken() {
    let f = fixture("inspect-broken");
    f.install_ok();
    fs::remove_file(&f.paths.plist).unwrap();
    assert_broken(&f);

    f.install_ok();
    fs::remove_file(&f.paths.helper).unwrap();
    assert_broken(&f);

    f.install_ok();
    fs::remove_file(&f.paths.helper).unwrap();
    symlink(&f.bundled, &f.paths.helper).unwrap();
    assert_broken(&f);

    fs::remove_file(&f.paths.helper).unwrap();
    f.install_ok();
    set_mode(&f.paths.helper, 0o777);
    assert_broken(&f);

    f.install_ok();
    set_mode(&f.paths.plist, 0o600);
    assert_broken(&f);

    f.install_ok();
    let mut paths = f.paths.clone();
    paths.file_uid += 1;
    let state = inspect(&paths, &f.bundled, UID).unwrap();
    assert!(matches!(state, DiskState::Broken { .. }), "{state:?}");
}

#[test]
fn inspect_other_user_and_outdated() {
    let f = fixture("inspect-outdated");
    f.install_ok();
    fs::write(&f.paths.plist, plist(&f.paths, 502)).unwrap();
    assert_eq!(f.inspect(), DiskState::OtherUser { uid: 502 });

    for content in [plist(&f.paths, UID), plist(&f.paths, 502)] {
        fs::write(&f.paths.plist, content + " ").unwrap();
        assert_eq!(f.inspect(), DiskState::Outdated);
    }

    f.install_ok();
    for bytes in [b"helper v2".as_slice(), b"helper v10".as_slice()] {
        fs::write(&f.bundled, bytes).unwrap();
        assert_eq!(f.inspect(), DiskState::Outdated);
    }
}

fn run(program: &str, args: &[&str], path: &Path) -> String {
    let out = Command::new(program).args(args).arg(path).output().unwrap();
    assert!(out.status.success(), "{program} {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn installed_files_drop_acl_and_xattr() {
    let f = fixture("acl");
    run("/bin/chmod", &["+a", "everyone allow write"], &f.bundled);
    run(
        "/usr/bin/xattr",
        &["-w", "com.example.test", "1"],
        &f.bundled,
    );
    for path in [&f.paths.helper, &f.paths.plist] {
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent).unwrap();
        run(
            "/bin/chmod",
            &["+a", "everyone allow write,file_inherit"],
            parent,
        );
    }
    assert!(run("/bin/ls", &["-le"], &f.bundled).contains("everyone allow write"));

    f.install_ok();
    for path in [&f.paths.helper, &f.paths.plist] {
        let listing = run("/bin/ls", &["-le"], path);
        assert_eq!(listing.lines().count(), 1, "{listing}");
        assert!(!run("/usr/bin/xattr", &["-l"], path).contains("com.example.test"));
    }
}
