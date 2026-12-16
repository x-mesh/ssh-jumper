use std::fs;

use ssh_jumper_lib::logfile::{AppLog, KEEP};
use ssh_jumper_core::logbuf::Level;

#[test]
fn each_start_keeps_the_previous_runs() {
    let dir = std::env::temp_dir().join(format!("sj-logrot-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let path = dir.join("app.log");
    for run in 1..=KEEP + 2 {
        let log = AppLog::open(&path);
        log.push(Level::Info, "test", &format!("run {run}"));
    }
    let read = |p: &std::path::Path| fs::read_to_string(p).unwrap();
    let last = KEEP + 2;
    assert!(read(&path).contains(&format!("run {last}")));
    for n in 1..=KEEP {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{n}"));
        assert!(read(name.as_ref()).contains(&format!("run {}", last - n)), "{n}번째 이전 로그");
    }
    let mut extra = path.as_os_str().to_owned();
    extra.push(format!(".{}", KEEP + 1));
    assert!(!std::path::Path::new(&extra).exists(), "{KEEP}개보다 많이 남기지 않습니다");
    let _ = fs::remove_dir_all(&dir);
}
