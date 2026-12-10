//! JRST-842: "Restart Terminals to update". The Host tells the app a newer Host
//! is waiting (`Event::UpdateWaiting`); the app offers the action only then.
//! Pure pieces: which Terminals the confirmation lists, and what an answer means.

use jait_proto::control::{ErrorCode, Outcome, Response, RosterEntry, TerminalState};

/// The chip's label.
pub const LABEL: &str = "Restart Terminals to update";

/// Names of the Open Terminals with a program running, for the confirmation.
pub fn busy_names(entries: &[RosterEntry]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.busy && e.state != TerminalState::Stopped)
        .map(|e| e.name.clone())
        .collect()
}

/// The confirmation's body.
pub fn confirm_body(busy: &[String]) -> String {
    match busy {
        [] => "Every Terminal will stop, then JAIT's Terminal helper updates. Terminals keep their names and Tabs and start again when you open them.".to_string(),
        [one] => format!("A program is still running in \"{one}\". Restarting will stop it, then JAIT's Terminal helper updates. Terminals keep their names and Tabs."),
        many => format!(
            "Programs are still running in {}. Restarting will stop them, then JAIT's Terminal helper updates. Terminals keep their names and Tabs.",
            many.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ")
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The Terminals stopped; the Host is upgrading (it may drop the link first).
    Started,
    /// A program is running: ask, then call again with `confirm`.
    NeedsConfirm,
    Failed(String),
}

pub fn answer(response: &Response) -> Answer {
    match &response.outcome {
        Outcome::Ok(_) => Answer::Started,
        Outcome::Err(e) if e.code == ErrorCode::NeedsConfirm => Answer::NeedsConfirm,
        // The upgrade already ran or was withdrawn: nothing to do.
        Outcome::Err(e) if e.code == ErrorCode::Refused => Answer::Started,
        Outcome::Err(e) => Answer::Failed(e.message.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn only_open_busy_terminals_are_listed() {
        let list = [
            entry("a", TerminalState::Working, true),
            entry("b", TerminalState::Idle, false),
            entry("c", TerminalState::Stopped, true),
        ];
        assert_eq!(busy_names(&list), vec!["a".to_string()]);
    }

    #[test]
    fn the_body_names_busy_terminals() {
        assert!(confirm_body(&[]).starts_with("Every Terminal"));
        assert!(confirm_body(&["x".into()]).contains("\"x\""));
        let two = confirm_body(&["x".into(), "y".into()]);
        assert!(two.contains("\"x\", \"y\""));
    }

    #[test]
    fn answers() {
        assert_eq!(answer(&Response::ok(1, &jait_proto::control::Done {})), Answer::Started);
        assert_eq!(answer(&Response::err(1, ErrorCode::NeedsConfirm, "busy")), Answer::NeedsConfirm);
        assert_eq!(answer(&Response::err(1, ErrorCode::Refused, "no update is waiting")), Answer::Started);
        assert_eq!(answer(&Response::err(1, ErrorCode::Internal, "boom")), Answer::Failed("boom".into()));
    }
}
