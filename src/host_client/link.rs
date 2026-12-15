//! What the app knows about its Host connection: link state plus the roster.
//! `App.host` owns one; `Message::HostClient` events go through [`HostState::on_event`].
//! Plain (no I/O beyond queueing a call on the handle), so it is unit-tested.

use std::collections::HashMap;
use std::time::Instant;

use jait_proto::control::{Call, Event as Wire, RequestId, Response, RosterResult};
use jait_proto::hello::ProtocolVersion;

use super::crash_loop;
use super::version::{self, Compat};
use super::roster::{Applied, HostRoster};
use super::{Event, Handle};

/// Where the connection stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// Starting or connecting; no answer yet.
    Connecting,
    Up,
    /// Could not reach the Host (or it went away). `why` is for the user.
    Down { why: String },
    /// The Host refused our protocol major (JRST-843): it and the app are more
    /// than one major apart. Not a crash; only a restart (or app update) helps.
    Outdated { host: ProtocolVersion, compat: Compat },
}

/// What a tracked call is for. Later tickets add a variant per call whose
/// response they need (set_tabs, ...); see [`HostState::call_tracked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// Repairs a missed roster delta; handled inside `HostState`.
    Resync,
    /// JRST-818: the one-time import of the app's Terminal records.
    Import,
    /// JRST-826: a New Terminal; the app keeps what the answer needs.
    Create,
    /// JRST-826: a Close; NeedsConfirm turns into the Busy confirm.
    Close,
    /// JRST-821: a Resume; NotFound falls back to Attach.
    Resume,
    /// JRST-827: a move to another Tab or a reorder; until it is answered the
    /// strip's place for that Terminal is not overwritten from the roster.
    Arrange,
    /// JRST-837: Stop all Terminals from Settings; the answer is toasted.
    StopAll,
    /// JRST-833: foreground pids for the Claude watcher.
    Foreground,
    /// JRST-854: `begin_pairing` for the Pair a phone sheet.
    BeginPairing,
    /// JRST-856: the Paired devices list for Settings.
    Devices,
    /// JRST-855: Approve / Deny for the Approve dialog.
    Approval,
    /// JRST-842: Restart Terminals to update; NeedsConfirm turns into the Busy confirm.
    RestartToUpdate,
    /// The Host's Rails registration, to keep it in step with sign-in (ADR 0012).
    Rails,
}

/// A response to a tracked call, left for the app in [`HostState::take_answers`].
#[derive(Debug, Clone)]
pub struct Answer {
    pub pending: Pending,
    pub response: Response,
}

#[derive(Debug)]
pub struct HostState {
    link: Link,
    roster: HostRoster,
    handle: Option<Handle>,
    /// Bumped by Retry; it is the connection subscription's identity, so a new
    /// value makes iced drop the old connection task and start a fresh one.
    attempt: u64,
    /// Calls sent through `call_tracked` that have no response yet. Dropped on
    /// disconnect: a response can only arrive on the connection it was sent on.
    pending: HashMap<RequestId, Pending>,
    /// Responses to tracked calls, waiting for the app to take them.
    answers: Vec<Answer>,
    /// Whether the import was sent on this connection (at most once each).
    import_tried: bool,
    /// The roster was replaced in full on this connection (JRST-821: attach
    /// decisions wait for it; the stored roster may be stale).
    synced: bool,
    /// When the connection died after having been up (JRST-846). Pruned to the
    /// crash-loop window; cleared by Retry.
    crashes: Vec<Instant>,
    /// The crash-loop rule tripped: no reconnecting until Retry.
    failing: bool,
    /// Banners the Host asked for (`notify` events), waiting for the app.
    notifies: Vec<Banner>,
    /// The Host said the Paired device list changed (JRST-856).
    devices_changed: bool,
    /// A device asked for a new Tab (`open_tab`), waiting for the app.
    tab_requests: Vec<TabRequest>,
    /// Devices waiting for the user's Approve / Deny (JRST-855).
    approvals: super::approve::Approvals,
    /// The git bars the Host last sent (JRST-832); cleared with the connection.
    git: super::git::HostGit,
    /// A newer Host is waiting to take over (JRST-842); cleared with the connection.
    update_waiting: bool,
    /// When the app deliberately stopped or restarted the Host (JRST-846): a
    /// drop soon after is planned, not a crash.
    planned_stop: Option<Instant>,
}

