use std::path::{Path, PathBuf};

use crate::i18n::L10n;

pub const LABEL: &str = "com.sshjumper.app";

/// 로그인할 때 앱을 띄우는 LaunchAgent 파일 위치.
pub fn plist_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

/// 설치한 .app 안의 실행 파일만 등록한다. 개발 빌드 경로를 등록하면 지운 뒤 깨진 항목이 남는다.
pub fn bundled_executable(exe: &Path) -> Result<&Path, L10n> {
    let in_bundle = exe
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(|dir| dir.parent()?.parent())
        .is_some_and(|app| app.extension().is_some_and(|ext| ext == "app"));
    if in_bundle {
        Ok(exe)
    } else {
        Err(L10n::new(
            "설치한 앱(.app)에서 실행할 때만 켤 수 있습니다",
            "Available only when running from the installed app (.app)",
        ))
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn plist(exe: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
</dict>
</plist>
"#,
        xml_escape(&exe.to_string_lossy())
    )
}
