//! Pure Rails reporter decision (JRST-860, JRST-861).
//!
//! A pure function from the Host's state plus timing inputs to "send now /
//! wait until T / nothing", and the report body (ADR 0012). No HTTP, no clock
//! reads: `now` is an input, in milliseconds on any monotonic clock the caller
//! picks. The body carries ids and states only, never names, working
//! directories, Tabs or the Mac's name.
//!
//! JRST-861 extends [`Inputs`] (and [`State`]) with heartbeat, the 2-minute
//! input rule, and asleep / offline; `Inputs` and `State` implement
//! `Default`, so adding fields is non-breaking for callers that use
//! `..Default::default()`.

use jait_proto::control::TerminalState;
use jait_proto::hello::ProtocolVersion;
use serde::Serialize;

/// Milliseconds on a monotonic clock chosen by the caller.
pub type Millis = u64;

/// Changes are coalesced over this long (ADR 0012).
pub const COALESCE_MS: Millis = 5_000;

/// A Terminal's state as Rails sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportedState {
    NeedsYou,
    Working,
    Idle,
    Stopped,
}

impl From<TerminalState> for ReportedState {
    fn from(s: TerminalState) -> Self {
        match s {
            TerminalState::NeedsYou => Self::NeedsYou,
            TerminalState::Working => Self::Working,
            TerminalState::Idle | TerminalState::Unknown => Self::Idle,
            TerminalState::Stopped => Self::Stopped,
        }
    }
}

/// The Host's reported status. JRST-861 adds `Asleep` and `Offline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Online,
}

/// One Terminal in the report: id and state only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportedTerminal {
    pub id: String,
    pub state: ReportedState,
}

/// The report body (`PUT /api/v1/hosts/:id/state`). A full snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub host_id: String,
    pub protocol: ProtocolVersion,
    pub status: Status,
    /// Sorted by id so equal states give equal bodies.
    pub terminals: Vec<ReportedTerminal>,
    /// Terminal ids the Host decided to notify about.
    pub notify: Vec<String>,
}

impl Report {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("report serialises")
    }
}

/// What the Host knows right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    pub host_id: String,
    pub protocol: ProtocolVersion,
    pub status: Status,
    /// Every Terminal's id and state (any order).
    pub terminals: Vec<ReportedTerminal>,
    /// Terminal ids the Host decided to notify about since the last call.
    /// Accumulated until the next send.
    pub notify: Vec<String>,
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            host_id: String::new(),
            protocol: ProtocolVersion::CURRENT,
            status: Status::default(),
            terminals: Vec::new(),
            notify: Vec::new(),
        }
    }
}

/// What the reporter remembers between calls. Start with `State::default()`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// Terminals as of the last send (sorted); `None` before the first send.
    last_sent: Option<Vec<ReportedTerminal>>,
    /// When the oldest unsent change was first seen.
    dirty_since: Option<Millis>,
    /// Notify ids waiting for the next send.
    pending_notify: Vec<String>,
}

/// What to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to report.
    Nothing,
    /// Not yet: call again at (or after) this time.
    Wait { until: Millis },
    /// Send this body now.
    Send(Report),
}

/// Decide what to do. Returns the next state alongside the decision; the
/// caller keeps it and passes it back. Call on every Host change and when a
/// `Wait` deadline passes.
///
/// A change is sent [`COALESCE_MS`] after the first unsent change, so several
/// changes inside the window make one send. A Terminal moving into Needs you,
/// or a non-empty `notify`, sends at once.
pub fn decide(prev: &State, inputs: &Inputs, now: Millis) -> (State, Decision) {
    let mut next = prev.clone();
    for id in &inputs.notify {
        if !next.pending_notify.contains(id) {
            next.pending_notify.push(id.clone());
        }
    }

    let mut terminals = inputs.terminals.clone();
    terminals.sort_by(|a, b| a.id.cmp(&b.id));

    let changed = next.last_sent.as_ref() != Some(&terminals);
    if !changed && next.pending_notify.is_empty() {
        next.dirty_since = None;
        return (next, Decision::Nothing);
    }

    // The first report has nothing to coalesce with, so it goes at once.
    let send_now = next.last_sent.is_none()
        || !next.pending_notify.is_empty()
        || moved_into_needs_you(&next.last_sent, &terminals);
    let since = *next.dirty_since.get_or_insert(now);
    let due = since.saturating_add(COALESCE_MS);
    if !send_now && now < due {
        return (next, Decision::Wait { until: due });
    }

    let report = Report {
        host_id: inputs.host_id.clone(),
        protocol: inputs.protocol,
        status: inputs.status,
        terminals: terminals.clone(),
        notify: std::mem::take(&mut next.pending_notify),
    };
    next.last_sent = Some(terminals);
    next.dirty_since = None;
    (next, Decision::Send(report))
}

