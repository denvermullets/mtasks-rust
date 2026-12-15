//! Pure Rails reporter decision (JRST-860, JRST-861).
//!
//! A pure function from the Host's state plus timing inputs to "send now /
//! wait until T / nothing", and the report body (ADR 0012). No HTTP, no clock
//! reads: `now` is an input, in milliseconds on any monotonic clock the caller
//! picks. The body carries ids and states only, never names, working
//! directories, Tabs or the Mac's name.
//!
//! JRST-861 extends [`Inputs`] (and [`State`]) with heartbeat, the 2-minute
//! input rule (now a grace period, see [`ACK_GRACE_MS`]), and asleep /
//! offline; `Inputs` and `State` implement
//! `Default`, so adding fields is non-breaking for callers that use
//! `..Default::default()`.

use jait_proto::control::TerminalState;
use jait_proto::hello::ProtocolVersion;
use serde::Serialize;

/// Milliseconds on a monotonic clock chosen by the caller.
pub type Millis = u64;

/// Changes are coalesced over this long (ADR 0012).
pub const COALESCE_MS: Millis = 5_000;

/// With nothing else to say, report this often so Rails knows the Host is up.
pub const HEARTBEAT_MS: Millis = 600_000;

/// The Mac had user input within this long: the person is at it.
pub const INPUT_QUIET_MS: Millis = 120_000;

/// A notify that arrives while the person is at the Mac is held this long,
/// so they can deal with the Terminal there first. If it is still Needs you
/// when the grace ends (nobody acknowledged it), it is sent; if it left Needs
/// you, it is dropped.
pub const ACK_GRACE_MS: Millis = 60_000;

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

/// The Host's reported status. `Asleep` (system sleep) and `Offline` (clean
/// exit) are best effort. Any change of status is sent at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Online,
    Asleep,
    Offline,
}

/// One Terminal in the report: id and state only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportedTerminal {
    pub id: String,
    pub state: ReportedState,
}

/// The report body (`PUT /api/v1/hosts/:id/state`). A full snapshot. Rails
/// refuses any key it does not know, so the fields here are exactly its
/// `host_id protocol_version status terminals notify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub host_id: String,
    /// The protocol major: Rails keeps one positive integer.
    #[serde(rename = "protocol_version", serialize_with = "major_only")]
    pub protocol: ProtocolVersion,
    pub status: Status,
    /// Sorted by id so equal states give equal bodies.
    pub terminals: Vec<ReportedTerminal>,
    /// Terminal ids the Host decided to notify about.
    pub notify: Vec<String>,
}

fn major_only<S: serde::Serializer>(v: &ProtocolVersion, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u32(v.major)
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
    /// When the Mac last had user input (same clock as `now`); `None` if
    /// unknown or never. Within [`INPUT_QUIET_MS`] of `now`, a new notify is
    /// held for [`ACK_GRACE_MS`].
    pub last_input_at: Option<Millis>,
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            host_id: String::new(),
            protocol: ProtocolVersion::CURRENT,
            status: Status::default(),
            terminals: Vec::new(),
            notify: Vec::new(),
            last_input_at: None,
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
    pending_notify: Vec<Held>,
    /// Status and time of the last send, for status changes and the heartbeat.
    last_status: Option<Status>,
    last_sent_at: Option<Millis>,
}

/// A notify waiting to go out.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    id: String,
    /// Sent at (or after) this time.
    release_at: Millis,
    /// Held for the grace period (the person was at the Mac), so it is
    /// dropped if the Terminal is dealt with meanwhile.
    held: bool,
    /// The Terminal has been seen in Needs you since the notify arrived.
    seen: bool,
}

