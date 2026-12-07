//! The engine against real shells, through `Engine::spawn` / `send` / `frame` / `shutdown`
//! (ported from the app's `src/terminal/tests.rs`). No window, no database.
mod common;
use common::*;
use jait_term::engine::seam;
use std::time::{Duration, Instant};

#[test]
fn a_command_typed_with_send_key_shows_its_output_in_a_frame() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("echo $((1234*5))");
    let f = r.wait_for("6170", |f| f.contains_line("6170"));
    assert_eq!(f.cols, 200);
    assert_eq!(f.rows.len(), 40);
    assert!(!f.exited);
    r.finish();
}

#[test]
fn the_shell_sees_the_terminal_environment() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("echo env=$TERM/$COLORTERM");
    r.wait_for("env line", |f| f.contains_line("env=xterm-256color/truecolor"));
    // The PTY is in UTF-8 mode so the line editor erases whole characters.
    r.type_line("stty -a | tr ' ' '\\n' | grep -c '^iutf8'");
    r.wait_for("iutf8 count of 1", |f| f.contains_line("1"));
    r.finish();
}

#[test]
fn an_exiting_shell_is_reported_and_keeps_its_last_screen() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("echo bye$((40+2))");
    r.wait_for("bye42", |f| f.contains_line("bye42"));
    r.type_line("exit");
    let f = r.wait_for("exited frame", |f| f.exited);
    assert!(f.contains_line("bye42"));
    assert!(r.engine.exited());
    r.finish();
}

#[test]
fn a_panic_on_an_owner_thread_marks_only_that_terminal_dead() {
    let doomed = Rig::spawn(sh_config("t1"));
    let healthy = Rig::spawn(sh_config("t1"));
    doomed.crash_owner();
    let f = doomed.wait_for("dead frame", |f| f.dead);
    assert!(f.exited);
    // The test process and the other Terminal are fine.
    healthy.type_line("echo alive$((20+1))");
    healthy.wait_for("alive21", |f| f.contains_line("alive21"));
    assert!(!healthy.frame().dead);
    doomed.finish();
    healthy.finish();
}

#[test]
fn one_wake_is_pending_until_the_app_takes_it() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("echo first$((1+1))");
    r.wait_for("first2", |f| f.contains_line("first2"));
    assert_eq!(r.wakes(), 1, "frames after the first must not wake again");
    r.ack_wake();
    r.type_line("echo second$((2+2))");
    r.wait_for("second4", |f| f.contains_line("second4"));
    assert_eq!(r.wakes(), 2);
    r.finish();
}

#[test]
fn a_hidden_terminal_builds_no_frames_until_shown() {
    let r = Rig::spawn(sh_config("t1"));
    r.wait_for_prompt();
    r.set_visible(false);
    std::thread::sleep(Duration::from_millis(200));
    r.ack_wake();
    let before = r.wakes();
    r.type_line("echo hidden$((3+4))");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(r.wakes(), before, "a hidden Terminal must not wake the UI");
    assert!(!r.frame().contains_line("hidden7"));
    // Showing it builds a full frame at once, including what arrived while hidden.
    r.set_visible(true);
    r.wait_for("hidden7", |f| f.contains_line("hidden7"));
    r.finish();
}

#[test]
fn closing_a_normal_shell_reaps_it_and_ends_all_three_threads() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("echo up$((5+6))");
    r.wait_for("up11", |f| f.contains_line("up11"));
    let pid = r.pid();
    assert!(process_exists(pid));

    let started = Instant::now();
    let report = r.finish();

    assert!(started.elapsed() < Duration::from_millis(1500), "a shell that obeys SIGHUP closes at once");
    assert!(!report.escalated_to_sigkill);
    assert_eq!(report.threads_exited, 3);
    assert!(!process_exists(pid), "the child must be reaped, not left as a zombie");
}

#[test]
fn a_program_ignoring_sighup_is_killed_after_two_seconds() {
    let mut config = sh_config("t1");
    config.program = Some((
        "/bin/sh".into(),
        vec!["-c".into(), "trap '' HUP; echo ready$((6*7)); sleep 100".into()],
    ));
    let r = Rig::spawn(config);
    r.wait_for("ready42", |f| f.contains_line("ready42"));
    let pid = r.pid();

    let started = Instant::now();
    let closing = r.close();
    std::thread::sleep(Duration::from_millis(1000));
    assert!(!closing.is_done(), "SIGHUP is ignored, so close must still be waiting");
    let report = closing.wait();
    let took = started.elapsed();

    assert!(took >= Duration::from_millis(1900), "killed too early: {took:?}");
    assert!(took < Duration::from_secs(5), "took too long: {took:?}");
    assert!(report.escalated_to_sigkill);
    assert_eq!(report.threads_exited, 3);
    assert!(!process_exists(pid));
    assert!(!group_exists(pid), "the whole process group must be gone, sleep included");
}

#[test]
fn closing_an_exited_terminal_works() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("exit");
    r.wait_for("exit", |f| f.exited);
    let pid = r.pid();
    let report = r.finish();
    assert!(!report.escalated_to_sigkill);
    assert_eq!(report.threads_exited, 3);
    assert!(!process_exists(pid));
}

