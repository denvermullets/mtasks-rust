//! A PTY takes the size of the pane showing it (JRST-373), ported from the app's
//! `src/terminal/tests/resize.rs`. The drag-hold tests (JRST-593) hold sizes in
//! `Terminals`, so they stay in the app.
mod common;
use common::*;
use std::time::Duration;

#[test]
fn stty_size_reports_the_size_the_pane_asked_for() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("stty size");
    r.wait_for("the spawn size", |f| f.contains_line("40 200"));
    r.resize(100, 30);
    r.type_line("stty size");
    let f = r.wait_for("the new size", |f| f.contains_line("30 100"));
    assert_eq!((f.cols, f.rows.len()), (100, 30), "the grid follows the PTY");
    r.finish();
}

#[test]
fn the_shell_reflows_to_the_new_width() {
    let r = Rig::spawn(sh_config("t1"));
    r.resize(20, 10);
    r.type_line("echo aaaaaaaaaabbbbbbbbbbcccccccccc");
    let f = r.wait_for("a wrapped line", |f| f.lines().iter().any(|l| l == "cccccccccc"));
    assert!(f.lines().iter().all(|l| l.chars().count() <= 20));
    r.finish();
}

#[test]
fn resizing_during_a_flood_leaves_the_terminal_working() {
    let r = Rig::spawn(sh_config("t1"));
    // Small on purpose: a debug build parses about 1,300 lines a second.
    r.type_line("seq 1 2000");
    for i in 0..30u16 {
        let (cols, rows) = if i % 2 == 0 { (60 + i, 20) } else { (90, 15 + i % 7) };
        r.resize(cols, rows);
        std::thread::sleep(Duration::from_millis(5));
    }
    r.resize(120, 30);
    r.type_line("echo after$((6*7))");
    let f = r.wait_for("output after the flood", |f| f.contains_line("after42"));
    assert!(!f.dead && !f.exited);
    assert_eq!((f.cols, f.rows.len()), (120, 30));
    r.finish();
}

#[test]
fn several_resizes_in_a_row_leave_the_final_size() {
    let r = Rig::spawn(sh_config("t1"));
    for i in 0..5u16 {
        r.resize(100 + i, 30);
    }
    r.type_line("stty size");
    r.wait_for("the final size", |f| f.contains_line("30 104"));
    r.finish();
}
