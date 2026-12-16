use std::ffi::CString;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ssh_jumper_core::launch::helper_socket_path;
use ssh_jumper_helper::pf::PfctlBackend;
use ssh_jumper_helper::resolver::ResolverDir;
use ssh_jumper_helper::{PfBackend, Session, run};

const ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn parse_args() -> Result<u32, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, value] if flag == "--uid" => value
            .parse::<u32>()
            .map_err(|_| format!("--uid 값이 숫자가 아닙니다: {value}")),
        _ => Err("사용법: ssh-jumper-helper --uid <숫자>".to_string()),
    }
}

fn install_signal_handlers() -> Result<(), String> {
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: sigaction을 0으로 초기화한 뒤 핸들러와 빈 마스크만 채운다. 핸들러는 원자 변수만 쓴다.
        // SA_RESTART를 쓰지 않아 블로킹 호출이 시그널로 깨어난다.
        let rc = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(sig, &action, std::ptr::null_mut())
        };
        if rc != 0 {
            return Err(format!(
                "시그널 {sig} 핸들러 등록 실패: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

/// 같은 경로의 남은 소켓 파일은 지우고 다시 만든다. 소켓이 아닌 파일은 지우지 않는다.
fn bind_socket(path: &str, uid: u32) -> Result<UnixListener, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path)
            .map_err(|e| format!("기존 소켓 {path}를 지우지 못했습니다: {e}"))?,
        Ok(_) => return Err(format!("{path}가 이미 있고 소켓이 아닙니다")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{path}를 확인하지 못했습니다: {e}")),
    }
    // 소켓이 만들어지는 순간부터 다른 사용자가 접근하지 못하도록 umask를 먼저 좁힌다.
    // SAFETY: umask는 항상 성공한다.
    let old = unsafe { libc::umask(0o177) };
    let bound = UnixListener::bind(path);
    // SAFETY: 위와 같다.
    unsafe { libc::umask(old) };
    let listener = bound.map_err(|e| format!("{path} 바인드 실패: {e}"))?;
    let c_path = CString::new(path).map_err(|e| e.to_string())?;
    // SAFETY: c_path는 NUL로 끝나는 유효한 문자열이다. gid는 바꾸지 않는다(-1).
    if unsafe { libc::chown(c_path.as_ptr(), uid, u32::MAX) } != 0 {
        return Err(format!(
            "{path} 소유자 변경 실패: {}",
            std::io::Error::last_os_error()
        ));
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{path} 모드 변경 실패: {e}"))?;
    Ok(listener)
}

fn real_main() -> Result<(), String> {
    let uid = parse_args()?;
    // SAFETY: geteuid는 항상 성공한다.
    if unsafe { libc::geteuid() } != 0 {
        return Err("root 권한으로 실행해야 합니다".to_string());
    }
    install_signal_handlers()?;
    let mut backend = PfctlBackend::open().map_err(|e| e.ko)?;
    backend.flush().map_err(|e| e.ko)?;
    let path = helper_socket_path(uid);
    let listener = bind_socket(&path, uid)?;
    let mut session = Session::new(backend, ResolverDir::system());
    // 이전 실행이 크래시로 남긴 파일은 DNS를 막으므로 치우되, 실패해도 헬퍼는 계속 쓸 수 있다.
    if let Err(e) = session.remove_stale_resolvers() {
        eprintln!("ssh-jumper-helper: 남은 resolver 파일을 지우지 못했습니다: {}", e.ko);
    }
    let result = run(&listener, uid, &mut session, &STOP, ACCEPT_TIMEOUT);
    let removed = std::fs::remove_file(&path);
    result.map_err(|e| e.to_string())?;
    removed.map_err(|e| format!("소켓 파일 {path} 삭제 실패: {e}"))
}

fn main() -> ExitCode {
    match real_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("ssh-jumper-helper: {message}");
            ExitCode::FAILURE
        }
    }
}
