use serde::Serialize;
use thiserror::Error;

use crate::i18n::{L10n, Localize};
use crate::profile::{Forward, ForwardKind, SshConfig};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SshArgsError {
    #[error("{field} 값이 비어 있습니다")]
    Empty { field: &'static str },
    #[error("{field} 값은 '-'로 시작할 수 없습니다: {value}")]
    LeadingDash { field: &'static str, value: String },
    #[error("{field} 값에 공백이나 제어 문자가 있습니다: {value:?}")]
    Whitespace { field: &'static str, value: String },
    #[error("jump 항목에는 쉼표를 쓸 수 없습니다: {0}")]
    CommaInJump(String),
}

impl Localize for SshArgsError {
    fn localize(&self) -> L10n {
        match self {
            SshArgsError::Empty { field } => L10n::new(
                format!("{field} 값이 비어 있습니다"),
                format!("The {field} value is empty"),
            ),
            SshArgsError::LeadingDash { field, value } => L10n::new(
                format!("{field} 값은 '-'로 시작할 수 없습니다: {value}"),
                format!("The {field} value cannot start with '-': {value}"),
            ),
            SshArgsError::Whitespace { field, value } => L10n::new(
                format!("{field} 값에 공백이나 제어 문자가 있습니다: {value:?}"),
                format!("The {field} value contains whitespace or control characters: {value:?}"),
            ),
            SshArgsError::CommaInJump(v) => L10n::new(
                format!("jump 항목에는 쉼표를 쓸 수 없습니다: {v}"),
                format!("A jump entry cannot contain a comma: {v}"),
            ),
        }
    }
}

fn has_space_or_control(s: &str) -> bool {
    s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn check_hop(field: &'static str, value: &str) -> Result<(), SshArgsError> {
    if value.is_empty() {
        return Err(SshArgsError::Empty { field });
    }
    if value.starts_with('-') {
        return Err(SshArgsError::LeadingDash {
            field,
            value: value.into(),
        });
    }
    if has_space_or_control(value) {
        return Err(SshArgsError::Whitespace {
            field,
            value: value.into(),
        });
    }
    Ok(())
}

fn check_address(field: &'static str, value: &str) -> Result<(), SshArgsError> {
    if has_space_or_control(value) {
        return Err(SshArgsError::Whitespace {
            field,
            value: value.into(),
        });
    }
    Ok(())
}

fn forward_args(f: &Forward, out: &mut Vec<String>) -> Result<(), SshArgsError> {
    check_address("bind_addr", &f.bind_addr)?;
    let bind = if f.bind_addr.is_empty() {
        String::new()
    } else {
        format!("{}:", f.bind_addr)
    };
    match f.kind {
        ForwardKind::Dynamic => {
            out.push("-D".into());
            out.push(format!("{bind}{}", f.listen_port));
        }
        ForwardKind::Local | ForwardKind::Remote => {
            let host = f.dest_host.as_deref().unwrap_or_default();
            if host.is_empty() {
                return Err(SshArgsError::Empty { field: "dest_host" });
            }
            check_address("dest_host", host)?;
            let Some(port) = f.dest_port else {
                return Err(SshArgsError::Empty { field: "dest_port" });
            };
            out.push(
                if f.kind == ForwardKind::Local {
                    "-L"
                } else {
                    "-R"
                }
                .into(),
            );
            out.push(format!("{bind}{}:{host}:{port}", f.listen_port));
        }
    }
    Ok(())
}

pub fn build(
    ssh: &SshConfig,
    forwards: &[Forward],
    internal_socks_port: u16,
) -> Result<Vec<String>, SshArgsError> {
    let mut args = vec!["-N".to_string()];
    args.extend(connection_args(ssh)?);
    args.push("-D".into());
    args.push(format!("127.0.0.1:{internal_socks_port}"));
    for f in forwards {
        forward_args(f, &mut args)?;
    }
    args.push("--".into());
    args.push(ssh.host.clone());
    Ok(args)
}

/// 원격 셸에서 고정 명령 하나를 실행할 인자. 명령은 사용자 입력이 아니라 호출자가 정한 상수다.
pub fn remote_command_args(ssh: &SshConfig, command: &str) -> Result<Vec<String>, SshArgsError> {
    let mut args = connection_args(ssh)?;
    args.extend(["-o".to_string(), "ConnectTimeout=10".to_string(), "-T".to_string()]);
    args.push("--".into());
    args.push(ssh.host.clone());
    args.push(command.into());
    Ok(args)
}

/// 터널과 원격 명령이 함께 쓰는 접속 옵션. `-N`, 포워드, 호스트는 넣지 않는다.
fn connection_args(ssh: &SshConfig) -> Result<Vec<String>, SshArgsError> {
    check_hop("host", &ssh.host)?;
    for hop in &ssh.jump {
        if hop.contains(',') {
            return Err(SshArgsError::CommaInJump(hop.clone()));
        }
        check_hop("jump", hop)?;
    }
    check_address("user", &ssh.user)?;
    if let Some(identity) = &ssh.identity_file
        && identity.chars().any(char::is_control)
    {
        return Err(SshArgsError::Whitespace {
            field: "identity_file",
            value: identity.clone(),
        });
    }

    let mut args: Vec<String> = [
        "-S",
        "none",
        "-o",
        "BatchMode=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.extend(config_args(ssh.config_file.as_deref())?);
    if !ssh.jump.is_empty() {
        args.push("-J".into());
        args.push(ssh.jump.join(","));
    }
    if ssh.port != 0 {
        args.push("-p".into());
        args.push(ssh.port.to_string());
    }
    if !ssh.user.is_empty() {
        args.push("-l".into());
        args.push(ssh.user.clone());
    }
    if let Some(identity) = ssh.identity_file.as_deref().filter(|i| !i.is_empty()) {
        args.push("-i".into());
        args.push(identity.into());
    }
    Ok(args)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshDump {
    pub user: Option<String>,
    pub hostname: Option<String>,
    pub identity_files: Vec<String>,
    pub port: Option<u16>,
    pub proxyjump: Option<String>,
    pub proxycommand: Option<String>,
}

pub fn parse_dump(text: &str) -> SshDump {
    let mut dump = SshDump::default();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "user" => dump.user = Some(value.into()),
            "hostname" => dump.hostname = Some(value.into()),
            "identityfile" => dump.identity_files.push(value.into()),
            "port" => dump.port = value.parse().ok(),
            "proxyjump" => dump.proxyjump = Some(value.into()),
            "proxycommand" => dump.proxycommand = Some(value.into()),
            _ => {}
        }
    }
    dump
}

/// 어떤 `Host` 블록에도 걸리지 않을 이름. 이 이름의 `ssh -G` 결과가 ssh 기본값의 기준이 된다.
pub const BASELINE_PROBE_HOST: &str = "ssh-jumper-probe.invalid";

/// 설정 파일을 지정했으면 `-F <경로>`를 돌려준다. 경로는 호출하는 쪽이 `~`를 풀어서 넘긴다.
pub fn config_args(config_file: Option<&str>) -> Result<Vec<String>, SshArgsError> {
    let Some(path) = config_file else {
        return Ok(Vec::new());
    };
    if path.is_empty() {
        return Err(SshArgsError::Empty { field: "config_file" });
    }
    if path.starts_with('-') {
        return Err(SshArgsError::LeadingDash {
            field: "config_file",
            value: path.into(),
        });
    }
    if path.chars().any(char::is_control) {
        return Err(SshArgsError::Whitespace {
            field: "config_file",
            value: path.into(),
        });
    }
    Ok(vec!["-F".into(), path.into()])
}

/// `ssh -G`에 넘길 인자. 별칭과 설정 파일이 옵션으로 해석되지 않도록 검증한다.
pub fn query_args(config_file: Option<&str>, alias: &str) -> Result<Vec<String>, SshArgsError> {
    check_hop("host", alias)?;
    let mut args = config_args(config_file)?;
    args.push("--".into());
    args.push(alias.into());
    Ok(args)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostDefaults {
    pub user: String,
    pub port: u16,
    pub identity_file: Option<String>,
    pub jump: Vec<String>,
}

/// `ssh -G` 결과에서 프로필 칸에 채울 값을 고른다. 키 파일은 설정에 명시된 것을 쓰고,
/// 없으면 ssh 기본 후보 중 `exists`가 참인 첫 파일을 쓴다. ssh는 설정에 키가 없을 때
/// 기본 후보 목록을 출력하므로, `baseline`(BASELINE_PROBE_HOST의 결과)에 있는 항목을 기본 후보로 본다.
pub fn host_defaults(
    dump: &SshDump,
    baseline: &SshDump,
    exists: impl Fn(&str) -> bool,
) -> HostDefaults {
    let jump = dump
        .proxyjump
        .as_deref()
        .filter(|p| !p.eq_ignore_ascii_case("none"))
        .map(|p| {
            p.split(',')
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let explicit = dump
        .identity_files
        .iter()
        .find(|f| !baseline.identity_files.contains(f));
    let identity_file = explicit
        .or_else(|| dump.identity_files.iter().find(|f| exists(f)))
        .cloned();
    HostDefaults {
        user: dump.user.clone().unwrap_or_default(),
        port: dump.port.unwrap_or(22),
        identity_file,
        jump,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstHop {
    Host(String),
    Unknown,
}

pub fn first_hop(jump: &[String], dump: &SshDump) -> FirstHop {
    if let Some(first) = jump.first() {
        return FirstHop::Host(first.clone());
    }
    if dump
        .proxycommand
        .as_deref()
        .is_some_and(|c| !c.eq_ignore_ascii_case("none"))
    {
        return FirstHop::Unknown;
    }
    let proxy_first = dump
        .proxyjump
        .as_deref()
        .filter(|p| !p.eq_ignore_ascii_case("none"))
        .and_then(|p| p.split(',').next())
        .map(str::trim)
        .filter(|p| !p.is_empty());
    if let Some(first) = proxy_first {
        return FirstHop::Host(first.into());
    }
    match dump.hostname.as_deref().filter(|h| !h.is_empty()) {
        Some(h) => FirstHop::Host(h.into()),
        None => FirstHop::Unknown,
    }
}