/// How long after [`HostState::expect_stop`] a dropped connection still counts
/// as the planned one.
const PLANNED_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// A device asked for a new Tab on a team (and project), by shared ids.
/// Answer with `Call::TabOpened` carrying `request_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRequest {
    pub request_id: String,
    pub team_key: String,
    pub project_remote_id: Option<i64>,
}

/// One `notify` event: post a Mac banner for the Host Terminal `terminal_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub terminal_id: String,
    pub title: String,
    pub body: String,
}

impl HostState {
    pub fn new() -> HostState {
        HostState {
            link: Link::Connecting,
            roster: HostRoster::default(),
            handle: None,
            attempt: 0,
            pending: HashMap::new(),
            answers: Vec::new(),
            import_tried: false,
            synced: false,
            crashes: Vec::new(),
            failing: false,
            notifies: Vec::new(),
            devices_changed: false,
            tab_requests: Vec::new(),
            approvals: Default::default(),
            git: Default::default(),
            update_waiting: false,
            planned_stop: None,
        }
    }

    /// The app is about to stop or restart the Host on purpose (restart to
    /// update, Restart Host, the Login Item switch): the connection dropping
    /// within [`PLANNED_WINDOW`] does not count toward the crash loop.
    pub fn expect_stop(&mut self) {
        self.expect_stop_at(Instant::now());
    }

