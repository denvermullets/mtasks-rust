//! Attention signals from real output: program status (OSC 7501), desktop
//! notifications (OSC 9) and the bell reach `take_signals`, hidden or not
//! (ported from the app's `src/terminal/tests/attention.rs`).
mod common;
use common::*;
use jait_term::{BlockKind, ProgramState, Signal, SpawnConfig};
use std::time::Duration;

fn script(cmd: &str) -> SpawnConfig {
    let mut cfg = sh_config("t1");
    cfg.program = Some(("/bin/sh".into(), vec!["-c".into(), cmd.into()]));
    cfg
}

#[test]
fn status_reports_notifications_and_bells_come_through_in_order() {
    // `title` and `msg` are base64 ("Fix login", "Apply?"), as the protocol has it.
    let r = Rig::spawn(script(
        r"printf '\033]7501;state=blocked:kind=permission:app=claude-code:title=Rml4IGxvZ2lu:msg=QXBwbHk/\033\\'; \
          printf '\033]9;Build done\007'; printf '\007'; sleep 30",
    ));
    let got = r.wait_signals(3);
    assert_eq!(
        got,
        [
            Signal::Status {
                state: ProgramState::Blocked(BlockKind::Permission),
                app: "claude-code".into(),
                title: "Fix login".into(),
                message: "Apply?".into(),
            },
            Signal::Notification { title: String::new(), body: "Build done".into() },
            Signal::Bell,
        ]
    );
    assert!(r.engine.take_signals().is_empty(), "taken once");
    r.finish();
}

#[test]
fn a_hidden_terminal_still_wakes_the_ui_for_a_signal() {
    let r = Rig::spawn(script(r"sleep 1; printf '\033]7501;state=done\033\\'; sleep 30"));
    r.set_visible(false);
    std::thread::sleep(Duration::from_millis(300));
    r.ack_wake();
    let before = r.wakes();
    let got = r.wait_signals(1);
    assert!(matches!(&got[0], Signal::Status { state: ProgramState::Done, .. }));
    assert!(r.wakes() > before, "the UI was woken");
    r.finish();
}

#[test]
fn the_terminal_answers_the_program_status_probe() {
    // Claude Code asks `OSC 7501 ; ?` at startup and only reports status
    // when the terminal answers. Read the answer back and show it with ESC
    // spelled `E`.
    let r = Rig::spawn(script(
        r"stty -echo; printf '\033]7501;?\033\\'; IFS= read -r -t 3 -d '\' reply; \
          printf 'reply:%s\n' $(printf '%s' $reply | tr '\033' E); sleep 30",
    ));
    r.wait_for_secs(10, "the probe's answer", |f| {
        f.lines().iter().any(|l| l.starts_with("reply:E]7501;?") && l.contains("blocked"))
    });
    r.finish();
}

#[test]
fn a_status_report_is_kept_with_its_pgid_until_the_program_ends() {
    let r = Rig::spawn(sh_config("t1"));
    r.wait_for("a prompt", |f| f.lines().iter().any(|l| l.contains('$')));
    assert_eq!(r.engine.report(), None);
    // A child of the shell: its own process group, in the foreground.
    r.type_line(r#"sh -c 'printf "\033]7501;state=working:app=claude-code:title=Rml4\033\\\\"; sleep 3'"#);
    let rep = r.wait_report(true).unwrap();
    assert_eq!(rep.state, ProgramState::Working);
    assert_eq!(rep.app, "claude-code");
    assert_eq!(rep.title, "Fix");
    assert!(rep.pgid > 0 && rep.pgid != r.pid() as i32, "the program's group, not the shell's");
    // The program ends and the shell is back in the foreground: the report is gone.
    assert_eq!(r.wait_report(false), None);
    r.finish();
}

#[test]
fn a_clear_report_drops_the_stored_one() {
    let r = Rig::spawn(script(
        r"printf '\033]7501;state=working\033\\'; sleep 1; printf '\033]7501;state=clear\033\\'; sleep 30",
    ));
    r.wait_report(true);
    assert_eq!(r.wait_report(false), None);
    r.finish();
}
