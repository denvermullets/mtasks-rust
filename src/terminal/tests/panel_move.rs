//! Moving the panel by its grip (JRST-607): a live re-dock to the nearest
//! window edge, a revert on Esc, and only the Dock stored on release.
use super::*;
use crate::terminal::panel::Dock;
use crate::terminal::TerminalMessage as M;

// The window is 1100 x 700 until told otherwise.
const LEFT: (f32, f32) = (60.0, 300.0);
const RIGHT: (f32, f32) = (1050.0, 300.0);
const BOTTOM: (f32, f32) = (550.0, 680.0);

fn state() -> TerminalState {
    let mut t = TerminalState::new();
    t.set_width(Some(480.0));
    t
}

fn send(t: &mut TerminalState, m: M) {
    let _ = t.update(m, None);
}

fn press_at(t: &mut TerminalState, at: (f32, f32)) {
    send(t, M::GripPress);
    send(t, M::GripMove(at.0, at.1));
}

fn move_to(t: &mut TerminalState, at: (f32, f32)) {
    send(t, M::GripMove(at.0, at.1));
}

#[test]
fn a_press_that_moves_under_five_pixels_does_nothing() {
    let mut t = state();
    press_at(&mut t, (500.0, 100.0));
    move_to(&mut t, (503.0, 102.0));
    assert!(!t.is_moving_panel() && !t.is_dragging());
    assert_eq!(t.dock(), Dock::Bottom);
    send(&mut t, M::GripEnd);
    assert_eq!((t.dock(), t.take_dock_to_save()), (Dock::Bottom, None));
}

#[test]
fn a_quick_grip_click_with_no_pointer_sample_ends_and_a_second_release_is_a_no_op() {
    // The grip's own release can arrive before (or as well as) the move's
    // release subscription: either way the press ends and nothing moves.
    let mut t = state();
    send(&mut t, M::GripPress);
    send(&mut t, M::GripEnd);
    send(&mut t, M::GripEnd);
    assert!(!t.grip_held() && !t.is_dragging());
    assert_eq!((t.dock(), t.take_dock_to_save()), (Dock::Bottom, None));
}

#[test]
fn a_press_that_travels_five_pixels_starts_a_move_and_holds_resizes() {
    let mut t = state();
    press_at(&mut t, (500.0, 100.0));
    move_to(&mut t, (505.0, 100.0));
    assert!(t.is_moving_panel() && t.is_dragging());
    assert_eq!(t.panel_ghost(), Some((505.0, 100.0)));
}

#[test]
fn the_panel_re_docks_live_to_the_nearest_edge() {
    let mut t = state();
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, LEFT);
    assert_eq!(t.dock(), Dock::Left);
    move_to(&mut t, RIGHT);
    assert_eq!(t.dock(), Dock::Right);
    move_to(&mut t, BOTTOM);
    assert_eq!(t.dock(), Dock::Bottom);
    assert_eq!(t.take_dock_to_save(), None, "nothing is stored mid-move");
}

#[test]
fn releasing_keeps_the_dock_and_stores_only_the_dock() {
    let mut t = state();
    let before = t.stored_panel();
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, LEFT);
    send(&mut t, M::GripEnd);
    assert_eq!(t.dock(), Dock::Left);
    assert_eq!(t.take_dock_to_save(), Some(Dock::Left));
    assert_eq!(t.take_dock_to_save(), None, "taken once");
    assert!(!t.is_dragging() && !t.is_moving_panel());
    // No size changed: the width and the stored panel are as they were.
    assert_eq!(t.width(), Some(480.0));
    assert_eq!(t.stored_panel(), before);
}

#[test]
fn releasing_on_the_starting_dock_stores_nothing() {
    let mut t = state();
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, LEFT);
    move_to(&mut t, BOTTOM);
    send(&mut t, M::GripEnd);
    assert_eq!((t.dock(), t.take_dock_to_save()), (Dock::Bottom, None));
    assert!(!t.is_dragging());
}

#[test]
fn esc_puts_the_original_dock_back_and_stores_nothing() {
    let mut t = state();
    t.set_dock(Dock::Right);
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, LEFT);
    assert_eq!(t.dock(), Dock::Left);
    let esc = iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::Escape);
    send(&mut t, M::Key(esc, iced::keyboard::Modifiers::default(), None));
    assert_eq!(t.dock(), Dock::Right);
    assert_eq!(t.take_dock_to_save(), None);
    assert!(!t.is_dragging() && !t.is_moving_panel());
    // The moves that follow the cancel go nowhere.
    move_to(&mut t, BOTTOM);
    assert_eq!(t.dock(), Dock::Right);
}

#[test]
fn releasing_outside_the_window_reverts() {
    let mut t = state();
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, LEFT);
    move_to(&mut t, (-40.0, 300.0));
    assert_eq!(t.dock(), Dock::Left, "outside, the panel stays where it was");
    send(&mut t, M::GripEnd);
    assert_eq!((t.dock(), t.take_dock_to_save()), (Dock::Bottom, None));
    assert!(!t.is_dragging());
}

#[test]
fn the_pointer_leaving_the_window_before_release_reverts() {
    let mut t = state();
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, RIGHT);
    send(&mut t, M::GripLeft);
    send(&mut t, M::GripEnd);
    assert_eq!((t.dock(), t.take_dock_to_save()), (Dock::Bottom, None));
}

#[test]
fn losing_the_window_focus_cancels_the_move() {
    let mut t = state();
    press_at(&mut t, (500.0, 300.0));
    move_to(&mut t, LEFT);
    t.set_window_focused(false);
    assert_eq!((t.dock(), t.is_dragging()), (Dock::Bottom, false));
    assert_eq!(t.take_dock_to_save(), None);
}

#[test]
fn a_move_never_changes_any_stored_size() {
    let mut t = state();
    let before = t.stored_panel();
    for at in [LEFT, RIGHT, BOTTOM, LEFT] {
        press_at(&mut t, (500.0, 300.0));
        move_to(&mut t, at);
        send(&mut t, M::GripEnd);
    }
    assert_eq!((t.width(), t.stored_panel()), (Some(480.0), before));
}