    /// [`expect_stop`](Self::expect_stop) with the clock passed in (tests).
    pub fn expect_stop_at(&mut self, now: Instant) {
        self.planned_stop = Some(now);
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    pub fn is_up(&self) -> bool {
        self.link == Link::Up
    }

    /// The reason to show while the Host is down; `None` in every other state.
    #[cfg(test)]
    pub fn down_reason(&self) -> Option<&str> {
        match &self.link {
            Link::Down { why } => Some(why),
            _ => None,
        }
    }

    /// The Host's version and how it sits against ours, while it refused us.
    #[cfg(test)]
    pub fn outdated(&self) -> Option<(ProtocolVersion, Compat)> {
        match self.link {
            Link::Outdated { host, compat } => Some((host, compat)),
            _ => None,
        }
    }

    /// The crash-loop rule tripped (JRST-846): show "Terminals keep failing"
    /// and do not reconnect until [`retry`](Self::retry).
    pub fn keeps_failing(&self) -> bool {
        self.failing
    }

    /// Whether anything may start a new connection on its own. False once the
    /// crash loop tripped; Retry is the only way out.
    #[cfg(test)]
    pub fn may_reconnect(&self) -> bool {
        !self.failing
    }

    /// The Host's Terminals as last heard. Kept (stale) while the Host is
    /// down; check [`is_up`](Self::is_up) before trusting it as current.
    pub fn roster(&self) -> &HostRoster {
        &self.roster
    }

    /// For sending calls; `None` unless connected.
    pub fn handle(&self) -> Option<&Handle> {
        self.handle.as_ref()
    }

    /// The connection subscription's identity (see `host_client::subscription`).
    pub fn attempt(&self) -> u64 {
        self.attempt
    }

    /// Retry from Host-down: a new attempt, shown as connecting. Returns false
    /// (and does nothing) unless the Host is down.
    pub fn retry(&mut self) -> bool {
        if !matches!(self.link, Link::Down { .. } | Link::Outdated { .. }) {
            return false;
        }
        self.attempt += 1;
        self.crashes.clear();
        self.failing = false;
        self.link = Link::Connecting;
        self.handle = None;
        self.reset_connection();
        true
    }

    /// Reconnect on our own after a crash (JRST-846): like Retry, but keeps the
    /// crash count, and does nothing once the loop rule tripped (or unless the
    /// Host is down).
    pub fn reconnect(&mut self) -> bool {
        if self.failing || !matches!(self.link, Link::Down { .. }) {
            return false;
        }
        self.attempt += 1;
        self.link = Link::Connecting;
        self.handle = None;
        self.reset_connection();
        true
    }

    /// Send `call` and remember what it is for. Its response is handed back by
    /// [`take_answers`](Self::take_answers) (`Pending::Resync` stays internal).
    /// `None` when not connected.
    pub fn call_tracked(&mut self, call: Call, pending: Pending) -> Option<RequestId> {
        let id = self.handle.as_ref()?.call(call);
        self.pending.insert(id, pending);
        Some(id)
    }

    /// Responses to tracked calls since the last take, in arrival order.
    pub fn take_answers(&mut self) -> Vec<Answer> {
        std::mem::take(&mut self.answers)
    }

    /// Whether the import was already sent on this connection.
    pub fn import_tried(&self) -> bool {
        self.import_tried
    }

    /// Note that the import was looked at and skipped on this connection, so
    /// it is not reconsidered (or reported) again until the next one.
    pub fn skip_import(&mut self) {
        self.import_tried = true;
    }

    /// Send the one-time import (at most once per connection, so a refusal
    /// is not repeated until the next connect).
    pub fn send_import(&mut self, terminals: Vec<jait_proto::control::ImportTerminal>) -> bool {
        if self.import_tried {
            return false;
        }
        match self.call_tracked(Call::Import { terminals }, Pending::Import) {
            Some(_) => {
                self.import_tried = true;
                true
            }
            None => false,
        }
    }

    /// The git bars the Host last sent, by Host terminal id (JRST-832).
    pub fn git(&self) -> &super::git::HostGit {
        &self.git
    }

    fn reset_connection(&mut self) {
        self.git.clear();
        self.approvals.link_lost();
        self.update_waiting = false;
        // The Host forgot them with the connection: an answer finds nothing.
        self.tab_requests.clear();
        self.pending.clear();
        self.answers.clear();
        self.import_tried = false;
        self.synced = false;
        self.roster.mark_stale();
    }

    /// The Approve dialog's queue (JRST-855).
    pub fn approvals(&self) -> &super::approve::Approvals {
        &self.approvals
    }

    /// The user pressed Approve (`true`) or Deny on the shown request: send it
    /// to the Host. False when there is nothing to answer.
    pub fn answer_approval(&mut self, approve: bool) -> bool {
        let Some(req) = self.approvals.answer() else {
            return false;
        };
        let call = if approve {
            Call::ApprovePairing { pairing_id: req.pairing_id }
        } else {
            Call::DenyPairing { pairing_id: req.pairing_id }
        };
        if let Some(id) = self.call_tracked(call, Pending::Approval) {
            self.approvals.sent(id, req.node_name, approve);
        }
        true
    }

    /// What the Host's answer to Approve / Deny means (JRST-855).
    pub fn approval_resolved(&mut self, a: &Answer) -> Option<super::approve::Resolved> {
        self.approvals.resolved(a.response.id, &a.response)
    }

    /// True once per `DevicesChanged` event (JRST-856).
    pub fn take_devices_changed(&mut self) -> bool {
        std::mem::take(&mut self.devices_changed)
    }

    /// New-Tab requests the Host relayed since the last call, oldest first.
    pub fn take_tab_requests(&mut self) -> Vec<TabRequest> {
        std::mem::take(&mut self.tab_requests)
    }

    /// Banners the Host sent since the last call, oldest first.
    pub fn take_notifies(&mut self) -> Vec<Banner> {
        std::mem::take(&mut self.notifies)
    }

    /// Whether the Host says a newer Host is waiting (JRST-842).
    pub fn update_waiting(&self) -> bool {
        self.is_up() && self.update_waiting
    }

    /// Whether this connection has delivered the full roster.
    pub fn roster_synced(&self) -> bool {
        self.synced
    }

    /// Fold in one connection event. Returns whether anything the UI shows
    /// changed.
    pub fn on_event(&mut self, event: Event) -> bool {
        self.on_event_at(event, Instant::now())
    }

    /// [`on_event`](Self::on_event) with the clock passed in (tests).
    pub fn on_event_at(&mut self, event: Event, now: Instant) -> bool {
        match event {
            Event::Connected(handle) => {
                self.reset_connection();
                self.handle = Some(handle);
                self.link = Link::Up;
                true
            }
            Event::Failed(why) => self.down(why, now),
            Event::Refused { host, reason } => {
                let compat = version::classify(ProtocolVersion::CURRENT, host);
                if compat == Compat::Within {
                    // Refused for some other reason: plain Host-down.
                    return self.down(format!("The Terminal Host refused this app: {reason}"), now);
                }
                self.handle = None;
                self.reset_connection();
                let next = Link::Outdated { host, compat };
                let changed = self.link != next;
                self.link = next;
                changed
            }
            Event::Disconnected => self.down("The Terminal Host closed the connection.".to_string(), now),
            Event::Response(r) => {
                let Some(pending) = self.pending.remove(&r.id) else {
                    return false;
                };
                if pending != Pending::Resync {
                    self.answers.push(Answer { pending, response: r });
                    return false;
                }
                match r.result_as::<RosterResult>() {
                    Some(result) => self.roster.apply_result(result) == Applied::Changed,
                    None => false,
                }
            }
            Event::Host(Wire::RosterFull { revision, terminals }) => {
                self.pending.retain(|_, p| *p != Pending::Resync);
                self.synced = true;
                self.roster.apply_full(revision, terminals) == Applied::Changed
            }
            Event::Host(Wire::RosterDelta { revision, upserted, removed }) => {
                match self.roster.apply_delta(revision, upserted, &removed) {
                    Applied::Changed => true,
                    Applied::Unchanged => false,
                    Applied::Gap => {
                        self.request_resync();
                        false
                    }
                }
            }
            // Stream frames go to the mirrors, not through here (JRST-820).
            Event::Binary(_) => false,
            // The Host decided this one (JRST-806); the app only posts it.
            Event::Host(Wire::Notify { terminal_id, title, body }) => {
                self.notifies.push(Banner { terminal_id, title, body });
                false
            }
            Event::Host(Wire::Git { terminal_id, repo }) => self.git.apply(&terminal_id, repo),
            Event::Host(Wire::OpenTab { request_id, team_key, project_remote_id }) => {
                self.tab_requests.push(TabRequest { request_id, team_key, project_remote_id });
                false
            }
            Event::Host(Wire::DevicesChanged {}) => {
                self.devices_changed = true;
                false
            }
            Event::Host(Wire::UpdateWaiting { waiting }) => {
                let changed = self.update_waiting != waiting;
                self.update_waiting = waiting;
                changed
            }
            Event::Host(Wire::Pairing { pairing_id, node_name, login }) => {
                self.approvals.opened(super::approve::Request { pairing_id, node_name, login })
            }
            Event::Host(Wire::PairingEnded { pairing_id }) => self.approvals.ended(&pairing_id),
            Event::Host(_) => false,
        }
    }

    /// The connection ended. One that was up counts as a crash (unless the app
    /// planned it, see [`expect_stop`](Self::expect_stop)); the third in
    /// five minutes replaces the reason with the crash-loop error (once: later
    /// events find the link already down with it).
    fn down(&mut self, why: String, now: Instant) -> bool {
        if self.failing {
            return false;
        }
        let was_up = self.link == Link::Up;
        let planned = self
            .planned_stop
            .take()
            .is_some_and(|at| now.saturating_duration_since(at) <= PLANNED_WINDOW);
        self.handle = None;
        self.reset_connection();
        let mut why = why;
        if was_up && !planned {
            crash_loop::prune(&mut self.crashes, now);
            self.crashes.push(now);
            if crash_loop::is_loop(&self.crashes, now) {
                self.failing = true;
                why = crash_loop::DETAIL.to_string();
            }
        }
        let next = Link::Down { why };
        let changed = self.link != next;
        self.link = next;
        changed
    }

    /// Ask for the full roster, once at a time.
    fn request_resync(&mut self) {
        if self.pending.values().any(|p| *p == Pending::Resync) {
            return;
        }
        self.call_tracked(Call::List, Pending::Resync);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::{Request, Response, RosterEntry, TerminalState};
    use tokio::sync::mpsc;

    fn entry(id: &str) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: None,
            state: TerminalState::Idle,
            busy: false,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    fn connected() -> (HostState, mpsc::UnboundedReceiver<Request>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut s = HostState::new();
        assert!(s.on_event(Event::Connected(Handle::new(tx))));
        (s, rx)
    }

    #[test]
    fn the_update_action_shows_only_while_the_host_says_one_waits() {
        let (mut s, _rx) = connected();
        assert!(!s.update_waiting());
        assert!(s.on_event(Event::Host(Wire::UpdateWaiting { waiting: true })));
        assert!(s.update_waiting());
        assert!(!s.on_event(Event::Host(Wire::UpdateWaiting { waiting: true })), "no change, no redraw");
        assert!(s.on_event(Event::Host(Wire::UpdateWaiting { waiting: false })));
        assert!(!s.update_waiting());
        // A new connection starts without one (the Host re-announces it).
        s.on_event(Event::Host(Wire::UpdateWaiting { waiting: true }));
        let (tx, _rx2) = mpsc::unbounded_channel();
        s.on_event(Event::Connected(Handle::new(tx)));
        assert!(!s.update_waiting());
    }

    #[test]
    fn pairing_events_open_and_close_the_approve_dialog() {
        let (mut s, mut rx) = connected();
        let ev = Wire::Pairing { pairing_id: "p1".into(), node_name: "phone".into(), login: "a@b.c".into() };
        assert!(s.on_event(Event::Host(ev)));
        assert_eq!(s.approvals().current().unwrap().node_name, "phone");
        assert!(s.answer_approval(true));
        assert!(s.approvals().current().is_none());
        let sent = rx.try_recv().expect("approve call sent");
        assert!(format!("{sent:?}").contains("approve_pairing") || format!("{sent:?}").contains("ApprovePairing"), "{sent:?}");
        // The Host ends it after the answer: nothing left to change.
        assert!(!s.on_event(Event::Host(Wire::PairingEnded { pairing_id: "p1".into() })));
    }

    #[test]
    fn notify_events_queue_banners_without_a_redraw() {
        let (mut s, _rx) = connected();
        let ev = Wire::Notify { terminal_id: "a".into(), title: "t".into(), body: "b".into() };
        assert!(!s.on_event(Event::Host(ev)));
        let got = s.take_notifies();
        assert_eq!(got, vec![Banner { terminal_id: "a".into(), title: "t".into(), body: "b".into() }]);
        assert!(s.take_notifies().is_empty());
    }

    #[test]
    fn connect_then_full_then_delta() {
        let (mut s, _rx) = connected();
        assert!(s.is_up());
        assert!(s.on_event(Event::Host(Wire::RosterFull { revision: 1, terminals: vec![entry("a")] })));
        assert!(s.on_event(Event::Host(Wire::RosterDelta { revision: 2, upserted: vec![entry("b")], removed: vec![] })));
        assert_eq!(s.roster().entries().len(), 2);
        // A no-op delta wakes nothing.
        assert!(!s.on_event(Event::Host(Wire::RosterDelta { revision: 3, upserted: vec![entry("b")], removed: vec![] })));
    }

    #[test]
    fn failure_goes_down_and_retry_starts_a_new_attempt() {
        let mut s = HostState::new();
        assert!(s.on_event(Event::Failed("no socket".into())));
        assert_eq!(s.down_reason(), Some("no socket"));
        assert!(s.handle().is_none());
        let before = s.attempt();
        assert!(s.retry());
        assert_eq!(*s.link(), Link::Connecting);
        assert_eq!(s.attempt(), before + 1);
        assert!(!s.retry(), "only a down Host retries");
    }

    #[test]
    fn git_events_are_kept_and_dropped_with_the_connection() {
        let (mut s, _rx) = connected();
        let bar = jait_proto::control::GitBar { root: "/r".into(), branch: Some("main".into()), ..Default::default() };
        let ev = |repo| Event::Host(Wire::Git { terminal_id: "a".into(), repo });
        assert!(s.on_event(ev(Some(bar.clone()))));
        assert!(!s.on_event(ev(Some(bar))), "an identical resend is no redraw");
        assert!(s.git().get("a").is_some());
        assert!(s.on_event(ev(None)));
        assert!(s.git().get("a").is_none());
        s.on_event(ev(Some(Default::default())));
        s.on_event(Event::Disconnected);
        assert!(s.git().all().is_empty());
    }

    #[test]
    fn roster_survives_the_host_going_down_and_is_replaced_on_reconnect() {
        let (mut s, _rx) = connected();
        s.on_event(Event::Host(Wire::RosterFull { revision: 4, terminals: vec![entry("a")] }));
        s.on_event(Event::Disconnected);
        assert!(!s.is_up());
        assert_eq!(s.roster().entries().len(), 1);
        s.retry();
        let (tx, _rx2) = mpsc::unbounded_channel();
        s.on_event(Event::Connected(Handle::new(tx)));
        // A restarted Host's revisions may restart; its full roster wins by content.
        s.on_event(Event::Host(Wire::RosterFull { revision: 4, terminals: vec![entry("z")] }));
        assert_eq!(s.roster().entries()[0].terminal_id, "z");
    }

    #[test]
    fn a_new_host_counting_from_a_lower_revision_replaces_the_roster() {
        // JRST-876: the old Host was at revision 40; the one we reconnect to
        // (restarted, or the Login Item's after a hand-over) starts again low.
        let (mut s, _rx) = connected();
        s.on_event(Event::Host(Wire::RosterFull { revision: 40, terminals: vec![entry("a")] }));
        s.on_event(Event::Disconnected);
        s.retry();
        let (tx, _rx2) = mpsc::unbounded_channel();
        s.on_event(Event::Connected(Handle::new(tx)));
        let mut b = entry("b");
        b.state = TerminalState::Stopped;
        assert!(s.on_event(Event::Host(Wire::RosterFull { revision: 5, terminals: vec![b] })));
        assert!(s.roster_synced());
        assert_eq!(s.roster().revision(), 5);
        assert_eq!(s.roster().get("b").map(|e| e.state), Some(TerminalState::Stopped));
        assert!(s.roster().get("a").is_none());
        // Its deltas apply from there.
        assert!(s.on_event(Event::Host(Wire::RosterDelta { revision: 6, upserted: vec![entry("c")], removed: vec![] })));
        assert!(s.roster().get("c").is_some());
    }

    #[test]
    fn a_missed_delta_asks_for_the_list_once_and_the_answer_repairs() {
        let (mut s, mut rx) = connected();
        s.on_event(Event::Host(Wire::RosterFull { revision: 1, terminals: vec![entry("a")] }));
        assert!(!s.on_event(Event::Host(Wire::RosterDelta { revision: 5, upserted: vec![], removed: vec![] })));
        assert!(!s.on_event(Event::Host(Wire::RosterDelta { revision: 6, upserted: vec![], removed: vec![] })));
        let req = rx.try_recv().expect("a List request");
        assert!(matches!(req.call, Call::List));
        assert!(rx.try_recv().is_err(), "only one resync at a time");
        let result = RosterResult { revision: 6, terminals: vec![entry("a"), entry("q")] };
        assert!(s.on_event(Event::Response(Response::ok(req.id, &result))));
        assert_eq!(s.roster().revision(), 6);
        assert_eq!(s.roster().entries().len(), 2);
    }

    #[test]
    fn tracked_responses_are_handed_to_the_app_once() {
        use jait_proto::control::{ErrorCode, ImportResult};
        let (mut s, mut rx) = connected();
        assert!(s.send_import(vec![]));
        assert!(!s.send_import(vec![]), "once per connection");
        let req = rx.try_recv().expect("an Import request");
        assert!(matches!(req.call, Call::Import { .. }));
        assert!(rx.try_recv().is_err());
        // A response nobody asked for is ignored.
        assert!(!s.on_event(Event::Response(Response::ok(999, &ImportResult { imported: 0 }))));
        assert!(s.take_answers().is_empty());
        s.on_event(Event::Response(Response::err(req.id, ErrorCode::Refused, "no")));
        let answers = s.take_answers();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].pending, Pending::Import);
        assert!(s.take_answers().is_empty());
        // The same id again is no longer pending.
        s.on_event(Event::Response(Response::ok(req.id, &ImportResult { imported: 1 })));
        assert!(s.take_answers().is_empty());
    }

