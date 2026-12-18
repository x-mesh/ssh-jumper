//! 실제 pf 백엔드. 외부 프로그램은 `/sbin/pfctl` 하나뿐이고, 인자는 `pf_rules`의 고정 값과
//! 숫자 토큰으로만 만든다. 요청에서 받은 문자열은 인자나 환경 변수에 들어가지 않는다.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::process::{Command, Output, Stdio};

use ssh_jumper_core::i18n::L10n;
use ssh_jumper_core::natlook::{DIOCNATLOOK, PfiocNatlook};
use ssh_jumper_core::pf_rules::{self, PfShow};

use crate::PfBackend;

const PFCTL: &str = "/sbin/pfctl";
const PF_DEVICE: &str = "/dev/pf";

pub struct PfctlBackend {
    dev: File,
}

impl PfctlBackend {
    pub fn open() -> Result<Self, L10n> {
        let dev = OpenOptions::new()
            .read(true)
            .write(true)
            .open(PF_DEVICE)
            .map_err(|e| {
                L10n::new(
                    format!("{PF_DEVICE}를 열지 못했습니다: {e}"),
                    format!("Could not open {PF_DEVICE}: {e}"),
                )
            })?;
        Ok(Self { dev })
    }
}

fn pfctl(args: &[String], stdin: Option<&str>) -> Result<Output, L10n> {
    let mut child = Command::new(PFCTL)
        .args(args)
        .env_clear()
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            L10n::new(
                format!("{PFCTL} 실행 실패: {e}"),
                format!("Could not run {PFCTL}: {e}"),
            )
        })?;
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().expect("stdin을 piped로 열었다");
        pipe.write_all(text.as_bytes())
            .map_err(|e| {
                L10n::new(
                    format!("{PFCTL} 표준 입력 쓰기 실패: {e}"),
                    format!("Could not write to the standard input of {PFCTL}: {e}"),
                )
            })?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| {
            L10n::new(
                format!("{PFCTL} 대기 실패: {e}"),
                format!("Failed while waiting for {PFCTL}: {e}"),
            )
        })?;
    if output.status.success() {
        Ok(output)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        Err(L10n::new(
            format!("{PFCTL} 종료 코드 {}: {stderr}", output.status),
            format!("{PFCTL} exited with {}: {stderr}", output.status),
        ))
    }
}

impl PfBackend for PfctlBackend {
    fn load_rules(&mut self, text: &str) -> Result<(), L10n> {
        pfctl(&pf_rules::load_args(), Some(text)).map(drop)
    }

    fn flush(&mut self) -> Result<(), L10n> {
        pfctl(&pf_rules::flush_args(), None).map(drop)
    }

    fn enable(&mut self) -> Result<u64, L10n> {
        let output = pfctl(&pf_rules::enable_args(), None)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        pf_rules::parse_token(&stderr)
            .ok_or_else(|| {
            L10n::new(
                "pfctl -E 출력에서 토큰을 찾지 못했습니다",
                "Could not find the token in the pfctl -E output",
            )
        })
    }

    fn release(&mut self, token: u64) -> Result<(), L10n> {
        pfctl(&pf_rules::release_args(token), None).map(drop)
    }

    fn lo_skip(&mut self) -> Result<bool, L10n> {
        let output = pfctl(&pf_rules::lo_check_args(), None)?;
        Ok(pf_rules::lo_is_skipped(&String::from_utf8_lossy(
            &output.stdout,
        )))
    }

    fn show(&mut self, what: PfShow) -> Result<String, L10n> {
        let output = pfctl(&pf_rules::show_args(what), None)?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn natlook(&mut self, query: &PfiocNatlook) -> Result<PfiocNatlook, L10n> {
        let mut nl = *query;
        // SAFETY: fd는 열려 있는 /dev/pf이고 nl은 DIOCNATLOOK이 요구하는 84바이트 repr(C) 구조체다.
        let rc = unsafe {
            libc::ioctl(
                self.dev.as_raw_fd(),
                DIOCNATLOOK as libc::c_ulong,
                &mut nl as *mut PfiocNatlook,
            )
        };
        if rc == 0 {
            Ok(nl)
        } else {
            let os_error = std::io::Error::last_os_error();
            Err(L10n::new(
                format!("DIOCNATLOOK 실패: {os_error}"),
                format!("DIOCNATLOOK failed: {os_error}"),
            ))
        }
    }
}
