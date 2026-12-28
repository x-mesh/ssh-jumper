use std::path::Path;

use ssh_jumper_core::daemon::{DaemonPaths, LABEL};
use ssh_jumper_core::login_item;

const CASK: &str = include_str!("../../../scripts/update-homebrew-cask.sh");
const MAKEFILE: &str = include_str!("../../../Makefile");

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn uninstallers_name_the_installed_paths() {
    let paths = DaemonPaths::system();
    for (name, content) in [("cask", CASK), ("Makefile", MAKEFILE)] {
        for expected in [
            LABEL,
            text(&paths.helper),
            text(&paths.socket),
            text(&paths.log),
        ] {
            assert!(content.contains(expected), "{name}: {expected}");
        }
    }
    assert!(MAKEFILE.contains(text(&paths.plist)));
    assert!(MAKEFILE.contains(&format!("HELPER_LABEL := {LABEL}\n")));
}

#[test]
fn login_item_is_removed_by_zap_only() {
    let (_, from_uninstall) = CASK.split_once("uninstall launchctl:").unwrap();
    let (uninstall, _) = from_uninstall.split_once("\n\n").unwrap();
    assert!(!uninstall.contains("LaunchAgents"));

    let (_, zap) = CASK.split_once("zap trash:").unwrap();
    let plist = format!("~/Library/LaunchAgents/{}.plist", login_item::LABEL);
    assert!(zap.contains(&plist));
}

#[test]
fn cask_unloads_the_helper_job() {
    assert!(CASK.contains(&format!("launchctl: \"{LABEL}\"")));
}

#[test]
fn caveats_drop_the_bundled_helper_sentence() {
    assert!(!CASK.contains("to start the bundled network helper"));
}

#[test]
fn socket_path_differs_from_the_previous_release() {
    let paths = DaemonPaths::system();
    assert!(!text(&paths.socket).starts_with("/var/run/ssh-jumper-"));
}
