//! Dragging a strip chip (JRST-594): a click under 5px still selects, past it
//! the chip's Terminal is carried and resizes wait; Esc or a release cancels.
use super::*;
use crate::db::panel_states::StoredPanel;
use crate::terminal::pane_tree::fixtures::shape_json;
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
        tree: Some(shape_json(layout, panes)),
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
fn a_quick_click_with_no_pointer_sample_ends_and_a_second_release_is_a_no_op() {
    // The chip's own release can arrive before (or as well as) the drag's
    // release subscription: either way the press ends once, as a click.
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    let k2 = id(&t, "k2");
    send(&mut t, M::ChipPress(k2, false));
    send(&mut t, M::ChipEnd);
    send(&mut t, M::ChipEnd);
    assert_eq!(keys(&t), vec![Some("k2".to_string())]);
    assert!(!t.chip_held() && !t.is_dragging());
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

// --- dropping on a Pane's centre (JRST-595) ---

/// Where each Pane is, window pixels, found by sweeping the pointer over the
/// window with chip `key` held and reading the preview's rect. Sorted by row,
/// then column.
pub(super) fn pane_rects(t: &mut TerminalState, key: &str) -> Vec<(f32, f32, f32, f32)> {
    let mut found: Vec<(f32, f32, f32, f32)> = Vec::new();
    press(t, key, (0.0, 0.0));
    send(t, M::ChipMove(10.0, 0.0));
    let mut y = 0.0;
    while y < 700.0 {
        let mut x = 0.0;
        while x < 1100.0 {
            send(t, M::ChipMove(x, y));
            if let Some(p) = t.chip_preview() {
                let r = (p.rect.x, p.rect.y, p.rect.w, p.rect.h);
                if !found.contains(&r) {
                    found.push(r);
                }
            }
            x += 15.0;
        }
        y += 15.0;
    }
    esc(t);
    found.sort_by(|a, b| (a.1.round(), a.0).partial_cmp(&(b.1.round(), b.0)).unwrap());
    found
}

pub(super) fn centre(r: (f32, f32, f32, f32)) -> (f32, f32) {
    (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)
}

/// Drag chip `key` from the strip to `at` and release.
pub(super) fn drag_chip_to(t: &mut TerminalState, key: &str, at: (f32, f32)) {
    press(t, key, (500.0, 690.0));
    send(t, M::ChipMove(600.0, 650.0));
    send(t, M::ChipMove(at.0, at.1));
    send(t, M::ChipEnd);
}

fn drag_chip_to_centre(t: &mut TerminalState, key: &str, pane: usize) {
    let at = centre(pane_rects(t, key)[pane]);
    drag_chip_to(t, key, at);
}

fn two_columns() -> TerminalState {
    state_with("columns", [Some("k1"), Some("k2"), None, None])
}

pub(super) fn names(keys: &[&str]) -> Vec<Option<String>> {
    keys.iter().map(|k| Some(k.to_string())).collect()
}

#[test]
fn dropping_a_showing_chip_on_another_panes_centre_swaps_them() {
    let mut t = two_columns();
    drag_chip_to_centre(&mut t, "k1", 1);
    assert_eq!(keys(&t), names(&["k2", "k1"]));
    assert_eq!(t.focused_key().as_deref(), Some("k1"), "the dropped Terminal's Pane has focus");
    assert!(!t.chip_held() && !t.is_dragging());
}

#[test]
fn dropping_a_hidden_chip_shows_it_and_the_displaced_terminal_goes_on_its_own() {
    let mut t = two_columns();
    drag_chip_to_centre(&mut t, "k3", 0);
    assert_eq!(keys(&t), names(&["k3", "k2"]));
    let tree = t.stored_panel().tree.unwrap();
    assert!(!tree.contains("k1"), "k1 is back in the strip on its own: {tree}");
}

#[test]
fn dropping_a_chip_on_an_empty_pane_fills_it() {
    let mut t = state_with("columns", [Some("k1"), None, None, None]);
    drag_chip_to_centre(&mut t, "k2", 1);
    assert_eq!(keys(&t), names(&["k1", "k2"]));
}

#[test]
fn dropping_a_chip_on_its_own_pane_changes_nothing() {
    let mut t = two_columns();
    let before = t.stored_panel();
    drag_chip_to_centre(&mut t, "k2", 1);
    assert_eq!(t.stored_panel(), before);
}

#[test]
fn a_drop_result_is_stored_and_comes_back_after_a_restart() {
    let mut t = two_columns();
    drag_chip_to_centre(&mut t, "k3", 1);
    let stored = t.stored_panel();
    let mut again = TerminalState::new();
    again.restore_records(["k1", "k2", "k3", "k4"].map(record).to_vec());
    again.restore_panel(&stored);
    assert_eq!(keys(&again), names(&["k1", "k3"]));
}

#[test]
fn a_dropped_terminal_leaves_its_parked_group() {
    use crate::db::panel_states::StoredGroup;
    let mut t = TerminalState::new();
    t.restore_records(["k1", "k2", "k3", "k4"].map(record).to_vec());
    let group = serde_json::json!({"split": "along", "children": [
        {"weight": 1.0, "node": {"pane": "k3"}}, {"weight": 1.0, "node": {"pane": "k4"}}]});
    t.restore_panel(&StoredPanel {
        visible: true,
        height: Some(300.0),
        tree: Some(shape_json("columns", [Some("k1"), Some("k2"), None, None])),
        groups: vec![StoredGroup { tree: Some(group), focused: 0 }],
        ..StoredPanel::default()
    });
    t.sync(Some(&scope()));
    assert_eq!(t.stored_panel().groups.len(), 1);
    drag_chip_to_centre(&mut t, "k3", 0);
    assert_eq!(keys(&t), names(&["k3", "k2"]));
    assert!(t.stored_panel().groups.is_empty(), "k4 was left alone, so the group dissolved");
}

#[test]
fn pane_sizes_are_held_during_the_drag_and_change_once_on_the_drop() {
    // k1 | k2 with unequal shares, so a swap changes both grids.
    let mut t = TerminalState::new();
    t.restore_records(["k1", "k2", "k3", "k4"].map(record).to_vec());
    t.restore_panel(&StoredPanel {
        visible: true,
        height: Some(300.0),
        tree: Some(serde_json::json!({"split": "along", "children": [
            {"weight": 0.25, "node": {"pane": "k1"}}, {"weight": 0.75, "node": {"pane": "k2"}}]}).to_string()),
        ..StoredPanel::default()
    });
    t.sync(Some(&scope()));
    let (a, b) = (id(&t, "k1"), id(&t, "k2"));
    let before = (t.grid_of(a), t.grid_of(b));
    assert_ne!(before.0, before.1, "the Panes differ in size");
    let at = centre(pane_rects(&mut t, "k1")[1]);
    press(&mut t, "k1", (500.0, 690.0));
    send(&mut t, M::ChipMove(at.0, at.1));
    t.sync(Some(&scope()));
    assert_eq!((t.grid_of(a), t.grid_of(b)), before, "nothing resizes mid-drag");
    assert!(t.host_wants(|_| true).holding, "the Host is told to hold sizes");
    send(&mut t, M::ChipEnd);
    assert_eq!((t.grid_of(a), t.grid_of(b)), (before.1, before.0), "each took the other's Pane size");
    assert!(!t.is_dragging() && !t.host_wants(|_| true).holding);
}

#[test]
fn apply_drop_is_the_whole_drop_for_other_callers() {
    use crate::terminal::pane_tree::{DropKind, DropRefusal, DropZone};
    let mut t = two_columns();
    let k3 = id(&t, "k3");
    assert_eq!(t.apply_drop(k3, 0, DropZone::Centre), Ok(DropKind::ShowHere));
    assert_eq!(keys(&t), names(&["k3", "k2"]));
    assert_eq!(t.apply_drop(k3, 0, DropZone::Centre), Err(DropRefusal::AlreadyHere));
}

// --- invalid drops and four Panes (JRST-597) ---

use crate::terminal::pane_tree::{DropRefusal, DropZone};

/// A grid of k1..k4 with k5 hidden.
fn full_grid() -> TerminalState {
    let mut t = TerminalState::new();
    t.restore_records(["k1", "k2", "k3", "k4", "k5"].map(record).to_vec());
    t.restore_panel(&StoredPanel {
        visible: true,
        height: Some(300.0),
        tree: Some(shape_json("grid", ["k1", "k2", "k3", "k4"].map(Some))),
        ..StoredPanel::default()
    });
    t.sync(Some(&scope()));
    t
}

#[test]
fn a_chip_over_its_own_pane_previews_already_here_and_release_changes_nothing() {
    let mut t = two_columns();
    let before = t.stored_panel();
    let at = centre(pane_rects(&mut t, "k2")[1]);
    press(&mut t, "k2", (500.0, 690.0));
    send(&mut t, M::ChipMove(at.0, at.1));
    let p = t.chip_preview().expect("over a Pane");
    assert_eq!(p.verdict, Err(DropRefusal::AlreadyHere));
    send(&mut t, M::ChipEnd);
    assert_eq!(t.stored_panel(), before);
}

#[test]
fn an_edge_over_the_chips_own_pane_is_refused_too() {
    let mut t = two_columns();
    let before = t.stored_panel();
    let at = near(pane_rects(&mut t, "k2")[1], Side::Left);
    press(&mut t, "k2", (500.0, 690.0));
    send(&mut t, M::ChipMove(at.0, at.1));
    let p = t.chip_preview().unwrap();
    assert_eq!((p.zone, p.verdict), (DropZone::Edge(crate::terminal::pane_tree::Edge::Left), Err(DropRefusal::AlreadyHere)));
    send(&mut t, M::ChipEnd);
    assert_eq!(t.stored_panel(), before);
}

#[test]
fn with_four_panes_every_edge_is_shown_as_refused_and_release_does_nothing() {
    use crate::terminal::pane_tree::Edge;
    let mut t = full_grid();
    let before = t.stored_panel();
    let rects = pane_rects(&mut t, "k5");
    assert_eq!(rects.len(), 4);
    press(&mut t, "k5", (500.0, 690.0));
    for r in &rects {
        for (side, edge) in [(Side::Left, Edge::Left), (Side::Right, Edge::Right), (Side::Top, Edge::Top), (Side::Bottom, Edge::Bottom)] {
            let at = near(*r, side);
            send(&mut t, M::ChipMove(at.0, at.1));
            let p = t.chip_preview().expect("over a Pane");
            assert_eq!((p.zone, p.verdict), (DropZone::Edge(edge), Err(DropRefusal::FourPanes)));
        }
    }
    let at = near(rects[0], Side::Left);
    send(&mut t, M::ChipMove(at.0, at.1));
    send(&mut t, M::ChipEnd);
    assert_eq!(t.stored_panel(), before, "nothing on release");
}

#[test]
fn with_four_panes_swap_and_show_here_still_work() {
    let mut t = full_grid();
    let at = centre(pane_rects(&mut t, "k5")[3]);
    drag_chip_to(&mut t, "k5", at);
    assert_eq!(keys(&t), names(&["k1", "k2", "k3", "k5"]));
    let at = centre(pane_rects(&mut t, "k1")[1]);
    drag_chip_to(&mut t, "k1", at);
    assert_eq!(keys(&t), names(&["k2", "k1", "k3", "k5"]));
}

#[test]
fn an_edge_drop_that_would_make_a_fifth_pane_is_refused_by_name() {
    // The preview shows this refusal on every edge at four Panes; the drop
    // itself refuses it with the same reason.
    let mut t = full_grid();
    let k5 = id(&t, "k5");
    let before = t.stored_panel();
    let edge = DropZone::Edge(crate::terminal::pane_tree::Edge::Right);
    assert_eq!(t.apply_drop(k5, 0, edge), Err(DropRefusal::FourPanes));
    assert_eq!(t.stored_panel(), before);
}

// --- dropping on a Pane's edge (JRST-596) ---

use crate::terminal::panel::Dock;

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// A point just inside `side` of the Pane at `r`.
fn near(r: (f32, f32, f32, f32), side: Side) -> (f32, f32) {
    let (cx, cy) = centre(r);
    match side {
        Side::Left => (r.0 + 3.0, cy),
        Side::Right => (r.0 + r.2 - 3.0, cy),
        Side::Top => (cx, r.1 + 3.0),
        Side::Bottom => (cx, r.1 + r.3 - 3.0),
    }
}

fn docked(dock: Dock, layout: &str, panes: [Option<&str>; 4]) -> TerminalState {
    let mut t = TerminalState::new();
    t.set_dock(dock);
    t.restore_records(["k1", "k2", "k3", "k4"].map(record).to_vec());
    t.restore_panel(&StoredPanel {
        visible: true,
        height: Some(300.0),
        tree: Some(shape_json(layout, panes)),
        ..StoredPanel::default()
    });
    t.sync(Some(&scope()));
    t
}

/// Drop k2 on `side` of the only Pane (showing k1) on `dock`: the order of
/// the two Panes and the axis their split runs on.
fn split_single(dock: Dock, side: Side) -> (Vec<Option<String>>, &'static str) {
    let mut t = docked(dock, "single", [Some("k1"), None, None, None]);
    let at = near(pane_rects(&mut t, "k2")[0], side);
    drag_chip_to(&mut t, "k2", at);
    let tree = t.stored_panel().tree.unwrap();
    let axis = if tree.contains("across") { "across" } else { "along" };
    (keys(&t), axis)
}

#[test]
fn edge_drops_split_on_the_side_shown_on_a_bottom_dock() {
    assert_eq!(split_single(Dock::Bottom, Side::Right), (names(&["k1", "k2"]), "along"));
    assert_eq!(split_single(Dock::Bottom, Side::Left), (names(&["k2", "k1"]), "along"));
    assert_eq!(split_single(Dock::Bottom, Side::Bottom), (names(&["k1", "k2"]), "across"));
    assert_eq!(split_single(Dock::Bottom, Side::Top), (names(&["k2", "k1"]), "across"));
}

#[test]
fn edge_drops_split_on_the_side_shown_on_a_left_dock() {
    // On a side Dock along runs top to bottom, so the right edge is across.
    assert_eq!(split_single(Dock::Left, Side::Right), (names(&["k1", "k2"]), "across"));
    assert_eq!(split_single(Dock::Left, Side::Left), (names(&["k2", "k1"]), "across"));
    assert_eq!(split_single(Dock::Left, Side::Bottom), (names(&["k1", "k2"]), "along"));
    assert_eq!(split_single(Dock::Left, Side::Top), (names(&["k2", "k1"]), "along"));
}

#[test]
fn edge_drops_split_on_the_side_shown_on_a_right_dock() {
    assert_eq!(split_single(Dock::Right, Side::Right), (names(&["k1", "k2"]), "across"));
    assert_eq!(split_single(Dock::Right, Side::Left), (names(&["k2", "k1"]), "across"));
    assert_eq!(split_single(Dock::Right, Side::Bottom), (names(&["k1", "k2"]), "along"));
    assert_eq!(split_single(Dock::Right, Side::Top), (names(&["k2", "k1"]), "along"));
}

#[test]
fn the_new_pane_takes_half_of_the_target_and_focus() {
    let mut t = docked(Dock::Bottom, "single", [Some("k1"), None, None, None]);
    let whole = pane_rects(&mut t, "k2")[0];
    drag_chip_to(&mut t, "k2", near(whole, Side::Right));
    assert_eq!(t.focused_key().as_deref(), Some("k2"));
    let halves = pane_rects(&mut t, "k3");
    assert_eq!(halves.len(), 2);
    assert!((halves[0].2 - halves[1].2).abs() < 1.0, "an even split: {halves:?}");
}

#[test]
fn dragging_a_showing_chip_to_another_panes_edge_closes_its_old_pane() {
    let mut t = state_with("columns", [Some("k1"), Some("k2"), None, None]);
    let at = near(pane_rects(&mut t, "k1")[1], Side::Bottom);
    drag_chip_to(&mut t, "k1", at);
    assert_eq!(keys(&t), names(&["k2", "k1"]), "k1 moved under k2, not duplicated");
    assert!(t.stored_panel().tree.unwrap().contains("across"));
}

#[test]
fn an_edge_drop_that_changes_nothing_does_nothing() {
    // k2 already sits to the right of k1.
    let mut t = state_with("columns", [Some("k1"), Some("k2"), None, None]);
    let before = t.stored_panel();
    let at = near(pane_rects(&mut t, "k2")[0], Side::Right);
    drag_chip_to(&mut t, "k2", at);
    assert_eq!(t.stored_panel(), before);
}

#[test]
fn an_edge_drop_is_stored_and_changes_each_pane_size_once_on_the_drop() {
    let mut t = docked(Dock::Bottom, "single", [Some("k1"), None, None, None]);
    let a = id(&t, "k1");
    let whole = t.grid_of(a);
    let at = near(pane_rects(&mut t, "k2")[0], Side::Right);
    press(&mut t, "k2", (500.0, 690.0));
    send(&mut t, M::ChipMove(at.0, at.1));
    t.sync(Some(&scope()));
    assert_eq!(t.grid_of(a), whole, "nothing resizes mid-drag");
    send(&mut t, M::ChipEnd);
    let after = t.grid_of(a);
    assert!(after.unwrap().0 < whole.unwrap().0, "k1 now has half the width");
    let mut again = TerminalState::new();
    again.restore_records(["k1", "k2", "k3", "k4"].map(record).to_vec());
    again.restore_panel(&t.stored_panel());
    assert_eq!(keys(&again), names(&["k1", "k2"]));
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

// --- a cancelled drag's ghost fades (spec story 39) ---

use std::time::{Duration, Instant};

#[test]
fn a_cancelled_drags_ghost_fades_out_where_it_was_let_go() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(320.0, 400.0));
    esc(&mut t);
    assert!(t.chip_ghost().is_none(), "no longer dragged");
    let (name, x, y, alpha) = t.fading_ghost(Instant::now()).expect("fading");
    assert_eq!((name.as_str(), x, y), ("k2", 320.0, 400.0));
    assert!(alpha > 0.0 && alpha <= 1.0);
    let half = t.fading_ghost(Instant::now() + crate::terminal::state::GHOST_FADE / 2).unwrap().3;
    assert!(half < alpha, "it gets fainter");
    assert!(t.fading_ghost(Instant::now() + Duration::from_millis(400)).is_none(), "and goes");
    send(&mut t, M::GhostFadeTick);
}

