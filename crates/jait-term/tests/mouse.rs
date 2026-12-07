//! Mouse reporting (JRST-383): clicks reach a program only while it tracks the mouse
//! (ported from the app's `src/terminal/tests/mouse.rs`).
mod common;
use common::*;
use jait_term::{KeyMods, MouseAction, MouseButton, MouseInput};

/// A shell that prints mouse input as visible text, with the terminal in raw mode.
fn echo_mouse(r: &Rig, tracking: bool) {
    let on = if tracking { "printf '\\033[?1000h\\033[?1006h'; " } else { "" };
    r.type_line(&format!("stty raw -echo; {on}cat -v"));
}

fn click(col: i32, row: i32) -> [MouseInput; 2] {
    let at = |action| MouseInput { action, col, row, mods: KeyMods::default() };
    [at(MouseAction::Press(MouseButton::Left)), at(MouseAction::Release(MouseButton::Left))]
}

#[test]
fn a_click_reaches_a_program_that_tracks_the_mouse() {
    let r = Rig::spawn(sh_config("t1"));
    echo_mouse(&r, true);
    r.wait_for("tracking on", |f| f.tracking);
    for e in click(4, 2) {
        r.mouse(e);
    }
    // SGR encoding is 1-based: column 5, row 3.
    r.wait_for("press and release reports", |f| f.lines().iter().any(|l| l.contains("^[[<0;5;3M^[[<0;5;3m")));
    r.finish();
}

#[test]
fn a_click_sends_nothing_to_a_program_that_is_not_tracking() {
    let r = Rig::spawn(sh_config("t1"));
    echo_mouse(&r, false);
    r.wait_for("raw cat running", |f| f.lines().iter().any(|l| l.contains("cat -v")));
    for e in click(4, 2) {
        r.mouse(e);
    }
    // Input is handled in order, so once the later key shows, an earlier click would have.
    r.send_key(key('z'));
    let f = r.wait_for("the later key", |f| f.lines().iter().any(|l| l.ends_with('z')));
    assert!(!f.lines().iter().any(|l| l.contains("^[")), "{:?}", f.lines());
    r.finish();
}
