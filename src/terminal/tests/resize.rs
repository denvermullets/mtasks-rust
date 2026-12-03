//! A PTY takes the size of the pane showing it (JRST-373).
use super::*;

#[test]
fn stty_size_reports_the_size_the_pane_asked_for() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    type_line(&t, id, "stty size");
    wait_for(&t, id, "the spawn size", |f| f.contains_line("40 200"));
    t.resize(id, 100, 30, 8.0, 16.0);
    type_line(&t, id, "stty size");
    let f = wait_for(&t, id, "the new size", |f| f.contains_line("30 100"));
    assert_eq!((f.cols, f.rows.len()), (100, 30), "the grid follows the PTY");
    close_all(t);
}

#[test]
fn the_shell_reflows_to_the_new_width() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    t.resize(id, 20, 10, 8.0, 16.0);
    type_line(&t, id, "echo aaaaaaaaaabbbbbbbbbbcccccccccc");
    let f = wait_for(&t, id, "a wrapped line", |f| f.lines().iter().any(|l| l == "cccccccccc"));
    assert!(f.lines().iter().all(|l| l.chars().count() <= 20));
    close_all(t);
}

#[test]
fn resizing_during_a_flood_leaves_the_terminal_working() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    // Small on purpose: a debug build parses about 1,300 lines a second.
    type_line(&t, id, "seq 1 2000");
    for i in 0..30u16 {
        let (cols, rows) = if i % 2 == 0 { (60 + i, 20) } else { (90, 15 + i % 7) };
        t.resize(id, cols, rows, 8.0, 16.0);
        std::thread::sleep(Duration::from_millis(5));
    }
    t.resize(id, 120, 30, 8.0, 16.0);
    type_line(&t, id, "echo after$((6*7))");
    let f = wait_for(&t, id, "output after the flood", |f| f.contains_line("after42"));
    assert!(!f.dead && !f.exited);
    assert_eq!((f.cols, f.rows.len()), (120, 30));
    close_all(t);
}

// A drag holds resizes back; ending it applies the final size once (JRST-593).

fn size_is(t: &Terminals, id: TerminalId, want: &str) {
    type_line(t, id, "stty size");
    wait_for(t, id, "stty size output", |f| f.contains_line(want));
}

#[test]
fn a_held_resize_sends_nothing_however_many_there_are() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    t.begin_drag();
    for i in 0..10u16 {
        t.resize(id, 60 + i, 20 + i, 8.0, 16.0);
    }
    size_is(&t, id, "40 200");
    close_all(t);
}

#[test]
fn ending_a_drag_applies_the_final_size_once() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    t.begin_drag();
    t.resize(id, 60, 20, 8.0, 16.0);
    t.resize(id, 100, 30, 8.0, 16.0);
    t.end_drag();
    size_is(&t, id, "30 100");
    let f = wait_for(&t, id, "the new grid", |f| f.cols == 100 && f.rows.len() == 30);
    assert!(!f.dead);
    close_all(t);
}

#[test]
fn a_drag_with_several_resizes_sends_one_winch() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    type_line(&t, id, "trap 'echo winch' WINCH; echo armed$((6*7))");
    wait_for(&t, id, "the trap set", |f| f.contains_line("armed42"));
    t.begin_drag();
    for i in 0..5u16 {
        t.resize(id, 100 + i, 30, 8.0, 16.0);
    }
    t.end_drag();
    let winches = |f: &Frame| f.lines().iter().filter(|l| l.ends_with("winch") && !l.contains("trap")).count();
    wait_for(&t, id, "a winch", |f| winches(f) > 0);
    std::thread::sleep(Duration::from_millis(500));
    let f = t.frame(id).unwrap();
    assert_eq!(winches(&f), 1);
    close_all(t);
}

#[test]
fn a_terminal_that_ends_at_its_starting_size_gets_no_resize() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    t.begin_drag();
    t.resize(id, 60, 20, 8.0, 16.0);
    t.resize(id, 200, 40, 8.0, 16.0);
    t.end_drag();
    size_is(&t, id, "40 200");
    close_all(t);
}

#[test]
fn only_terminals_whose_size_changed_are_resized() {
    let mut t = terminals();
    let a = t.spawn(sh_config("t1")).unwrap();
    let b = t.spawn(sh_config("t1")).unwrap();
    t.begin_drag();
    t.resize(a, 90, 25, 8.0, 16.0);
    t.resize(b, 200, 40, 8.0, 16.0);
    t.end_drag();
    size_is(&t, a, "25 90");
    size_is(&t, b, "40 200");
    close_all(t);
}

#[test]
fn resizes_apply_at_once_when_no_drag_is_on_and_after_one_ends() {
    let mut t = terminals();
    let id = t.spawn(sh_config("t1")).unwrap();
    assert!(!t.is_dragging());
    t.end_drag(); // ending with no drag is harmless
    t.resize(id, 100, 30, 8.0, 16.0);
    size_is(&t, id, "30 100");
    t.begin_drag();
    assert!(t.is_dragging());
    t.end_drag();
    t.resize(id, 80, 24, 8.0, 16.0);
    size_is(&t, id, "24 80");
    close_all(t);
}
