//! Dragging a strip chip (JRST-594): a click under 5px still selects, past it
//! the chip's Terminal is carried and resizes wait; Esc or a release cancels.
use super::*;
use crate::db::panel_states::StoredPanel;
use crate::db::terminal_records::Stored;
use crate::terminal::TerminalMessage as M;

pub(super) fn scope() -> Scope {
    Scope::team("a")
}

pub(super) fn record(key: &str) -> Stored {
    Stored {
        key: key.into(),
        tab_id: Scope::tab_n(1),
        team_id: "a".into(),
        project_id: None,
        name: key.into(),
        cwd: None,
    }
}

/// Terminals k1..k4 on one Tab, the panel showing `panes` as the given layout.
pub(super) fn state_with(layout: &str, panes: [Option<&str>; 4]) -> TerminalState {
    let mut t = TerminalState::new();
    t.restore_records(["k1", "k2", "k3", "k4"].map(record).to_vec());
    t.restore_panel(&StoredPanel {
        visible: true,
        height: Some(300.0),
        layout: layout.into(),
        panes: panes.map(|k| k.map(str::to_string)),
        ..StoredPanel::default()
    });
    t.sync(Some(&scope()));
    t
}

pub(super) fn send(t: &mut TerminalState, m: M) {
    let _ = t.update(m, Some(&scope()));
}

pub(super) fn esc(t: &mut TerminalState) {
    let esc = iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::Escape);
    send(t, M::Key(esc, iced::keyboard::Modifiers::default(), None));
}

fn id(t: &TerminalState, key: &str) -> TerminalId {
    t.id_for(key).unwrap()
}

fn press(t: &mut TerminalState, key: &str, at: (f32, f32)) {
    let active = t.focused_key().as_deref() == Some(key);
    send(t, M::ChipPress(id(t, key), active));
    send(t, M::ChipMove(at.0, at.1));
}

fn keys(t: &TerminalState) -> Vec<Option<String>> {
    t.pane_keys()
}

#[test]
fn a_chip_press_that_moves_under_five_pixels_still_selects_the_chip() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(302.0, 503.0));
    assert!(!t.is_dragging_chip() && !t.is_dragging() && t.chip_ghost().is_none());
    send(&mut t, M::ChipEnd);
    assert_eq!(keys(&t), vec![Some("k2".to_string())]);
    assert!(!t.chip_held());
}

#[test]
fn clicking_the_shown_chip_renames_it() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k1", (300.0, 500.0));
    send(&mut t, M::ChipEnd);
    assert!(t.is_renaming());
}

#[test]
fn five_pixels_of_travel_start_a_drag_with_a_ghost_and_a_dimmed_source() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k2", (300.0, 500.0));
    assert!(t.dragged_chip().is_none(), "a press alone is not a drag");
    send(&mut t, M::ChipMove(305.0, 500.0));
    assert!(t.is_dragging_chip() && t.is_dragging());
    assert_eq!(t.dragged_chip(), t.id_for("k2"));
    assert_eq!(t.chip_ghost(), Some(("k2".to_string(), 305.0, 500.0)));
    send(&mut t, M::ChipMove(400.0, 420.0));
    assert_eq!(t.chip_ghost(), Some(("k2".to_string(), 400.0, 420.0)), "it follows the pointer");
}

#[test]
fn esc_cancels_the_drag_and_changes_nothing() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    let before = t.stored_panel();
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(320.0, 400.0));
    esc(&mut t);
    assert!(!t.chip_held() && !t.is_dragging() && t.chip_ghost().is_none());
    assert_eq!(t.stored_panel(), before);
    // The moves that follow the cancel go nowhere.
    send(&mut t, M::ChipMove(500.0, 300.0));
    assert!(t.chip_ghost().is_none());
}

#[test]
fn releasing_a_drag_with_nowhere_to_drop_changes_nothing() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    let before = t.stored_panel();
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(320.0, 20.0));
    send(&mut t, M::ChipEnd);
    assert!(!t.chip_held() && !t.is_dragging());
    assert_eq!(t.stored_panel(), before, "a drag is not a click: nothing was selected");
}

#[test]
fn losing_the_window_focus_cancels_a_chip_drag() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(320.0, 400.0));
    t.set_window_focused(false);
    assert!(!t.chip_held() && !t.is_dragging());
}

#[test]
fn a_chip_press_is_not_a_grip_press() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(320.0, 400.0));
    assert!(!t.grip_held() && !t.is_moving_panel());
}

#[test]
fn a_dragged_chip_over_a_pane_is_not_the_programs_mouse_input() {
    use crate::terminal::{KeyMods, MouseAction, MouseButton, MouseInput};
    let mut t = state_with("columns", [Some("k1"), Some("k2"), None, None]);
    press(&mut t, "k3", (300.0, 500.0));
    send(&mut t, M::ChipMove(700.0, 500.0));
    let input = MouseInput { action: MouseAction::Press(MouseButton::Left), col: 3, row: 2, mods: KeyMods::default() };
    send(&mut t, M::Mouse(1, input));
    assert_eq!(t.focused_key().as_deref(), Some("k1"), "the press did not reach the pane");
}
