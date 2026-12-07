//! JRST-845: Terminals the Host's crash ended (ADR 0008). The Host marks a
//! Stopped Terminal `ended`; the app does not start it silently on show, it
//! says so on the Pane and waits for Restart. Plain data, unit-tested.

use std::collections::HashSet;

use jait_proto::control::{RosterEntry, TerminalState};

/// What the Pane says over a Terminal a crash ended.
pub const MESSAGE: &str = "Ended because the Terminal host stopped unexpectedly";

/// Whether the Host marks this Terminal as ended by a crash and not started since.
pub fn crashed(entry: &RosterEntry) -> bool {
    entry.state == TerminalState::Stopped && entry.ended.is_some()
}

/// The Host ids of the Terminals a crash ended.
pub fn crashed_keys(entries: &[RosterEntry]) -> HashSet<String> {
    entries.iter().filter(|e| crashed(e)).map(|e| e.terminal_id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::EndedReason;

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
}
