use serde::{Deserialize, Serialize};

use crate::i18n::{L10n, LanguagePref};
use crate::network;
use crate::state::{MAX_RETRIES_LIMIT, ReconnectPolicy};

pub const SETTINGS_FILE: &str = "settings.json";
pub const MAX_TRUSTED_NETWORKS: usize = 32;
const MAX_LABEL_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoConnectMode {
    #[default]
    Off,
    /// 앱을 시작할 때 한 번 연결한다.
    Launch,
    /// 시작할 때와 네트워크가 바뀔 때마다 신뢰 여부에 따라 연결하거나 끊는다.
    Network,
}

/// 기본 게이트웨이의 IP와 MAC으로 알아보는 네트워크. SSID는 위치 권한 없이는 읽을 수 없어 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedNetwork {
    pub gateway_ip: String,
    /// 소문자 두 자리 16진수를 `:`로 이은 형식(`a4:83:e7:01:02:03`).
    pub gateway_mac: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoConnect {
    pub mode: AutoConnectMode,
    pub profile_id: Option<String>,
    pub trusted: Vec<TrustedNetwork>,
}

/// 앱 전체 설정. 파일이나 항목이 없으면 기본값을 쓴다.
/// 로그인 시 자동 실행 여부는 여기 두지 않고 LaunchAgent 파일이 있는지로 판단한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub reconnect: ReconnectPolicy,
    pub notify: bool,
    pub language: LanguagePref,
    pub auto_connect: AutoConnect,
    /// 첫 실행 온보딩을 끝냈거나 건너뛰었으면 참. 그 뒤로는 시작할 때 온보딩을 띄우지 않는다.
    pub onboarding_done: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            reconnect: ReconnectPolicy::default(),
            notify: true,
            language: LanguagePref::System,
            auto_connect: AutoConnect::default(),
            onboarding_done: false,
        }
    }
}

impl AppSettings {
    /// 프로필이 실제로 있는지는 프로필 저장소를 아는 쪽(`AppCore`)이 확인한다.
    pub fn validate(&self) -> Result<(), L10n> {
        if self.reconnect.max_retries > MAX_RETRIES_LIMIT {
            return Err(L10n::new(
                format!("재연결 횟수는 0~{MAX_RETRIES_LIMIT}회만 쓸 수 있습니다"),
                format!("Reconnect attempts must be between 0 and {MAX_RETRIES_LIMIT}"),
            ));
        }
        self.auto_connect.validate()
    }
}

impl AutoConnect {
    fn validate(&self) -> Result<(), L10n> {
        if self.mode != AutoConnectMode::Off && self.profile_id.as_deref().is_none_or(str::is_empty) {
            return Err(L10n::new(
                "자동 연결을 켜려면 연결할 프로필을 골라야 합니다",
                "Choose a profile to connect before turning on auto-connect",
            ));
        }
        if self.trusted.len() > MAX_TRUSTED_NETWORKS {
            return Err(L10n::new(
                format!("신뢰 네트워크는 {MAX_TRUSTED_NETWORKS}개까지입니다: {}개", self.trusted.len()),
                format!("At most {MAX_TRUSTED_NETWORKS} trusted networks are allowed: got {}", self.trusted.len()),
            ));
        }
        for net in &self.trusted {
            let invalid = |what: &str, value: &str| {
                L10n::new(
                    format!("신뢰 네트워크의 {what}이(가) 올바르지 않습니다: {value}"),
                    format!("Invalid {what} in a trusted network: {value}"),
                )
            };
            if net.gateway_ip.parse::<std::net::Ipv4Addr>().is_err() {
                return Err(invalid("게이트웨이 IP", &net.gateway_ip));
            }
            if network::normalize_mac(&net.gateway_mac).as_deref() != Some(net.gateway_mac.as_str()) {
                return Err(invalid("게이트웨이 MAC", &net.gateway_mac));
            }
            if net.label.chars().count() > MAX_LABEL_CHARS {
                return Err(invalid("이름", &net.label));
            }
        }
        Ok(())
    }
}