    #[test]
    fn a_new_connection_forgets_pending_calls_and_may_import_again() {
        let (mut s, _rx) = connected();
        assert!(s.send_import(vec![]));
        s.on_event(Event::Disconnected);
        assert!(!s.send_import(vec![]), "no handle while down");
        s.retry();
        let (tx, _rx2) = mpsc::unbounded_channel();
        s.on_event(Event::Connected(Handle::new(tx)));
        assert!(!s.import_tried());
        assert!(s.send_import(vec![]));
    }

    fn crash(s: &mut HostState, at: Instant) -> bool {
        let (tx, _rx) = mpsc::unbounded_channel();
        s.on_event_at(Event::Connected(Handle::new(tx)), at);
        s.on_event_at(Event::Disconnected, at)
    }

    fn after(t0: Instant, secs: u64) -> Instant {
        t0 + std::time::Duration::from_secs(secs)
    }

    #[test]
    fn three_crashes_in_five_minutes_stop_reconnecting_until_retry() {
        let t0 = Instant::now();
        let mut s = HostState::new();
        assert!(crash(&mut s, t0));
        assert!(s.may_reconnect());
        s.retry();
        // retry clears the count by design, so model auto-reconnects
        // (which do not clear it) by connecting directly.
        let mut s = HostState::new();
        crash(&mut s, t0);
        crash(&mut s, after(t0, 60));
        assert!(!s.keeps_failing(), "two crashes do not trigger it");
        assert!(crash(&mut s, after(t0, 120)));
        assert!(s.keeps_failing());
        assert!(!s.may_reconnect());
        assert_eq!(s.down_reason(), Some(crash_loop::DETAIL));
        // Shown once: a stray event while parked changes nothing.
        assert!(!s.on_event_at(Event::Disconnected, after(t0, 121)));
        assert!(s.retry());
        assert!(s.may_reconnect());
        assert!(!s.keeps_failing());
        // Retry cleared the count: it takes three more.
        crash(&mut s, after(t0, 130));
        assert!(!s.keeps_failing());
    }

