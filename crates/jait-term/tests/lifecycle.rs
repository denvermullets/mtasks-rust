//! Busy detection, working directory, title, exit and close-everything on the engine
//! (ported from the app's `src/terminal/tests/lifecycle.rs`).
mod common;
use common::*;
use std::time::{Duration, Instant};

fn wait_busy(r: &Rig, want: bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while r.engine.busy() != want {
        assert!(Instant::now() < deadline, "busy never became {want}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_shell_at_its_prompt_is_not_busy() {
    let r = Rig::spawn(sh_config("t1"));
    r.wait_for("a prompt", |f| f.lines().iter().any(|l| l.contains('$')));
    assert!(!r.engine.busy());
    r.finish();
}

#[test]
fn a_foreground_program_makes_the_terminal_busy_until_it_ends() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("sleep 100");
    wait_busy(&r, true);
    // Ctrl+C reaches the program and the shell is back in front.
    r.send_key(ctrl_c());
    wait_busy(&r, false);
    r.finish();
}

#[test]
fn an_exited_terminal_is_not_busy() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("exit");
    r.wait_for("exit", |f| f.exited);
    assert!(!r.engine.busy());
    r.finish();
}

fn pwd_of(cwd: Option<std::path::PathBuf>) -> String {
    let mut cfg = sh_config("t1");
    cfg.cwd = cwd;
    let r = Rig::spawn(cfg);
    r.type_line("echo cwd=$(pwd -P)=end");
    let f = r.wait_for("the pwd line", |f| {
        f.lines().iter().any(|l| l.starts_with("cwd=") && l.ends_with("=end"))
    });
    let line = f.lines().into_iter().find(|l| l.starts_with("cwd=") && l.ends_with("=end")).unwrap();
    r.finish();
    line["cwd=".len()..line.len() - "=end".len()].to_string()
}

fn home() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).canonicalize().unwrap()
}

#[test]
fn a_shell_starts_in_the_given_directory() {
    let dir = std::env::temp_dir().join(format!("mtasks-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let want = dir.canonicalize().unwrap();
    assert_eq!(pwd_of(Some(dir.clone())), want.to_string_lossy());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_directory_falls_back_to_home_and_the_shell_still_starts() {
    let gone = std::env::temp_dir().join(format!("mtasks-gone-{}", std::process::id()));
    assert!(!gone.exists());
    assert_eq!(pwd_of(Some(gone)), home().to_string_lossy());
    assert_eq!(pwd_of(None), home().to_string_lossy());
}

/// The app half of the original (the roster name staying "Terminal 1") lives above
/// the engine; here only the frame's title is checked.
#[test]
fn a_program_setting_its_title_shows_in_the_frame_title() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line(r"printf '\033]0;vim: notes\007'");
    let f = r.wait_for("the title", |f| f.title == "vim: notes");
    assert_eq!(f.title, "vim: notes");
    r.finish();
}

fn spawn_idle(team: &str) -> Rig {
    let r = Rig::spawn(sh_config(team));
    r.wait_for("a prompt", |f| f.lines().iter().any(|l| l.contains('$')));
    r
}

#[test]
fn a_busy_hidden_terminal_still_reports_busy() {
    let a = spawn_idle("team-a");
    let b = spawn_idle("team-b");
    assert!(!a.engine.busy() && !b.engine.busy());
    b.set_visible(false);
    b.type_line("sleep 100");
    wait_busy(&b, true);
    assert!(!a.engine.busy());
    a.finish();
    b.finish();
}

#[test]
fn closing_everything_is_prompt_when_the_shells_exit_quickly() {
    let rigs: Vec<Rig> = (0..6).map(|n| spawn_idle(&format!("team-{}", n % 3))).collect();
    let pids: Vec<u32> = rigs.iter().map(Rig::pid).collect();
    let started = Instant::now();
    let closings: Vec<Closing> = rigs.into_iter().map(Rig::close).collect();
    assert_eq!(closings.len(), 6);
    let reports = wait_all(closings, Duration::from_secs(8));
    // Well under the 2 second SIGKILL grace.
    assert!(started.elapsed() < Duration::from_millis(1500), "took {:?}", started.elapsed());
    assert_eq!(reports.len(), 6);
    assert!(reports.iter().all(|r| r.reaped && !r.escalated_to_sigkill && r.threads_exited == 3));
    assert!(pids.iter().all(|&p| !process_exists(p)));
}

#[test]
fn a_panicked_owner_does_not_hold_up_closing_everything() {
    let doomed = spawn_idle("t1");
    let ok = spawn_idle("t1");
    let (doomed_pid, ok_pid) = (doomed.pid(), ok.pid());
    doomed.crash_owner();
    doomed.wait_for("dead", |f| f.dead);
    let started = Instant::now();
    let reports = wait_all(vec![doomed.close(), ok.close()], Duration::from_secs(8));
    assert!(started.elapsed() < Duration::from_millis(1500), "took {:?}", started.elapsed());
    assert_eq!(reports.len(), 2);
    assert!(!process_exists(doomed_pid) && !process_exists(ok_pid));
}

#[test]
fn waiting_gives_up_at_the_limit_instead_of_hanging() {
    // Ignores SIGHUP, so the close takes the full 2 second grace.
    let mut cfg = sh_config("t1");
    cfg.program = Some(("/bin/sh".into(), vec!["-c".into(), "trap '' HUP; echo up; while :; do sleep 1; done".into()]));
    let r = Rig::spawn(cfg);
    r.wait_for("up", |f| f.contains_line("up"));
    let started = Instant::now();
    let reports = wait_all(vec![r.close()], Duration::from_millis(300));
    assert!(started.elapsed() < Duration::from_millis(1500));
    assert!(reports.is_empty(), "not finished yet, so no report");
}
