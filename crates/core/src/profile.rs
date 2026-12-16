use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cidr::{self, CidrError};
use crate::dns::{self, DnsError, MAX_DOMAINS};
use crate::i18n::{L10n, Localize};

pub const STORE_VERSION: u32 = 1;
/// 첫 홉 주소와 합쳐 IPC 한도(64)를 넘지 않게 한다.
pub const MAX_EXCLUDE: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProfileError {
    #[error("지원하지 않는 저장소 버전입니다: {0}")]
    UnknownVersion(u32),
    #[error("프로필 id가 중복되었습니다: {0}")]
    DuplicateId(String),
    #[error("{field} 포트는 0일 수 없습니다")]
    ZeroPort { field: &'static str },
    #[error("{kind:?} 포워드에는 목적지(dest_host, dest_port)가 필요합니다")]
    MissingDestination { kind: ForwardKind },
    #[error("대역이 올바르지 않습니다: {0}")]
    Cidr(#[from] CidrError),
    #[error("JSON 형식이 올바르지 않습니다: {0}")]
    Json(String),
    #[error("제외 대역이 올바르지 않습니다: {0}")]
    Exclude(CidrError),
    #[error("제외 대역은 프로필당 {MAX_EXCLUDE}개까지입니다: {0}개")]
    TooManyExcludes(usize),
    #[error("DNS 설정이 올바르지 않습니다: {0}")]
    Dns(#[from] DnsError),
    #[error("DNS 도메인은 프로필당 {MAX_DOMAINS}개까지입니다: {0}개")]
    TooManyDomains(usize),
    #[error("DNS 도메인이 중복되었습니다: {0}")]
    DuplicateDomain(String),
}

impl Localize for ProfileError {
    fn localize(&self) -> L10n {
        match self {
            ProfileError::UnknownVersion(v) => L10n::new(
                format!("지원하지 않는 저장소 버전입니다: {v}"),
                format!("Unsupported store version: {v}"),
            ),
            ProfileError::DuplicateId(id) => L10n::new(
                format!("프로필 id가 중복되었습니다: {id}"),
                format!("Duplicate profile id: {id}"),
            ),
            ProfileError::ZeroPort { field } => L10n::new(
                format!("{field} 포트는 0일 수 없습니다"),
                format!("The {field} port cannot be 0"),
            ),
            ProfileError::MissingDestination { kind } => L10n::new(
                format!("{kind:?} 포워드에는 목적지(dest_host, dest_port)가 필요합니다"),
                format!("A {kind:?} forward needs a destination (dest_host, dest_port)"),
            ),
            ProfileError::Cidr(e) => L10n::caused_by(
                L10n::new("대역이 올바르지 않습니다", "Invalid CIDR range"),
                &e.localize(),
            ),
            ProfileError::Json(e) => L10n::new(
                format!("JSON 형식이 올바르지 않습니다: {e}"),
                format!("Invalid JSON format: {e}"),
            ),
            ProfileError::Exclude(e) => L10n::caused_by(
                L10n::new("제외 대역이 올바르지 않습니다", "Invalid excluded range"),
                &e.localize(),
            ),
            ProfileError::TooManyExcludes(n) => L10n::new(
                format!("제외 대역은 프로필당 {MAX_EXCLUDE}개까지입니다: {n}개"),
                format!("A profile can have at most {MAX_EXCLUDE} excluded ranges: got {n}"),
            ),
            ProfileError::Dns(e) => L10n::caused_by(
                L10n::new("DNS 설정이 올바르지 않습니다", "Invalid DNS settings"),
                &e.localize(),
            ),
            ProfileError::TooManyDomains(n) => L10n::new(
                format!("DNS 도메인은 프로필당 {MAX_DOMAINS}개까지입니다: {n}개"),
                format!("A profile can have at most {MAX_DOMAINS} DNS domains: got {n}"),
            ),
            ProfileError::DuplicateDomain(d) => L10n::new(
                format!("DNS 도메인이 중복되었습니다: {d}"),
                format!("Duplicate DNS domain: {d}"),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfig {
    pub host: String,
    pub user: String,
    pub port: u16,
    pub identity_file: Option<String>,
    #[serde(default)]
    pub jump: Vec<String>,
    /// 없으면 ssh 기본 설정(~/.ssh/config와 /etc/ssh/ssh_config)을 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CidrEntry {
    pub cidr: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    Local,
    Remote,
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub kind: ForwardKind,
    pub bind_addr: String,
    pub listen_port: u16,
    pub dest_host: Option<String>,
    pub dest_port: Option<u16>,
}

/// 도메인별 DNS. `domains`의 이름은 터널 너머의 `server`에 묻는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsConfig {
    /// IPv4 또는 IPv4:포트(기본 53).
    pub server: String,
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub ssh: SshConfig,
    #[serde(default)]
    pub cidrs: Vec<CidrEntry>,
    #[serde(default)]
    pub forwards: Vec<Forward>,
    /// 켜진 대역 안에서 터널로 보내지 않을 대역.
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<DnsConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileStore {
    pub version: u32,
    pub profiles: Vec<Profile>,
}

impl Forward {
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.listen_port == 0 {
            return Err(ProfileError::ZeroPort {
                field: "listen_port",
            });
        }
        match self.kind {
            ForwardKind::Local | ForwardKind::Remote => {
                let host_ok = self.dest_host.as_deref().is_some_and(|h| !h.is_empty());
                if !host_ok || self.dest_port.is_none() {
                    return Err(ProfileError::MissingDestination { kind: self.kind });
                }
            }
            ForwardKind::Dynamic => {}
        }
        if self.dest_port == Some(0) {
            return Err(ProfileError::ZeroPort { field: "dest_port" });
        }
        Ok(())
    }
}

impl DnsConfig {
    pub fn validate(&self) -> Result<(), ProfileError> {
        dns::parse_server(&self.server)?;
        if self.domains.len() > MAX_DOMAINS {
            return Err(ProfileError::TooManyDomains(self.domains.len()));
        }
        let mut seen = HashSet::new();
        for text in &self.domains {
            let name = dns::validate_domain(text)?;
            if !seen.insert(name.clone()) {
                return Err(ProfileError::DuplicateDomain(name));
            }
        }
        Ok(())
    }
}

impl Profile {
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.ssh.port == 0 {
            return Err(ProfileError::ZeroPort { field: "ssh.port" });
        }
        for forward in &self.forwards {
            forward.validate()?;
        }
        let cidrs: Vec<&str> = self.cidrs.iter().map(|c| c.cidr.as_str()).collect();
        cidr::validate_set(&cidrs)?;
        if self.exclude.len() > MAX_EXCLUDE {
            return Err(ProfileError::TooManyExcludes(self.exclude.len()));
        }
        for text in &self.exclude {
            cidr::parse(text).map_err(ProfileError::Exclude)?;
        }
        if let Some(dns) = &self.dns {
            dns.validate()?;
        }
        Ok(())
    }
}

impl ProfileStore {
    pub fn new() -> Self {
        Self {
            version: STORE_VERSION,
            profiles: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.version != STORE_VERSION {
            return Err(ProfileError::UnknownVersion(self.version));
        }
        let mut ids = HashSet::new();
        for profile in &self.profiles {
            if !ids.insert(profile.id.as_str()) {
                return Err(ProfileError::DuplicateId(profile.id.clone()));
            }
            profile.validate()?;
        }
        Ok(())
    }

    pub fn from_json(json: &str) -> Result<Self, ProfileError> {
        let store: Self =
            serde_json::from_str(json).map_err(|e| ProfileError::Json(e.to_string()))?;
        store.validate()?;
        Ok(store)
    }
}

impl Default for ProfileStore {
    fn default() -> Self {
        Self::new()
    }
}
