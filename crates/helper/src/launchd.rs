//! launchd 소켓 활성화로 넘겨받는 리스닝 소켓.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixListener;

unsafe extern "C" {
    fn launch_activate_socket(
        name: *const libc::c_char,
        fds: *mut *mut libc::c_int,
        cnt: *mut usize,
    ) -> libc::c_int;
}

pub fn activate_listener(name: &str) -> Result<UnixListener, String> {
    let c_name = CString::new(name).map_err(|e| format!("소켓 이름이 올바르지 않습니다: {e}"))?;
    let mut raw: *mut libc::c_int = std::ptr::null_mut();
    let mut count: usize = 0;
    // SAFETY: c_name은 NUL로 끝나는 문자열이고 raw, count는 유효한 출력 포인터다.
    let rc = unsafe { launch_activate_socket(c_name.as_ptr(), &mut raw, &mut count) };
    if rc != 0 {
        let hint = if rc == libc::ESRCH {
            " (launchd가 띄운 경우에만 동작합니다)"
        } else {
            ""
        };
        return Err(format!(
            "launchd 소켓 {name}을(를) 받지 못했습니다: {}{hint}",
            io::Error::from_raw_os_error(rc)
        ));
    }
    let fds = if raw.is_null() {
        Vec::new()
    } else {
        // SAFETY: 성공했으므로 raw는 count개의 fd가 든 배열이다.
        unsafe { std::slice::from_raw_parts(raw, count) }.to_vec()
    };
    // SAFETY: 배열은 launchd가 malloc으로 할당해 호출자에게 넘긴 것이고 여기서 한 번만 해제한다. null도 허용된다.
    unsafe { libc::free(raw.cast()) };
    let &[fd] = fds.as_slice() else {
        for fd in &fds {
            // SAFETY: 넘겨받은 fd는 이 함수가 소유하며 아직 아무것도 감싸지 않았다.
            unsafe { libc::close(*fd) };
        }
        return Err(format!(
            "launchd 소켓 {name}은(는) 1개여야 하는데 {}개입니다",
            fds.len()
        ));
    };
    // SAFETY: fd는 launchd가 넘긴 열린 리스닝 소켓이고 소유권은 UnixListener로만 옮겨진다.
    let listener = unsafe { UnixListener::from_raw_fd(fd) };
    // std의 bind와 달리 넘겨받은 fd는 close-on-exec가 보장되지 않아, pfctl이 상속하지 않게 한다.
    // SAFETY: listener가 살아 있는 동안 그 fd의 플래그만 바꾼다.
    if unsafe { libc::fcntl(listener.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(format!(
            "launchd 소켓 {name}에 close-on-exec를 설정하지 못했습니다: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(listener)
}