    #[test]
    fn a_skipped_import_is_not_reconsidered_on_this_connection() {
        let (mut s, _rx) = connected();
        s.skip_import();
        assert!(s.import_tried());
        assert!(!s.send_import(vec![]));
    }

    #[test]
    fn planned_restarts_do_not_trip_the_crash_loop() {
        let t0 = Instant::now();
        let mut s = HostState::new();
        for i in 0..3 {
            let at = after(t0, i * 10);
            let (tx, _rx) = mpsc::unbounded_channel();
            s.on_event_at(Event::Connected(Handle::new(tx)), at);
            s.expect_stop_at(at);
            s.on_event_at(Event::Disconnected, at);
        }
        assert!(!s.keeps_failing(), "planned restarts are not crashes");
        crash(&mut s, after(t0, 40));
        assert!(!s.keeps_failing(), "one real crash after them is still just one");
    }

    #[test]
    fn a_stale_planned_stop_does_not_hide_a_crash() {
        let t0 = Instant::now();
        let mut s = HostState::new();
        s.expect_stop_at(t0);
        crash(&mut s, after(t0, 120));
        crash(&mut s, after(t0, 121));
        assert!(crash(&mut s, after(t0, 122)), "three real crashes still trip it");
    }

    #[test]
    fn crashes_spread_over_more_than_five_minutes_do_not_trigger() {
        let t0 = Instant::now();
        let mut s = HostState::new();
        for i in 0..4u64 {
            crash(&mut s, after(t0, i * 200));
            assert!(!s.keeps_failing());
        }
    }

