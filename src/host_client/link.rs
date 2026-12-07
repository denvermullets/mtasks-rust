//! What the app knows about its Host connection: link state plus the roster.
//! `App.host` owns one; `Message::HostClient` events go through [`HostState::on_event`].
//! Plain (no I/O beyond queueing a call on the handle), so it is unit-tested.

use jait_proto::control::{Call, Event as Wire, RequestId, RosterResult};

use super::roster::{Applied, HostRoster};
use super::{Event, Handle};

/// Where the connection stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// Dev switch off: the app does not use a Host at all.
    Off,
    /// Starting or connecting; no answer yet.
    Connecting,
    Up,
    /// Could not reach the Host (or it went away). `why` is for the user.
    Down { why: String },
}

#[derive(Debug)]
pub struct HostState {
    link: Link,
    roster: HostRoster,
    handle: Option<Handle>,
    /// Bumped by Retry; it is the connection subscription's identity, so a new
    /// value makes iced drop the old connection task and start a fresh one.
    attempt: u64,
    /// The `Call::List` sent to repair a missed delta, if one is out.
    resync: Option<RequestId>,
}

// The reads below are the API later Host tickets (818-833) build on.
#[allow(dead_code)]
impl HostState {
    /// `enabled` is `host_client::enabled()`.
    pub fn new(enabled: bool) -> HostState {
        HostState {
            link: if enabled { Link::Connecting } else { Link::Off },
            roster: HostRoster::default(),
            handle: None,
            attempt: 0,
            resync: None,
        }
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    pub fn is_enabled(&self) -> bool {
        self.link != Link::Off
    }

    pub fn is_up(&self) -> bool {
        self.link == Link::Up
    }

    /// The reason to show while the Host is down; `None` in every other state.
    pub fn down_reason(&self) -> Option<&str> {
        match &self.link {
            Link::Down { why } => Some(why),
            _ => None,
        }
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
        if !matches!(self.link, Link::Down { .. }) {
            return false;
        }
        self.attempt += 1;
        self.link = Link::Connecting;
        self.handle = None;
        self.resync = None;
        true
    }

    /// Fold in one connection event. Returns whether anything the UI shows
    /// changed.
    pub fn on_event(&mut self, event: Event) -> bool {
        match event {
            Event::Connected(handle) => {
                self.handle = Some(handle);
                self.link = Link::Up;
                true
            }
            Event::Failed(why) => self.down(why),
            Event::Disconnected => self.down("The Terminal Host closed the connection.".to_string()),
            Event::Response(r) => {
                if self.resync != Some(r.id) {
                    return false;
                }
                self.resync = None;
                match r.result_as::<RosterResult>() {
                    Some(result) => self.roster.apply_result(result) == Applied::Changed,
                    None => false,
                }
            }
            Event::Host(Wire::RosterFull { revision, terminals }) => {
                self.resync = None;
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
            // Notify / Git / Pairing belong to later tickets.
            Event::Host(_) => false,
        }
    }

    fn down(&mut self, why: String) -> bool {
        self.handle = None;
        self.resync = None;
        let next = Link::Down { why };
        let changed = self.link != next;
        self.link = next;
        changed
    }

    /// Ask for the full roster, once at a time.
    fn request_resync(&mut self) {
        if self.resync.is_some() {
            return;
        }
        if let Some(h) = &self.handle {
            self.resync = Some(h.call(Call::List));
        }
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
            position: 0,
        }
    }

    fn connected() -> (HostState, mpsc::UnboundedReceiver<Request>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut s = HostState::new(true);
        assert!(s.on_event(Event::Connected(Handle::new(tx))));
        (s, rx)
    }

    #[test]
    fn off_stays_off_and_cannot_retry() {
        let mut s = HostState::new(false);
        assert_eq!(*s.link(), Link::Off);
        assert!(!s.retry());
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
        let mut s = HostState::new(true);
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
    fn unrelated_responses_are_ignored() {
        let (mut s, _rx) = connected();
        let result = RosterResult { revision: 9, terminals: vec![] };
        assert!(!s.on_event(Event::Response(Response::ok(99, &result))));
        assert!(!s.roster().is_loaded());
    }
}
