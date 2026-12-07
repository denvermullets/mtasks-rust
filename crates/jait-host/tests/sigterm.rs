//! A launchd stop (SIGTERM) is a clean exit: the Host shuts down like on Ctrl-C,
//! so the next start marks no crash (ADR 0008, JRST-844).

use std::process::Command;
use std::time::{Duration, Instant};

use jait_host::store::{self, runs, DataDir};

#[test]
fn sigterm_is_a_clean_exit_that_clears_the_open_set() {
    let base = std::env::temp_dir().join(format!("jh-sigterm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // `DataDir::resolve()` reads this: the Host uses `<base>/host`.
    let dir = DataDir::at(base.join("host"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_jait-host"))
        .env("MTASKS_TEST_DATA_DIR", &base)
        .spawn()
        .unwrap();
    let up = Instant::now();
    while !dir.socket_path().exists() {
        assert!(up.elapsed() < Duration::from_secs(10), "Host never came up");
        std::thread::sleep(Duration::from_millis(20));
    }
    let conn = store::open(&dir).unwrap();
    runs::mark_open(&conn, &["a"]).unwrap();
    assert_eq!(runs::open(&conn).unwrap().len(), 1);

    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let status = child.wait().unwrap();
    assert!(status.success(), "SIGTERM should be a clean exit, got {status:?}");
    assert!(runs::open(&conn).unwrap().is_empty(), "shutdown clears the open set");
    let _ = std::fs::remove_dir_all(&base);
}
