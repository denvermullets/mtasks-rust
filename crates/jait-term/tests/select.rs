//! Drag selection (JRST-385), ported from the app's `src/terminal/tests/select.rs`.
//! Cells are 8x16 px until a resize says otherwise.
mod common;
use common::*;
use jait_term::{Frame, KeyMods, MouseAction, MouseButton, MouseInput};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn ev(action: MouseAction, col: i32, row: i32) -> MouseInput {
    MouseInput { action, col, row, mods: KeyMods::default() }
}

fn drag(r: &Rig, from: (i32, i32), to: (i32, i32)) {
    r.mouse(ev(MouseAction::Press(MouseButton::Left), from.0, from.1));
    r.mouse(ev(MouseAction::Move, to.0, to.1));
    r.mouse(ev(MouseAction::Release(MouseButton::Left), to.0, to.1));
}

fn row_of(f: &Frame, line: &str) -> i32 {
    f.lines().iter().position(|l| l.trim() == line).unwrap_or_else(|| panic!("no {line} in {:?}", f.lines())) as i32
}

/// A terminal showing `one`, `two`, `three` on consecutive rows.
fn with_three_lines() -> (Rig, Arc<Frame>) {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("printf 'one\\ntwo\\nthree\\n'");
    let f = r.wait_for("three", |f| f.contains_line("three"));
    (r, f)
}

#[test]
fn dragging_selects_text_across_lines_and_draws_it_in_the_selection_colour() {
    let (r, f) = with_three_lines();
    let row = row_of(&f, "one");
    drag(&r, (1, row), (3, row + 2));
    let f = r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    assert_eq!(f.rows[row as usize].selected, Some((1, 199)), "first row runs to its end");
    assert_eq!(f.rows[row as usize + 1].selected, Some((0, 199)), "middle rows are whole");
    assert_eq!(f.rows[row as usize + 2].selected, Some((0, 3)), "last row stops at the drag");
    assert_eq!(f.selection_bg, [60; 3], "the theme's selection colour");
    assert_eq!(r.selected_text().as_deref(), Some("ne\ntwo\nthre"));
    r.finish();
}

#[test]
fn a_click_clears_the_selection() {
    let (r, f) = with_three_lines();
    let row = row_of(&f, "one");
    drag(&r, (0, row), (4, row + 2));
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    r.mouse(ev(MouseAction::Press(MouseButton::Left), 10, row));
    r.mouse(ev(MouseAction::Release(MouseButton::Left), 10, row));
    r.wait_for("no selection", |f| f.rows.iter().all(|r| r.selected.is_none()));
    assert_eq!(r.selected_text(), None);
    r.finish();
}

#[test]
fn a_click_that_wobbles_within_its_cell_selects_nothing() {
    let (r, f) = with_three_lines();
    let row = row_of(&f, "one");
    drag(&r, (10, row), (10, row));
    // Any later output proves the engine handled the click before this frame.
    r.type_line("echo after");
    let f = r.wait_for("after", |f| f.contains_line("after"));
    assert!(f.rows.iter().all(|r| r.selected.is_none()), "a one-cell selection was left behind");
    assert_eq!(r.selected_text(), None);
    r.finish();
}

#[test]
fn a_drag_past_the_top_scrolls_into_scrollback_and_keeps_selecting() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("seq 1 300");
    let f = r.wait_for("the last line", |f| f.contains_line("300"));
    let first_on_screen: u32 = f.lines()[0].trim().parse().unwrap();
    let bottom = row_of(&f, "300");
    r.mouse(ev(MouseAction::Press(MouseButton::Left), 0, bottom));
    // Held above the pane, the viewport keeps scrolling by itself.
    r.mouse(ev(MouseAction::Move, 2, -2));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = r.selected_text().unwrap_or_default();
        let first: Option<u32> = text.lines().next().and_then(|l| l.trim().parse().ok());
        if first.is_some_and(|n| n + 20 < first_on_screen) {
            break;
        }
        assert!(Instant::now() < deadline, "selection never reached scrollback: starts {first:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    r.mouse(ev(MouseAction::Release(MouseButton::Left), 2, -2));
    r.finish();
}

#[test]
fn a_selection_stays_on_its_text_as_output_arrives() {
    let (r, f) = with_three_lines();
    let row = row_of(&f, "one");
    drag(&r, (0, row), (4, row + 2));
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    r.type_line("seq 1 100");
    r.wait_for("output", |f| f.contains_line("100"));
    // The engine's selection follows its text into scrollback.
    assert_eq!(r.selected_text().as_deref(), Some("one\ntwo\nthree"));
    r.finish();
}

