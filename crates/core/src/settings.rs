use serde::{Deserialize, Serialize};

use crate::i18n::{L10n, LanguagePref};
use crate::state::{MAX_RETRIES_LIMIT, ReconnectPolicy};

pub const SETTINGS_FILE: &str = "settings.json";

/// 앱 전체 설정. 파일이나 항목이 없으면 기본값을 쓴다.
/// 로그인 시 자동 실행 여부는 여기 두지 않고 LaunchAgent 파일이 있는지로 판단한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub reconnect: ReconnectPolicy,
    pub notify: bool,
    pub language: LanguagePref,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            reconnect: ReconnectPolicy::default(),
            notify: true,
            language: LanguagePref::System,
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), L10n> {
        if self.reconnect.max_retries > MAX_RETRIES_LIMIT {
            return Err(L10n::new(
                format!("재연결 횟수는 0~{MAX_RETRIES_LIMIT}회만 쓸 수 있습니다"),
                format!("Reconnect attempts must be between 0 and {MAX_RETRIES_LIMIT}"),
            ));
        }
        Ok(())
    }
}