/// A Terminal that is Needs you now and was not at the last send (including
/// a new Terminal, or the very first report).
fn moved_into_needs_you(last: &Option<Vec<ReportedTerminal>>, now: &[ReportedTerminal]) -> bool {
    now.iter().filter(|t| t.state == ReportedState::NeedsYou).any(|t| {
        !last.as_ref().is_some_and(|l| {
            l.iter().any(|p| p.id == t.id && p.state == ReportedState::NeedsYou)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ReportedState::*;

    fn t(id: &str, state: ReportedState) -> ReportedTerminal {
        ReportedTerminal { id: id.into(), state }
    }

    fn inputs(terms: &[(&str, ReportedState)]) -> Inputs {
        Inputs {
            host_id: "host-1".into(),
            terminals: terms.iter().map(|(i, s)| t(i, *s)).collect(),
            ..Default::default()
        }
    }

    fn sent(d: &Decision) -> &Report {
        match d {
            Decision::Send(r) => r,
            other => panic!("expected Send, got {other:?}"),
        }
    }

    /// A baseline already sent, so later steps are plain changes.
    fn baseline() -> (State, Inputs) {
        let base = inputs(&[("a", Idle), ("b", Working)]);
        let (st, d) = decide(&State::default(), &base, 0);
        assert!(matches!(d, Decision::Send(_)));
        (st, base)
    }

    #[test]
    fn one_change_sends_after_five_seconds() {
        let (st, _) = baseline();
        let changed = inputs(&[("a", Working), ("b", Working)]);
        let (st, d) = decide(&st, &changed, 1_000);
        assert_eq!(d, Decision::Wait { until: 6_000 });
        let (st, d) = decide(&st, &changed, 5_999);
        assert_eq!(d, Decision::Wait { until: 6_000 });
        let (st, d) = decide(&st, &changed, 6_000);
        assert_eq!(sent(&d).terminals[0], t("a", Working));
        assert_eq!(decide(&st, &changed, 6_001).1, Decision::Nothing);
    }

    #[test]
    fn several_changes_in_the_window_make_one_send() {
        let (st, _) = baseline();
        let c1 = inputs(&[("a", Working), ("b", Working)]);
        let c2 = inputs(&[("a", Working), ("b", Idle)]);
        let c3 = inputs(&[("a", Idle), ("b", Idle)]);
        let (st, d1) = decide(&st, &c1, 1_000);
        let (st, d2) = decide(&st, &c2, 3_000);
        let (st, d3) = decide(&st, &c3, 5_000);
        assert_eq!(d1, Decision::Wait { until: 6_000 });
        assert_eq!(d2, Decision::Wait { until: 6_000 }); // window not extended
        assert_eq!(d3, Decision::Wait { until: 6_000 });
        let (st, d4) = decide(&st, &c3, 6_000);
        assert_eq!(sent(&d4).terminals, vec![t("a", Idle), t("b", Idle)]);
        assert_eq!(decide(&st, &c3, 20_000).1, Decision::Nothing);
    }

    #[test]
    fn a_change_that_reverts_sends_nothing() {
        let (st, base) = baseline();
        let (st, _) = decide(&st, &inputs(&[("a", Working), ("b", Working)]), 1_000);
        assert_eq!(decide(&st, &base, 2_000).1, Decision::Nothing);
    }

    #[test]
    fn a_move_into_needs_you_sends_now() {
        let (st, _) = baseline();
        let (_, d) = decide(&st, &inputs(&[("a", NeedsYou), ("b", Working)]), 100);
        assert_eq!(sent(&d).terminals[0], t("a", NeedsYou));
    }

    #[test]
    fn needs_you_flushes_earlier_pending_changes_too() {
        let (st, _) = baseline();
        let (st, d) = decide(&st, &inputs(&[("a", Idle), ("b", Idle)]), 1_000);
        assert!(matches!(d, Decision::Wait { .. }));
        let now_state = inputs(&[("a", Idle), ("b", NeedsYou)]);
        let (st, d) = decide(&st, &now_state, 2_000);
        assert_eq!(sent(&d).terminals, vec![t("a", Idle), t("b", NeedsYou)]);
        assert_eq!(decide(&st, &now_state, 9_000).1, Decision::Nothing);
    }

    #[test]
    fn staying_in_needs_you_is_not_a_move() {
        let (st, d) = decide(&State::default(), &inputs(&[("a", NeedsYou)]), 0);
        assert!(matches!(d, Decision::Send(_)));
        let (st, d) = decide(&st, &inputs(&[("a", NeedsYou), ("b", Idle)]), 10);
        assert_eq!(d, Decision::Wait { until: 5_010 });
        // Leaving Needs you is coalesced too.
        let (_, d) = decide(&st, &inputs(&[("a", Idle), ("b", Idle)]), 20);
        assert_eq!(d, Decision::Wait { until: 5_010 });
    }

    #[test]
    fn first_call_sends_now_even_with_no_terminals() {
        let (_, d) = decide(&State::default(), &inputs(&[]), 0);
        assert!(sent(&d).terminals.is_empty());
    }

    #[test]
    fn body_has_only_ids_and_states() {
        let mut i = inputs(&[("t-2", Idle), ("t-1", NeedsYou), ("t-3", Stopped)]);
        i.notify = vec!["t-1".into()];
        let (_, d) = decide(&State::default(), &i, 0);
        let json: serde_json::Value = serde_json::from_str(&sent(&d).to_json()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "host_id": "host-1",
                "protocol": {"major": 1, "minor": 0},
                "status": "online",
                "terminals": [
                    {"id": "t-1", "state": "needs_you"},
                    {"id": "t-2", "state": "idle"},
                    {"id": "t-3", "state": "stopped"},
                ],
                "notify": ["t-1"],
            })
        );
    }

    #[test]
    fn notify_lists_only_terminals_the_host_decided_to_notify() {
        // t-1 moves into Needs you but the Host decided not to notify.
        let first = inputs(&[("t-1", NeedsYou), ("t-2", Idle)]);
        let (st, d) = decide(&State::default(), &first, 0);
        assert!(sent(&d).notify.is_empty());
        // A later notify ships once, even if it arrives during a wait.
        let mut i = inputs(&[("t-1", NeedsYou), ("t-2", Working)]);
        let (st, d) = decide(&st, &i, 10);
        assert!(matches!(d, Decision::Wait { .. }));
        i.notify = vec!["t-2".into()];
        let (st, d) = decide(&st, &i, 20);
        assert_eq!(sent(&d).notify, vec!["t-2".to_string()]);
        i.notify.clear();
        assert_eq!(decide(&st, &i, 30).1, Decision::Nothing);
    }
}
