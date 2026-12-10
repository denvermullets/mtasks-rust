//! JRST-833: foreground pids of Host Terminals, for the Claude watcher's
//! `SetTerminals`. The pids live on the Host (its PTYs), so the app asks with
//! `Call::ForegroundPid`. There is no timer: a question goes out only when
//! the Host's roster changed (its status tick moves `busy`/`state` when a
//! program starts or ends in a Terminal), the set of open Terminals changed,
//! or the link came up, and never while one is still unanswered.
use std::collections::HashMap;

use jait_proto::control::{ForegroundPidResult, Outcome, Response, RosterEntry, TerminalState};

#[derive(Debug, Default)]
pub struct Foreground {
    /// Last answer: Host Terminal id -> foreground pid.
    pids: HashMap<String, i32>,
    /// What the unanswered question was asked for (revision, ids).
    in_flight: Option<(u64, Vec<String>)>,
    /// What the last answered question was asked for.
    asked: Option<(u64, Vec<String>)>,
}

/// The Host Terminals worth asking about: open (not Stopped), sorted.
pub fn open_ids(entries: &[RosterEntry]) -> Vec<String> {
    let mut ids: Vec<String> =
        entries.iter().filter(|e| e.state != TerminalState::Stopped).map(|e| e.terminal_id.clone()).collect();
    ids.sort();
    ids
}

impl Foreground {
    pub fn pids(&self) -> &HashMap<String, i32> {
        &self.pids
    }

    /// The ids to ask the Host about now, or `None` when nothing needs asking
    /// (link down, nothing open, a question already out, nothing changed).
    /// The caller sends it and the answer goes to [`answered`](Self::answered).
    pub fn wanted(&mut self, up: bool, revision: u64, ids: Vec<String>) -> Option<Vec<String>> {
        if !up || self.in_flight.is_some() {
            return None;
        }
        if ids.is_empty() {
            self.pids.clear();
            self.asked = None;
            return None;
        }
        let key = (revision, ids);
        if self.asked.as_ref() == Some(&key) {
            return None;
        }
        let ids = key.1.clone();
        self.in_flight = Some(key);
        Some(ids)
    }

    /// The Host's answer. True when the pids changed.
    pub fn answered(&mut self, response: &Response) -> bool {
        let asked = self.in_flight.take();
        let Outcome::Ok(_) = &response.outcome else {
            // Not asked again for the same roster; the next change retries.
            self.asked = asked;
            return false;
        };
        let Some(result) = response.result_as::<ForegroundPidResult>() else {
            self.asked = asked;
            return false;
        };
        let next: HashMap<String, i32> =
            result.terminals.into_iter().filter_map(|e| e.pid.map(|p| (e.terminal_id, p))).collect();
        self.asked = asked;
        let changed = next != self.pids;
        self.pids = next;
        changed
    }

    /// The link went away or came back: nothing known, nothing asked.
    pub fn reset(&mut self) {
        *self = Foreground::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::{ErrorCode, ForegroundEntry};

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn ok(pids: &[(&str, Option<i32>)]) -> Response {
        let terminals = pids.iter().map(|(t, p)| ForegroundEntry { terminal_id: t.to_string(), pid: *p }).collect();
        Response::ok(1, &ForegroundPidResult { terminals })
    }

    #[test]
    fn asks_once_per_roster_change_and_never_while_waiting() {
        let mut f = Foreground::default();
        assert_eq!(f.wanted(true, 1, ids(&["a"])), Some(ids(&["a"])));
        assert_eq!(f.wanted(true, 2, ids(&["a"])), None, "one question at a time");
        assert!(f.answered(&ok(&[("a", Some(10))])));
        assert_eq!(f.pids().get("a").copied(), Some(10));
        assert_eq!(f.wanted(true, 1, ids(&["a"])), None, "nothing changed");
        assert_eq!(f.wanted(true, 2, ids(&["a"])), Some(ids(&["a"])), "roster moved");
    }

    #[test]
    fn open_set_change_asks_again() {
        let mut f = Foreground::default();
        f.wanted(true, 1, ids(&["a"]));
        f.answered(&ok(&[("a", Some(10))]));
        assert_eq!(f.wanted(true, 1, ids(&["a", "b"])), Some(ids(&["a", "b"])));
    }

    #[test]
    fn down_or_empty_asks_nothing() {
        let mut f = Foreground::default();
        assert_eq!(f.wanted(false, 1, ids(&["a"])), None);
        assert_eq!(f.wanted(true, 1, vec![]), None);
    }

    #[test]
    fn a_failed_answer_is_not_retried_for_the_same_roster() {
        let mut f = Foreground::default();
        f.wanted(true, 1, ids(&["a"]));
        let err = Response::err(1, ErrorCode::Internal, "boom");
        assert!(!f.answered(&err));
        assert_eq!(f.wanted(true, 1, ids(&["a"])), None);
    }

    #[test]
    fn stopped_terminals_have_no_pid_and_an_unchanged_answer_is_quiet() {
        let mut f = Foreground::default();
        f.wanted(true, 1, ids(&["a", "b"]));
        assert!(f.answered(&ok(&[("a", Some(10)), ("b", None)])));
        assert_eq!(f.pids().get("b").copied(), None);
        f.wanted(true, 2, ids(&["a", "b"]));
        assert!(!f.answered(&ok(&[("a", Some(10)), ("b", None)])));
    }

    #[test]
    fn reset_forgets() {
        let mut f = Foreground::default();
        f.wanted(true, 1, ids(&["a"]));
        f.answered(&ok(&[("a", Some(10))]));
        f.reset();
        assert_eq!(f.pids().get("a").copied(), None);
        assert!(f.wanted(true, 1, ids(&["a"])).is_some());
    }

    #[test]
    fn open_ids_skip_stopped_and_sort() {
        let e = |id: &str, state| RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: None,
            state,
            busy: false,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        };
        let v = open_ids(&[e("b", TerminalState::Idle), e("a", TerminalState::Working), e("c", TerminalState::Stopped)]);
        assert_eq!(v, ids(&["a", "b"]));
    }
}