/// When the next heartbeat is due, if one applies (only while Online and
/// after a first send). Callers use it as their idle timer deadline.
pub fn heartbeat_due(state: &State) -> Option<Millis> {
    match (state.last_status, state.last_sent_at) {
        (Some(Status::Online), Some(at)) => Some(at.saturating_add(HEARTBEAT_MS)),
        _ => None,
    }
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
/// a non-empty `notify`, or a change of `status` (asleep, offline, back
/// online) sends at once. With nothing changed, an Online Host sends a
/// heartbeat [`HEARTBEAT_MS`] after the last send.
///
/// A notify goes out at once while nobody is at the Mac. While the Mac has had
/// input within [`INPUT_QUIET_MS`], it is held for [`ACK_GRACE_MS`]: sent then
/// unless the Terminal left Needs you meanwhile (the person dealt with it).
pub fn decide(prev: &State, inputs: &Inputs, now: Millis) -> (State, Decision) {
    let mut next = prev.clone();
    let at_the_mac = inputs.last_input_at.is_some_and(|t| now.saturating_sub(t) < INPUT_QUIET_MS);
    for id in &inputs.notify {
        if !next.pending_notify.iter().any(|h| &h.id == id) {
            let release_at = if at_the_mac { now.saturating_add(ACK_GRACE_MS) } else { now };
            next.pending_notify.push(Held { id: id.clone(), release_at, held: at_the_mac, seen: false });
        }
    }

    let mut terminals = inputs.terminals.clone();
    terminals.sort_by(|a, b| a.id.cmp(&b.id));

    // Acknowledged: a held Terminal seen in Needs you that has since left it.
    let needs_you = |id: &str| terminals.iter().any(|t| t.id == id && t.state == ReportedState::NeedsYou);
    next.pending_notify.retain_mut(|h| {
        let now_needs = needs_you(&h.id);
        let keep = !(h.held && h.seen && !now_needs);
        h.seen |= now_needs;
        keep
    });
    let ready: Vec<String> =
        next.pending_notify.iter().filter(|h| h.release_at <= now).map(|h| h.id.clone()).collect();
    let next_release = next.pending_notify.iter().filter(|h| h.release_at > now).map(|h| h.release_at).min();

    let changed = next.last_sent.as_ref() != Some(&terminals);
    let status_changed = next.last_status.is_some_and(|s| s != inputs.status);
    let heartbeat = inputs.status == Status::Online
        && next.last_sent_at.is_some_and(|at| now >= at.saturating_add(HEARTBEAT_MS));
    if !changed && ready.is_empty() && !status_changed && !heartbeat {
        next.dirty_since = None;
        let d = next_release.map_or(Decision::Nothing, |until| Decision::Wait { until });
        return (next, d);
    }

    // The first report has nothing to coalesce with, so it goes at once.
    let send_now = next.last_sent.is_none()
        || !ready.is_empty()
        || status_changed
        || heartbeat
        || moved_into_needs_you(&next.last_sent, &terminals);
    let since = *next.dirty_since.get_or_insert(now);
    let due = since.saturating_add(COALESCE_MS);
    if !send_now && now < due {
        let until = next_release.map_or(due, |r| r.min(due));
        return (next, Decision::Wait { until });
    }

    next.pending_notify.retain(|h| h.release_at > now);
    let report = Report {
        host_id: inputs.host_id.clone(),
        protocol: inputs.protocol,
        status: inputs.status,
        terminals: terminals.clone(),
        notify: ready,
    };
    next.last_sent = Some(terminals);
    next.last_status = Some(inputs.status);
    next.last_sent_at = Some(now);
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
                "protocol_version": ProtocolVersion::CURRENT.major,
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

    fn quiet_at(st: &State, i: &Inputs, now: Millis) -> Decision {
        decide(st, i, now).1
    }

    #[test]
    fn ten_quiet_minutes_send_a_heartbeat() {
        let (st, base) = baseline();
        assert_eq!(heartbeat_due(&st), Some(HEARTBEAT_MS));
        assert_eq!(quiet_at(&st, &base, HEARTBEAT_MS - 1), Decision::Nothing);
        let (st, d) = decide(&st, &base, HEARTBEAT_MS);
        assert_eq!(sent(&d).terminals, vec![t("a", Idle), t("b", Working)]);
        assert!(sent(&d).notify.is_empty());
        // The next heartbeat counts from this send.
        assert_eq!(quiet_at(&st, &base, HEARTBEAT_MS + 1), Decision::Nothing);
        assert!(matches!(quiet_at(&st, &base, 2 * HEARTBEAT_MS), Decision::Send(_)));
    }

    #[test]
    fn a_change_send_resets_the_heartbeat() {
        let (st, _) = baseline();
        let c = inputs(&[("a", Working), ("b", Working)]);
        let (st, _) = decide(&st, &c, 500_000);
        let (st, d) = decide(&st, &c, 505_000);
        assert!(matches!(d, Decision::Send(_)));
        assert_eq!(heartbeat_due(&st), Some(505_000 + HEARTBEAT_MS));
        assert_eq!(quiet_at(&st, &c, HEARTBEAT_MS + 1), Decision::Nothing);
    }

    #[test]
    fn away_from_the_mac_a_notify_goes_at_once() {
        let now = 1_000_000;
        for input_ago in [Some(120_000), Some(180_000), None] {
            let mut i = inputs(&[("t-1", NeedsYou)]);
            i.notify = vec!["t-1".into()];
            i.last_input_at = input_ago.map(|a| now - a);
            let (_, d) = decide(&State::default(), &i, now);
            assert_eq!(sent(&d).notify, vec!["t-1".to_string()], "input {input_ago:?} ago");
        }
    }

    #[test]
    fn at_the_mac_a_notify_is_held_for_the_grace_then_sent_if_unacknowledged() {
        let (st, _) = baseline();
        let mut i = inputs(&[("a", Idle), ("b", NeedsYou)]);
        i.notify = vec!["b".into()];
        i.last_input_at = Some(29_000);
        // The move into Needs you still reaches Rails at once, without the notify.
        let (st, d) = decide(&st, &i, 30_000);
        assert!(sent(&d).notify.is_empty());
        i.notify.clear();
        assert_eq!(quiet_at(&st, &i, 31_000), Decision::Wait { until: 30_000 + ACK_GRACE_MS });
        let (st, d) = decide(&st, &i, 30_000 + ACK_GRACE_MS);
        assert_eq!(sent(&d).notify, vec!["b".to_string()]);
        assert_eq!(quiet_at(&st, &i, 200_000), Decision::Nothing);
    }

    #[test]
    fn a_held_notify_is_dropped_once_the_terminal_is_dealt_with() {
        let (st, _) = baseline();
        let mut i = inputs(&[("a", Idle), ("b", NeedsYou)]);
        i.notify = vec!["b".into()];
        i.last_input_at = Some(29_000);
        let (st, _) = decide(&st, &i, 30_000);
        i.notify.clear();
        // The person answers it at the Mac: it leaves Needs you.
        let acked = Inputs { last_input_at: Some(40_000), ..inputs(&[("a", Idle), ("b", Working)]) };
        let (st, d) = decide(&st, &acked, 40_000);
        assert!(matches!(d, Decision::Wait { until: 45_000 }), "{d:?}");
        let (st, d) = decide(&st, &acked, 45_000);
        assert!(sent(&d).notify.is_empty());
        assert_eq!(quiet_at(&st, &acked, 30_000 + ACK_GRACE_MS), Decision::Nothing);
    }

    #[test]
    fn a_held_notify_waits_for_the_roster_to_show_needs_you_before_judging() {
        // The notify can arrive before the roster shows the Terminal in Needs you.
        let (st, _) = baseline();
        let mut i = inputs(&[("a", Idle), ("b", Working)]);
        i.notify = vec!["b".into()];
        i.last_input_at = Some(0);
        let (st, d) = decide(&st, &i, 1_000);
        assert_eq!(d, Decision::Wait { until: 1_000 + ACK_GRACE_MS });
        i.notify.clear();
        let (_, d) = decide(&st, &i, 1_000 + ACK_GRACE_MS);
        assert_eq!(sent(&d).notify, vec!["b".to_string()]);
    }

    #[test]
    fn sleep_sends_asleep_at_once_and_wake_sends_online() {
        let (st, base) = baseline();
        let mut i = base.clone();
        i.status = Status::Asleep;
        let (st, d) = decide(&st, &i, 100);
        assert_eq!(sent(&d).status, Status::Asleep);
        assert_eq!(quiet_at(&st, &i, 101), Decision::Nothing);
        assert_eq!(heartbeat_due(&st), None);
        assert_eq!(quiet_at(&st, &i, 2 * HEARTBEAT_MS), Decision::Nothing);
        i.status = Status::Online;
        let (_, d) = decide(&st, &i, 200);
        assert_eq!(sent(&d).status, Status::Online);
    }

    #[test]
    fn clean_exit_sends_offline_once() {
        let (st, base) = baseline();
        let mut i = base;
        i.status = Status::Offline;
        let (st, d) = decide(&st, &i, 50);
        let json: serde_json::Value = serde_json::from_str(&sent(&d).to_json()).unwrap();
        assert_eq!(json["status"], "offline");
        assert_eq!(quiet_at(&st, &i, 60), Decision::Nothing);
    }

    #[test]
    fn status_change_flushes_pending_changes() {
        let (st, _) = baseline();
        let mut i = inputs(&[("a", Working), ("b", Working)]);
        let (st, d) = decide(&st, &i, 10);
        assert!(matches!(d, Decision::Wait { .. }));
        i.status = Status::Offline;
        let (_, d) = decide(&st, &i, 20);
        assert_eq!(sent(&d).terminals[0], t("a", Working));
    }
}
