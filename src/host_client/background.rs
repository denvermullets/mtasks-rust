//! Settings: "Keep Terminals running in the background" and "Stop all
//! Terminals" (JRST-837). Everything here is plain; the one call into macOS
//! sits behind `login_item::LoginItems`.

use jait_proto::control::{Outcome, Response, RosterEntry, StopAllResult, TerminalState};

use super::login_item::{Answer, Status};

/// What flipping the toggle does to the Login Item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Register,
    Unregister,
    /// An unbundled build has no Login Item; only the saved answer changes.
    ConfigOnly,
}

pub fn switch(bundled: bool, on: bool) -> Switch {
    match (bundled, on) {
        (false, _) => Switch::ConfigOnly,
        (true, true) => Switch::Register,
        (true, false) => Switch::Unregister,
    }
}

/// Whether the toggle reads on. A bundled build asks macOS, so a change made in
/// System Settings shows (awaiting approval reads off: that is how turning the
/// item off there looks). Otherwise the saved answer.
pub fn shown_on(answer: Answer, status: Option<Status>) -> bool {
    match status {
        Some(s) => s == Status::Enabled,
        None => answer == Answer::Allowed,
    }
}

/// The Open Terminals a bulk action would end.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Open {
    pub count: usize,
    /// Names of the ones with a program running.
    pub busy: Vec<String>,
}

pub fn open_terminals(entries: &[RosterEntry]) -> Open {
    let mut open = Open::default();
    for e in entries.iter().filter(|e| e.state != TerminalState::Stopped) {
        open.count += 1;
        if e.busy {
            open.busy.push(e.name.clone());
        }
    }
    open
}

fn terminals(n: usize) -> String {
    if n == 1 {
        "1 Terminal".into()
    } else {
        format!("{n} Terminals")
    }
}

fn busy_lines(open: &Open) -> String {
    if open.busy.is_empty() {
        return String::new();
    }
    let names: Vec<String> = open.busy.iter().map(|n| format!("\"{n}\"")).collect();
    format!("\n\nPrograms are still running in: {}.", names.join(", "))
}

/// Body of the Stop all Terminals confirmation: lists the Busy ones.
pub fn stop_all_body(open: &Open) -> String {
    format!("This ends {}.{}", terminals(open.count), busy_lines(open))
}

/// Body of the confirmation before a toggle that replaces the running Host,
/// which ends its Terminals. `None` when nothing is open.
pub fn switch_body(open: &Open, on: bool) -> Option<String> {
    if open.count == 0 {
        return None;
    }
    let what = if on {
        "Moving to the background helper restarts the Terminal host"
    } else {
        "Turning this off stops the background helper"
    };
    Some(format!("{what}, which ends {}.{}", terminals(open.count), busy_lines(open)))
}

/// The count from a Stop all answer, or the reason it failed.
pub fn stopped(response: &Response) -> Result<usize, String> {
    match &response.outcome {
        Outcome::Ok(_) => response
            .result_as::<StopAllResult>()
            .map(|r| r.stopped)
            .ok_or_else(|| "unreadable answer".to_string()),
        Outcome::Err(e) => Err(e.message.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::ErrorCode;

    fn entry(name: &str, state: TerminalState, busy: bool) -> RosterEntry {
        RosterEntry {
            terminal_id: name.into(),
            name: name.into(),
            tab_id: None,
            state,
            busy,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    #[test]
    fn unbundled_builds_only_change_the_answer() {
        assert_eq!(switch(false, true), Switch::ConfigOnly);
        assert_eq!(switch(false, false), Switch::ConfigOnly);
        assert_eq!(switch(true, true), Switch::Register);
        assert_eq!(switch(true, false), Switch::Unregister);
    }

    #[test]
    fn the_toggle_follows_macos_when_it_can_and_the_answer_otherwise() {
        assert!(shown_on(Answer::Declined, Some(Status::Enabled)));
        assert!(!shown_on(Answer::Allowed, Some(Status::RequiresApproval)));
        assert!(!shown_on(Answer::Allowed, Some(Status::NotRegistered)));
        assert!(shown_on(Answer::Allowed, None));
        assert!(!shown_on(Answer::Unasked, None));
        assert!(!shown_on(Answer::Declined, None));
    }

    #[test]
    fn open_counts_everything_not_stopped_and_names_the_busy() {
        let o = open_terminals(&[
            entry("a", TerminalState::Idle, false),
            entry("b", TerminalState::Working, true),
            entry("c", TerminalState::Stopped, false),
            entry("d", TerminalState::NeedsYou, true),
        ]);
        assert_eq!(o, Open { count: 3, busy: vec!["b".into(), "d".into()] });
    }

    #[test]
    fn the_stop_all_confirmation_lists_the_busy_ones() {
        let body = stop_all_body(&Open { count: 2, busy: vec!["build".into()] });
        assert!(body.contains("2 Terminals") && body.contains("\"build\""));
        assert_eq!(stop_all_body(&Open { count: 1, busy: vec![] }), "This ends 1 Terminal.");
    }

    #[test]
    fn switching_warns_only_when_terminals_are_open() {
        assert_eq!(switch_body(&Open::default(), true), None);
        let w = switch_body(&Open { count: 1, busy: vec!["x".into()] }, false).unwrap();
        assert!(w.contains("\"x\""));
    }

    #[test]
    fn the_answer_gives_a_count_or_a_reason() {
        assert_eq!(stopped(&Response::ok(1, &StopAllResult { stopped: 3 })), Ok(3));
        assert_eq!(stopped(&Response::err(1, ErrorCode::Internal, "boom")), Err("boom".into()));
    }
}
