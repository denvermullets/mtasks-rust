//! JRST-845: Terminals the Host's crash ended (ADR 0008). The Host marks a
//! Stopped Terminal `ended`; the app does not start it silently on show, it
//! says so on the Pane and waits for Restart. Plain data, unit-tested.

use std::collections::HashSet;

use jait_proto::control::{EndedReason, RosterEntry, TerminalState};

/// What the Pane says over a Terminal a crash ended.
pub const MESSAGE: &str = "Ended because the Terminal host stopped unexpectedly";

/// What the Pane says over a Terminal whose shell exited by itself (JRST-869).
pub const EXITED_MESSAGE: &str = "Shell exited";

/// What the Pane says over a Terminal the Host could only send as a VT
/// re-emit, because this app cannot read its snapshot format (JRST-814).
pub const UPDATE_MESSAGE: &str = "Update JAIT: this Terminal host is newer than this app";

/// Whether the Host marks this Terminal as ended by a crash and not started since.
/// (A reason this app does not know counts as a crash: the Terminal is not
/// started silently either way.)
pub fn crashed(entry: &RosterEntry) -> bool {
    entry.state == TerminalState::Stopped && entry.ended.is_some_and(|r| r != EndedReason::Exited)
}

/// Whether the Terminal's shell exited by itself and nobody restarted it. The
/// Host keeps its last screen, so it is still attached and drawn.
pub fn exited(entry: &RosterEntry) -> bool {
    entry.state == TerminalState::Stopped && entry.ended == Some(EndedReason::Exited)
}

/// The Host ids of the Terminals whose shell exited by itself.
pub fn exited_keys(entries: &[RosterEntry]) -> HashSet<String> {
    entries.iter().filter(|e| exited(e)).map(|e| e.terminal_id.clone()).collect()
}

/// The Host ids of the Terminals a crash ended.
pub fn crashed_keys(entries: &[RosterEntry]) -> HashSet<String> {
    entries.iter().filter(|e| crashed(e)).map(|e| e.terminal_id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, state: TerminalState, ended: Option<EndedReason>) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: None,
            state,
            busy: false,
            input_holder: None,
            ended,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    #[test]
    fn only_a_stopped_terminal_marked_ended_counts() {
        let list = [
            entry("a", TerminalState::Stopped, Some(EndedReason::HostCrashed)),
            entry("b", TerminalState::Stopped, None),
            entry("c", TerminalState::Idle, Some(EndedReason::HostCrashed)),
        ];
        assert_eq!(crashed_keys(&list), HashSet::from(["a".to_string()]));
    }

    #[test]
    fn a_shell_that_exited_is_not_a_crash_and_the_reverse() {
        let list = [
            entry("a", TerminalState::Stopped, Some(EndedReason::Exited)),
            entry("b", TerminalState::Stopped, Some(EndedReason::HostCrashed)),
            entry("c", TerminalState::Idle, Some(EndedReason::Exited)),
            entry("d", TerminalState::Stopped, Some(EndedReason::Unknown)),
        ];
        assert_eq!(exited_keys(&list), HashSet::from(["a".to_string()]));
        assert_eq!(crashed_keys(&list), HashSet::from(["b".to_string(), "d".to_string()]));
    }
}