#[test]
fn a_release_with_nowhere_to_drop_fades_the_ghost_and_a_drop_does_not() {
    let mut t = state_with("single", [Some("k1"), None, None, None]);
    press(&mut t, "k2", (300.0, 500.0));
    send(&mut t, M::ChipMove(320.0, 20.0));
    send(&mut t, M::ChipEnd);
    assert!(t.fading_ghost(Instant::now()).is_some());
    // A new press clears it.
    press(&mut t, "k2", (300.0, 500.0));
    assert!(t.fading_ghost(Instant::now()).is_none());
    send(&mut t, M::ChipEnd);
    let mut t = two_columns();
    let at = centre(pane_rects(&mut t, "k3")[1]);
    drag_chip_to(&mut t, "k3", at);
    assert!(t.fading_ghost(Instant::now()).is_none(), "a drop that worked leaves no ghost");
}

#[test]
fn unknown_panes_are_held_until_the_host_answers() {
    let mut t = TerminalState::new();
    t.restore_records(["k1"].map(record).to_vec());
    let stored = StoredPanel {
        visible: true,
        height: Some(300.0),
        tree: Some(shape_json("columns", [Some("k1"), Some("k2"), None, None])),
        ..StoredPanel::default()
    };
    // Host down or slow: k2 is not known yet, and the layout is kept as stored.
    t.restore_panel_when(&stored, false);
    assert_eq!(t.stored_panel(), stored);
    // The roster arrived: k2 is still unknown, so it goes and k1 stays.
    assert!(t.release_held_panel());
    assert_ne!(t.stored_panel(), stored);
    assert_eq!(t.pane_keys().iter().flatten().collect::<Vec<_>>(), vec!["k1"]);
    assert!(!t.release_held_panel());
}