    #[test]
    fn reconnect_keeps_the_count_and_stops_once_failing() {
        let t0 = Instant::now();
        let mut s = HostState::new();
        for i in 0..2u64 {
            crash(&mut s, after(t0, i));
            assert!(s.reconnect());
            assert_eq!(*s.link(), Link::Connecting);
        }
        crash(&mut s, after(t0, 2));
        assert!(!s.reconnect(), "third crash: no reconnecting");
        assert!(s.retry());
        assert_eq!(*s.link(), Link::Connecting);
    }

    #[test]
    fn a_refused_major_shows_outdated_not_down() {
        let mut s = HostState::new();
        let host = ProtocolVersion { major: ProtocolVersion::CURRENT.major + 2, minor: 0 };
        assert!(s.on_event(Event::Refused { host, reason: "no".into() }));
        assert_eq!(s.down_reason(), None);
        assert_eq!(s.outdated(), Some((host, Compat::AppTooOld)));
        assert!(!s.keeps_failing());
        assert!(!s.reconnect(), "no automatic reconnect");
        assert!(s.retry());
        assert_eq!(*s.link(), Link::Connecting);
    }

    #[test]
    fn an_older_host_can_be_restarted() {
        let mut s = HostState::new();
        let host = ProtocolVersion { major: ProtocolVersion::CURRENT.major.saturating_sub(1), minor: 0 };
        if host.major < ProtocolVersion::CURRENT.major {
            s.on_event(Event::Refused { host, reason: "no".into() });
            assert_eq!(s.outdated().map(|o| o.1), Some(Compat::HostTooOld));
        }
    }

    #[test]
    fn a_refusal_inside_the_window_is_just_down() {
        let mut s = HostState::new();
        s.on_event(Event::Refused { host: ProtocolVersion::CURRENT, reason: "odd".into() });
        assert!(s.outdated().is_none());
        assert!(s.down_reason().is_some());
    }

    #[test]
    fn failing_to_connect_is_not_a_crash() {
        let t0 = Instant::now();
        let mut s = HostState::new();
        for _ in 0..4 {
            s.on_event_at(Event::Failed("no socket".into()), t0);
            assert!(!s.keeps_failing());
        }
    }

    #[test]
    fn unrelated_responses_are_ignored() {
        let (mut s, _rx) = connected();
        let result = RosterResult { revision: 9, terminals: vec![] };
        assert!(!s.on_event(Event::Response(Response::ok(99, &result))));
        assert!(!s.roster().is_loaded());
    }
}