/// `vim` with `set mouse=a`, as far as the terminal can tell: mouse reports on, echoed visibly.
fn tracking_program() -> Rig {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("stty raw -echo; printf 'one\\r\\ntwo\\r\\nthree\\r\\n\\033[?1000h\\033[?1006h'; cat -v");
    r.wait_for("tracking on", |f| f.tracking && f.contains_line("three"));
    r
}

fn with_shift(mut e: MouseInput) -> MouseInput {
    e.mods.shift = true;
    e
}

#[test]
fn shift_drag_selects_in_a_tracking_program_and_sends_it_nothing() {
    let r = tracking_program();
    let row = row_of(&r.frame(), "one");
    r.mouse(with_shift(ev(MouseAction::Press(MouseButton::Left), 0, row)));
    r.mouse(with_shift(ev(MouseAction::Move, 4, row + 2)));
    // Shift is let go before the button: the gesture still belongs to the selection.
    r.mouse(ev(MouseAction::Release(MouseButton::Left), 4, row + 2));
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    assert_eq!(r.selected_text().as_deref(), Some("one\ntwo\nthree"));
    // Input is handled in order, so once the later key shows, any report would have.
    r.send_key(key('z'));
    let f = r.wait_for("the later key", |f| f.lines().iter().any(|l| l.ends_with('z')));
    assert!(!f.lines().iter().any(|l| l.contains("^[")), "{:?}", f.lines());
    r.finish();
}

#[test]
fn a_plain_drag_in_a_tracking_program_still_goes_to_the_program() {
    let r = tracking_program();
    let row = row_of(&r.frame(), "one");
    r.mouse(ev(MouseAction::Press(MouseButton::Left), 0, row));
    r.mouse(ev(MouseAction::Release(MouseButton::Left), 0, row));
    // Column 1, and the row 1-based: press then release reports.
    let want = format!("^[[<0;1;{}M^[[<0;1;{}m", row + 1, row + 1);
    let f = r.wait_for("a report", |f| f.lines().iter().any(|l| l.contains(&want)));
    assert!(f.rows.iter().all(|r| r.selected.is_none()), "no selection was made");
    r.finish();
}

#[test]
fn selecting_and_leaving_it_alone_costs_no_wakes() {
    let (r, f) = with_three_lines();
    let row = row_of(&f, "one");
    drag(&r, (0, row), (4, row + 2));
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    std::thread::sleep(Duration::from_millis(300));
    r.ack_wake();
    let before = r.wakes();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(r.wakes(), before, "an idle selection must not wake the UI");
    r.finish();
}

/// The whole pane from the start of `from` to the end of `to`.
fn drag_rows(r: &Rig, from: i32, to: i32) {
    drag(r, (0, from), (199, to));
}

#[test]
fn wide_characters_copy_once_each_without_padding() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("printf '\\xe6\\x97\\xa5\\xe6\\x9c\\xac\\xe8\\xaa\\x9e ok\\n'");
    let f = r.wait_for("wide text", |f| f.lines().iter().any(|l| l.trim() == "日本語 ok"));
    let row = row_of(&f, "日本語 ok");
    drag_rows(&r, row, row);
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    assert_eq!(r.selected_text().as_deref(), Some("日本語 ok"));
    r.finish();
}

#[test]
fn a_wrapped_line_copies_as_one_line() {
    let r = Rig::spawn(sh_config("t1"));
    // 250 characters on a 200-column grid: one logical line over two rows.
    r.type_line("printf 'a%.0s' $(seq 1 120); printf 'b%.0s' $(seq 1 130); printf '\\nend\\n'");
    let f = r.wait_for("end", |f| f.contains_line("end"));
    let end = row_of(&f, "end");
    drag_rows(&r, end - 2, end - 1);
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    let want = format!("{}{}", "a".repeat(120), "b".repeat(130));
    assert_eq!(r.selected_text(), Some(want), "soft wraps are not newlines");
    r.finish();
}

#[test]
fn a_wrapped_line_of_wide_characters_keeps_every_character() {
    let r = Rig::spawn(sh_config("t1"));
    // 150 wide characters take 300 cells: the wrap falls between two of them.
    r.type_line("printf '\\xe6\\x97\\xa5%.0s' $(seq 1 150); printf '\\nend\\n'");
    let f = r.wait_for("end", |f| f.contains_line("end"));
    let end = row_of(&f, "end");
    drag_rows(&r, end - 2, end - 1);
    r.wait_for("a selection", |f| f.rows.iter().any(|r| r.selected.is_some()));
    assert_eq!(r.selected_text(), Some("日".repeat(150)));
    r.finish();
}