#[test]
fn closing_a_dead_terminal_works() {
    let r = Rig::spawn(sh_config("t1"));
    r.crash_owner();
    r.wait_for("dead", |f| f.dead);
    let pid = r.pid();
    let report = r.finish();
    assert_eq!(report.threads_exited, 3);
    assert!(!process_exists(pid));
}

/// A shell that ignores SIGHUP and writes after the owner died. macOS holds a process in
/// exit until the PTY's output queue drains into the master, so a close that stops
/// reading the master hangs in `wait`, even after SIGKILL.
#[test]
fn closing_after_the_owner_died_still_drains_the_pty() {
    let mut cfg = sh_config("t1");
    cfg.program = Some((
        "/bin/sh".into(),
        vec!["-c".into(), "trap '' HUP TERM; printf a; sleep 0.5; printf b; sleep 0.5; printf c; sleep 30".into()],
    ));
    let r = Rig::spawn(cfg);
    r.crash_owner();
    r.wait_for("dead", |f| f.dead);
    // The first byte after the crash makes the reader stop; later bytes sit unread.
    std::thread::sleep(Duration::from_millis(1800));
    let pid = r.pid();
    let closing = r.close();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !closing.is_done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(closing.is_done(), "close hung with unread PTY output");
    let report = closing.wait();
    assert!(report.escalated_to_sigkill);
    assert!(report.reaped);
    assert_eq!(report.threads_exited, 3);
    assert!(!process_exists(pid));
}

/// Process-wide counts straight from the OS, so nothing the engine does can hide a leak.
struct OsCounts {
    threads: i32,
    fds: i32,
    children: i32,
}

fn os_counts() -> OsCounts {
    let pid = std::process::id() as libc::pid_t;
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let got = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, (&mut info as *mut libc::proc_taskinfo).cast(), size)
    };
    assert_eq!(got, size, "proc_pidinfo(TASKINFO) failed");
    // Each proc_fdinfo is 8 bytes. A null buffer only estimates (with headroom), so list for real.
    let mut fdbuf = vec![0u8; 8 * 16384];
    let fd_bytes = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fdbuf.as_mut_ptr().cast(), fdbuf.len() as libc::c_int)
    };
    let mut kids = vec![0 as libc::pid_t; 4096];
    // Returns the number of child pids, not bytes.
    let kid_count = unsafe { libc::proc_listchildpids(pid, kids.as_mut_ptr().cast(), (kids.len() * 4) as libc::c_int) };
    OsCounts { threads: info.pti_threadnum, fds: fd_bytes / 8, children: kid_count.max(0) }
}

