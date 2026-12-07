//! Wake behaviour the UI relies on for 0% idle CPU (JRST-372), on the engine
//! (ported from the app's `src/terminal/tests/wake.rs`).
mod common;
use common::*;
use std::time::Duration;

fn at_a_prompt(r: &Rig) {
    r.wait_for_prompt();
    std::thread::sleep(Duration::from_millis(300));
    r.ack_wake();
}

#[test]
fn an_idle_terminal_sends_no_wakes() {
    let r = Rig::spawn(sh_config("t1"));
    at_a_prompt(&r);
    let before = r.wakes();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(r.wakes(), before, "nothing changed, so nothing may wake the UI");
    r.finish();
}

#[test]
fn a_change_wakes_once_the_app_has_taken_the_last_wake() {
    let r = Rig::spawn(sh_config("t1"));
    at_a_prompt(&r);
    let before = r.wakes();
    r.type_line("echo ping$((1+1))");
    r.wait_for("ping2", |f| f.contains_line("ping2"));
    assert_eq!(r.wakes(), before + 1);
    r.finish();
}
