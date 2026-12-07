//! Hidden Terminals keep parsing, build no frames and send no output wakes
//! (JRST-374), on the engine (ported from the app's `src/terminal/tests/hidden.rs`).
//! Floods are small: a debug build parses about 1,300 lines a second.
mod common;
use common::*;
use std::time::{Duration, Instant};

fn hide_at_a_prompt(r: &Rig) {
    r.wait_for_prompt();
    r.set_visible(false);
    std::thread::sleep(Duration::from_millis(300));
    r.ack_wake();
}

#[test]
fn a_flooding_hidden_terminal_produces_no_wakes() {
    let r = Rig::spawn(sh_config("t1"));
    hide_at_a_prompt(&r);
    let before = r.wakes();
    r.type_line("seq 1 2000");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(r.wakes(), before, "a hidden flood must not wake the UI");
    assert!(!r.frame().contains_line("2000"), "and must not build frames");
    r.finish();
}

#[test]
fn becoming_visible_gives_a_full_correct_frame_at_once() {
    let r = Rig::spawn(sh_config("t1"));
    hide_at_a_prompt(&r);
    r.type_line("seq 1 2000");
    r.type_line("echo done$((6*7))");
    // Parsing is never throttled: give the hidden Terminal time to finish.
    std::thread::sleep(Duration::from_secs(5));
    let before = r.wakes();
    r.set_visible(true);
    let f = r.wait_for("a full frame", |f| f.contains_line("done42"));
    assert_eq!(f.rows.len(), 40);
    assert!(f.contains_line("2000"), "the last output must be on screen");
    assert!(f.cursor.is_some());
    assert!(r.wakes() > before, "showing it must wake the UI");
    r.finish();
}

#[test]
fn a_hidden_terminals_shell_exit_is_still_reported() {
    let r = Rig::spawn(sh_config("t1"));
    hide_at_a_prompt(&r);
    let before = r.wakes();
    r.type_line("exit");
    let deadline = Instant::now() + Duration::from_secs(10);
    while r.wakes() == before {
        assert!(Instant::now() < deadline, "no wake for a hidden exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(r.engine.exited());
    r.set_visible(true);
    r.wait_for("an exited frame", |f| f.exited);
    r.finish();
}
