//! Keys and paste reaching a real shell (JRST-380, 381, 382), ported from the app's
//! `src/terminal/tests/keys.rs`. The app-level key routing (`route`) is not here.
mod common;
use common::*;
use jait_term::{KeyInput, KeyMods, TermKey};
use std::time::Duration;

fn ctrl(c: char) -> KeyInput {
    KeyInput {
        key: TermKey::Char(c),
        mods: KeyMods { ctrl: true, ..KeyMods::default() },
        text: None,
        option_as_alt: true,
    }
}

fn alt(c: char) -> KeyInput {
    KeyInput {
        key: TermKey::Char(c),
        mods: KeyMods { alt: true, ..KeyMods::default() },
        text: Some(c.to_string()),
        option_as_alt: true,
    }
}

#[test]
fn ctrl_c_interrupts_a_running_program() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("echo started; sleep 60");
    r.wait_for("started", |f| f.contains_line("started"));
    r.send_key(ctrl('c'));
    r.type_line("echo $((20+22))");
    r.wait_for("42 before the sleep ends", |f| f.contains_line("42"));
    r.finish();
}

/// What `cat -v` echoes for one key followed by Enter.
fn cat_v_shows(key: KeyInput) -> String {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("stty -icanon -echo -isig; cat -v");
    // stty can discard input typed before it ran; let cat start first.
    std::thread::sleep(Duration::from_millis(700));
    r.send_key(key);
    r.send_key(enter());
    let f = r.wait_for("echoed key", |f| f.lines().iter().any(|l| l.starts_with('^')));
    let line = f.lines().into_iter().find(|l| l.starts_with('^')).unwrap();
    r.finish();
    line
}

#[test]
fn control_and_alt_keys_reach_the_shell_as_control_and_escape_sequences() {
    assert_eq!(cat_v_shows(ctrl('u')), "^U");
    assert_eq!(cat_v_shows(ctrl('a')), "^A");
    assert_eq!(cat_v_shows(alt('b')), "^[b");
    assert_eq!(cat_v_shows(alt('f')), "^[f");
}

#[test]
fn a_paste_reaches_the_shell() {
    let r = Rig::spawn(sh_config("t1"));
    r.paste("echo pasted-$((6*7))\n");
    r.wait_for("pasted output", |f| f.contains_line("pasted-42"));
    r.finish();
}

#[test]
fn a_paste_is_bracketed_once_the_program_asks_for_it() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("stty -icanon -echo; printf '\\033[?2004h'; cat -v");
    std::thread::sleep(Duration::from_millis(700));
    r.paste("one\ntwo");
    let f = r.wait_for("bracketed paste", |f| f.lines().iter().any(|l| l.contains("^[[200~one")));
    assert!(f.lines().iter().any(|l| l.contains("two^[[201~")), "{:?}", f.lines());
    r.finish();
}

#[test]
fn an_empty_paste_still_brackets_so_the_program_can_read_an_image() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("stty -icanon -echo; printf '\\033[?2004h'; cat -v");
    std::thread::sleep(Duration::from_millis(700));
    r.paste("");
    r.wait_for("empty bracketed paste", |f| f.lines().iter().any(|l| l.contains("^[[200~^[[201~")));
    r.finish();
}

#[test]
fn a_job_keeps_running_while_the_terminal_is_hidden() {
    let r = Rig::spawn(sh_config("t1"));
    r.type_line("sleep 1; echo job-finished");
    r.set_visible(false);
    std::thread::sleep(Duration::from_millis(2500));
    r.set_visible(true);
    r.wait_for("the job's output on return", |f| f.contains_line("job-finished"));
    r.finish();
}