/// Runs in its own process (see `fifty_spawns_and_closes_leave_nothing_behind`), where nothing
/// else is spawning threads or opening files, so the OS counts mean something.
#[test]
#[ignore = "run by fifty_spawns_and_closes_leave_nothing_behind in a fresh process"]
fn leak_probe() {
    // Warm up so one-time process state (allocator threads, lazy statics) isn't counted.
    let warm = Rig::spawn(sh_config("warm"));
    warm.type_line("echo warm$((1+1))");
    warm.wait_for("warm2", |f| f.contains_line("warm2"));
    warm.finish();
    std::thread::sleep(Duration::from_millis(200));

    let start = os_counts();
    let rigs: Vec<_> = (0..50).map(|_| Rig::spawn(sh_config("leak"))).collect();
    for (n, r) in rigs.iter().enumerate() {
        let want = format!("n{}", 1000 + n);
        r.type_line(&format!("echo n$((1000+{n}))"));
        r.wait_for(&want, |f| f.contains_line(&want));
    }
    let busy = os_counts();
    assert!(busy.children >= start.children + 50, "50 real shells should be running, saw {}", busy.children);
    assert!(busy.threads >= start.threads + 150, "three threads each");

    let closings: Vec<_> = rigs.into_iter().map(Rig::close).collect();
    for c in closings {
        let report = c.wait();
        assert_eq!(report.threads_exited, 3);
        assert!(!report.escalated_to_sigkill);
    }

    // Thread exit is final once joined, but the OS may take a moment to reflect it.
    let deadline = Instant::now() + Duration::from_secs(5);
    let end = loop {
        let now = os_counts();
        if (now.threads, now.fds, now.children) == (start.threads, start.fds, start.children)
            || Instant::now() > deadline
        {
            break now;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(end.threads, start.threads, "threads leaked");
    assert_eq!(end.children, start.children, "child processes leaked");
    assert_eq!(end.fds, start.fds, "file descriptors leaked");
}

#[test]
fn fifty_spawns_and_closes_leave_nothing_behind() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["leak_probe", "--exact", "--ignored", "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Only the engine area (`engine.rs` and `engine/`) may name the engine crates, so an unstable API stays in one place.
#[test]
fn only_the_engine_file_touches_the_engine_crates() {
    fn scan(dir: &std::path::Path, hits: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, hits);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                // Split so this test file doesn't match itself.
                let needles = [["libghostty", "_vt"].concat(), ["portable", "_pty"].concat()];
                if needles.iter().any(|n| text.contains(n.as_str())) {
                    hits.push(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    let mut hits = vec![];
    // This crate's own sources, and the app's (which must not name the engine crates at all).
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    scan(&here.join("src"), &mut hits);
    scan(&here.join("../../src"), &mut hits);
    assert!(!hits.is_empty(), "the scan found nothing");
    let outside: Vec<_> = hits
        .iter()
        .filter(|h| !h.ends_with("jait-term/src/engine.rs") && !h.contains("jait-term/src/engine/"))
        .collect();
    assert!(outside.is_empty(), "files outside the engine area naming the engine crates: {outside:?}");
}

/// A shell that asks `CSI ?996n`, then prints the 9-byte reply as plain characters.
fn scheme_query_config(light: bool) -> jait_term::SpawnConfig {
    let mut cfg = sh_config("t1");
    cfg.theme.light = light;
    let script = "stty -echo -icanon; printf '\\033[?996n'; \
                  r=$(dd bs=1 count=9 2>/dev/null | od -An -c | tr -d ' '); echo \"reply=$r\"";
    cfg.program = Some(("/bin/sh".into(), vec!["-c".into(), script.into()]));
    cfg
}

#[test]
fn csi_996n_gets_the_dark_reply_under_a_dark_theme() {
    let r = Rig::spawn(scheme_query_config(false));
    r.wait_for("dark reply", |f| f.contains_line("reply=033[?997;1n"));
    r.finish();
}

#[test]
fn csi_996n_gets_the_light_reply_under_a_light_theme() {
    let r = Rig::spawn(scheme_query_config(true));
    r.wait_for("light reply", |f| f.contains_line("reply=033[?997;2n"));
    r.finish();
}

#[test]
fn mode_2031_pushes_a_report_when_the_theme_changes() {
    // The program enables 2031 and waits for 9 bytes it never asked for.
    let mut cfg = sh_config("t1");
    let script = "stty -echo -icanon; printf '\\033[?2031h'; printf 'ready\\n'; \
                  r=$(dd bs=1 count=9 2>/dev/null | od -An -c | tr -d ' '); echo \"push=$r\"";
    cfg.program = Some(("/bin/sh".into(), vec!["-c".into(), script.into()]));
    let r = Rig::spawn(cfg);
    r.wait_for("ready", |f| f.contains_line("ready"));
    let mut light = theme();
    light.light = true;
    r.set_theme(light);
    r.wait_for("pushed light report", |f| f.contains_line("push=033[?997;2n"));
    r.finish();
}

#[test]
fn a_cursor_only_move_publishes_a_frame_with_the_new_cursor() {
    let mut cfg = sh_config("t1");
    // Write a line, then (later) move only the cursor: no cell changes.
    cfg.program = Some((
        "/bin/sh".into(),
        vec!["-c".into(), "printf 'abcdefghij'; sleep 0.5; printf '\\033[5D'; sleep 5".into()],
    ));
    let r = Rig::spawn(cfg);
    r.wait_for("cursor after the text", |f| {
        f.contains_line("abcdefghij") && f.cursor.as_ref().is_some_and(|c| c.x == 10)
    });
    r.wait_for_secs(3, "cursor moved back to column 5", |f| f.cursor.as_ref().is_some_and(|c| c.x == 5));
    r.finish();
}

#[test]
fn a_failure_after_the_shell_starts_with_unread_output_still_reaps_it() {
    // macOS holds an exiting process until its PTY output drains, so a guard
    // that only waits would hang here: nothing reads the master yet.
    let mut config = sh_config("t1");
    config.program = Some((
        "/bin/sh".into(),
        vec!["-c".into(), "head -c 300000 /dev/zero | tr '\\0' x; sleep 100".into()],
    ));
    seam::FAIL_AFTER_START.with(|f| f.set(true));
    seam::DELAY_AFTER_START_MS.with(|d| d.set(500));
    let started = Instant::now();
    let result = Rig::try_spawn(config);
    seam::FAIL_AFTER_START.with(|f| f.set(false));
    seam::DELAY_AFTER_START_MS.with(|d| d.set(0));
    assert!(result.is_err());
    let pid = seam::LAST_PID.with(|p| p.get()) as libc::pid_t;
    assert!(pid > 0, "the shell did start");
    assert!(started.elapsed() < Duration::from_secs(8), "the failed spawn returned");
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "the shell is gone");
}

#[test]
fn a_failure_after_the_shell_starts_kills_and_reaps_it() {
    seam::FAIL_AFTER_START.with(|f| f.set(true));
    let result = Rig::try_spawn(sh_config("t1"));
    seam::FAIL_AFTER_START.with(|f| f.set(false));
    assert!(result.is_err());
    let pid = seam::LAST_PID.with(|p| p.get()) as libc::pid_t;
    assert!(pid > 0, "the shell did start");
    // Reaped, not just signalled: a zombie would still answer signal 0.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "the shell is gone");
}
