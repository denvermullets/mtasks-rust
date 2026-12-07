//! Scrollback and the wheel (JRST-384), ported from the app's `src/terminal/tests/scroll.rs`.
mod common;
use common::*;
use jait_term::{Frame, KeyMods, WheelInput};

fn wheel(lines: f32) -> WheelInput {
    WheelInput { rows: lines, col: 4, row: 2, mods: KeyMods::default() }
}

fn top_line_number(f: &Frame) -> Option<u32> {
    f.lines().first().and_then(|l| l.trim().parse().ok())
}

#[test]
fn after_20000_lines_the_last_10000_can_be_scrolled_to() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("seq 1 20000");
    // A debug build parses about 1,100 lines a second here, so give it time.
    r.wait_for_secs(60, "the last line", |f| f.contains_line("20000"));
    // The engine counts the screen's rows in its 10,000, and prunes by page.
    let kept = r.frame().scrollback;
    assert!((9_900..=10_000).contains(&kept), "history held {kept} rows");
    r.wheel(wheel(1.0e6));
    let f = r.wait_for("the top of history", |f| top_line_number(f).is_some_and(|n| n < 10_100));
    let top = top_line_number(&f).unwrap();
    // 10,000 history rows end above the 40 screen rows, so line 10,001 is the
    // first one still reachable (a prompt line or two shifts that a little).
    assert!((9_950..=10_001).contains(&top), "top of history was {top}");
    r.finish();
}

#[test]
fn a_key_press_returns_to_the_bottom() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("seq 1 500");
    r.wait_for("the last line", |f| f.contains_line("500"));
    r.wheel(wheel(1.0e6));
    r.wait_for("scrolled up", |f| !f.contains_line("500"));
    r.send_key(key('x'));
    r.wait_for("back at the bottom", |f| f.contains_line("500"));
    r.finish();
}

#[test]
fn scrolling_moves_through_history_a_row_at_a_time() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("seq 1 500");
    r.wait_for("the last line", |f| f.contains_line("500"));
    let before = top_line_number(&r.frame()).unwrap();
    r.wheel(wheel(5.0));
    r.wait_for("5 rows up", |f| top_line_number(f) == Some(before - 5));
    r.wheel(wheel(-5.0));
    r.wait_for("back down", |f| top_line_number(f) == Some(before));
    r.finish();
}

#[test]
fn the_wheel_goes_to_a_program_that_tracks_the_mouse_not_to_scrollback() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("seq 1 500");
    r.wait_for("the last line", |f| f.contains_line("500"));
    r.type_line("stty raw -echo; printf '\\033[?1000h\\033[?1006h'; cat -v");
    r.wait_for("tracking on", |f| f.tracking);
    r.wheel(wheel(1.0));
    // Button 64 is wheel up, in SGR form, press then release.
    r.wait_for("wheel reports", |f| f.lines().iter().any(|l| l.contains("^[[<64;5;3M^[[<64;5;3m")));
    r.finish();
}

#[test]
fn the_wheel_sends_arrow_keys_to_a_full_screen_program_that_ignores_the_mouse() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("stty raw -echo; printf '\\033[?1049h'; cat -v");
    r.wait_for("alt screen", |f| f.alt);
    r.wheel(wheel(2.0));
    r.wait_for("two ups", |f| f.lines().iter().any(|l| l.contains("^[[A^[[A")));
    r.finish();
}
