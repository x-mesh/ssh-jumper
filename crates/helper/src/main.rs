use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ssh_jumper_core::daemon::SOCKET_NAME;
use ssh_jumper_helper::launchd::activate_listener;
use ssh_jumper_helper::pf::PfctlBackend;
use ssh_jumper_helper::resolver::ResolverDir;
use ssh_jumper_helper::{PfBackend, Session, parse_args, run};

const ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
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

fn real_main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let uid = parse_args(&args)?;
    // SAFETY: geteuid는 항상 성공한다.
    if unsafe { libc::geteuid() } != 0 {
        return Err("root 권한으로 실행해야 합니다".to_string());
    }
    install_signal_handlers()?;
    let listener = activate_listener(SOCKET_NAME)?;
    let mut backend = PfctlBackend::open().map_err(|e| e.ko)?;
    backend.flush().map_err(|e| e.ko)?;
    let mut session = Session::new(backend, ResolverDir::system());
    // 이전 실행이 크래시로 남긴 파일은 DNS를 막으므로 치우되, 실패해도 헬퍼는 계속 쓸 수 있다.
    if let Err(e) = session.remove_stale_resolvers() {
        eprintln!("ssh-jumper-helper: 남은 resolver 파일을 지우지 못했습니다: {}", e.ko);
    }
    run(&listener, uid, &mut session, &STOP, ACCEPT_TIMEOUT).map_err(|e| e.to_string())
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
