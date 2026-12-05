//! Revealing a Terminal (a banner, the Terminals section, Cmd+K and Cmd+P all
//! end here), with real shells and a Need that comes from the shell's own
//! output (JRST-638). The roster-only twins live in `state.rs`.
use super::chip_drag::{scope, send};
use super::*;
use crate::terminal::TerminalMessage as M;

fn enter_key() -> M {
    let enter = iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::Enter);
    M::Key(enter, iced::keyboard::Modifiers::default(), None)
}

fn tab_need(t: &TerminalState) -> Option<Need> {
    t.tab_need(Scope::tab_n(1))
}

fn focused_id(t: &TerminalState) -> TerminalId {
    t.id_for(&t.focused_key().expect("a focused Pane")).unwrap()
}

/// The Terminal in each Pane, in tree order.
fn panes(t: &TerminalState) -> Vec<Option<TerminalId>> {
    t.pane_keys().iter().map(|k| k.as_deref().and_then(|k| t.id_for(k))).collect()
}

/// Start a shell in the focused Pane (or the first empty one) and return it.
fn start(t: &mut TerminalState) -> TerminalId {
    send(t, M::New);
    focused_id(t)
}

/// Make the focused Terminal's shell report "done" (OSC 7501), with the window
/// in the background so the Need sticks, and wait until the Tab shows it.
fn flag_done(t: &mut TerminalState) {
    t.set_window_focused(false);
    assert!(t.type_into_focused(r"printf '\033]7501;state=done\033\\'".into()));
    send(t, enter_key());
    let id = focused_id(t);
    let deadline = Instant::now() + Duration::from_secs(30);
    while t.program_report(id).is_none() {
        send(t, M::Wake);
        assert!(Instant::now() < deadline, "the shell never reported");
        std::thread::sleep(Duration::from_millis(20));
    }
    send(t, M::Wake);
    assert_eq!(tab_need(t), Some(Need::Done));
}

fn finish(mut t: TerminalState) {
    for c in t.begin_shutdown() {
        c.wait();
    }
}

#[test]
fn revealing_in_a_hidden_panel_shows_it_focuses_the_terminal_and_clears_its_need() {
    let mut t = TerminalState::new();
    let a = start(&mut t);
    flag_done(&mut t);
    send(&mut t, M::Hide);
    assert!(!t.stored_panel().visible);
    t.reveal(a, Some(&scope()));
    assert!(t.stored_panel().visible && t.takes_keys(false));
    assert_eq!(focused_id(&t), a);
    assert_eq!(tab_need(&t), None);
    finish(t);
}

#[test]
fn revealing_a_terminal_in_a_pane_only_focuses_that_pane() {
    let mut t = TerminalState::new();
    let a = start(&mut t);
    send(&mut t, M::Split);
    let b = focused_id(&t);
    flag_done(&mut t);
    send(&mut t, M::Select(a));
    assert_eq!(focused_id(&t), a);
    let before = panes(&t);
    t.reveal(b, Some(&scope()));
    assert_eq!(focused_id(&t), b);
    assert_eq!(panes(&t), before, "the arrangement didn't change");
    assert_eq!(tab_need(&t), None);
    finish(t);
}

#[test]
fn revealing_a_strip_only_terminal_shows_it_alone_then_brings_back_its_own_split() {
    let mut t = TerminalState::new();
    let a = start(&mut t);
    flag_done(&mut t);
    // B takes A's Pane (A goes to the strip), then B | C split.
    let b = start(&mut t);
    flag_done(&mut t);
    send(&mut t, M::Split);
    let c = focused_id(&t);
    let split = panes(&t);
    assert_eq!(split, vec![Some(b), Some(c)]);

    // A has no split of its own: it shows alone and B | C is put away.
    t.reveal(a, Some(&scope()));
    assert_eq!(panes(&t), vec![Some(a)]);
    assert_eq!(focused_id(&t), a);
    assert_eq!(tab_need(&t), Some(Need::Done), "B still needs the person");

    // B comes back with its split, without taking over A's Pane.
    t.reveal(b, Some(&scope()));
    assert_eq!(panes(&t), split);
    assert_eq!(focused_id(&t), b);
    assert_eq!(tab_need(&t), None);
    finish(t);
}

#[test]
fn revealing_clears_the_need_even_when_the_pane_is_too_small_to_draw() {
    let mut t = TerminalState::new();
    let a = start(&mut t);
    flag_done(&mut t);
    send(&mut t, M::Hide);
    send(&mut t, M::Window(iced::Size::new(10.0, 10.0)));
    t.reveal(a, Some(&scope()));
    assert_eq!(tab_need(&t), None);
    assert_eq!(focused_id(&t), a);
    finish(t);
}

/// What Cmd+P does: the top Needs-you row of the list, revealed.
fn press_cmd_p(t: &mut TerminalState, tick: u64) -> Option<TerminalId> {
    let tabs = [(Scope::tab_n(1), "t".to_string())];
    let now = Instant::now() + Duration::from_secs(tick);
    t.refresh_list(&tabs, Some(Scope::tab_n(1)), now);
    let id = t.list().first_needing_you()?;
    t.reveal(id, Some(&scope()));
    t.refresh_list(&tabs, Some(Scope::tab_n(1)), now + Duration::from_millis(1));
    Some(id)
}

#[test]
fn cmd_p_walks_the_terminals_that_need_you_in_list_order_then_does_nothing() {
    let mut t = TerminalState::new();
    let a = start(&mut t);
    flag_done(&mut t);
    let b = start(&mut t);
    flag_done(&mut t);
    let tabs = [(Scope::tab_n(1), "t".to_string())];
    t.refresh_list(&tabs, Some(Scope::tab_n(1)), Instant::now());
    let needing = crate::terminal_list::Bucket::NeedsYou;
    let order: Vec<_> = t.list().rows.iter().filter(|r| r.bucket == needing).map(|r| r.id).collect();
    assert_eq!(order.len(), 2);
    assert!(order.contains(&a) && order.contains(&b));

    assert_eq!(press_cmd_p(&mut t, 1), Some(order[0]));
    assert_eq!(focused_id(&t), order[0]);
    assert_eq!(press_cmd_p(&mut t, 2), Some(order[1]));
    assert_eq!(focused_id(&t), order[1]);
    assert_eq!(press_cmd_p(&mut t, 3), None, "nothing is waiting any more");
    assert_eq!(focused_id(&t), order[1], "a no-op leaves the focus alone");
    finish(t);
}
