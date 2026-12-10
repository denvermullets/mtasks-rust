//! Inbox Notifications over the Live connection (JRAN-152, ADR 0015).
//!
//! Two inputs, one output. Inputs: the **on-connect hook** (call
//! [`InboxFeed::on_connect`] after every successful subscribe, first connect
//! and each reconnect) and the id-only `LiveChannel` events
//! ([`InboxFeed::on_message`]). Output: the same raise / replace / clear
//! decisions the polling `NotificationPoller` makes (`notice::NotificationPoll`),
//! handed to the app's [`NoticeListener`]. Nothing here decides anything new:
//! every path ends in `notice`'s poll or its read bookkeeping.
//!
//! Event payloads (ids only; Rails' ticket should match this shape):
//! `{"type": "notification_created" | "notification_updated" | "notification_read" | "notification_read_all", "id": <Rails Notification id>}`.
//! The kind is also read from an `event` key, and `.`/`:`/`-` count as `_`.
//! Needs you events (JRAN-158, see `needs_you`) carry ids only too:
//! `{"type": "needs_you" | "needs_you_cleared", "host_id": .., "terminal_id": ..}`.
//! Each raises or clears that Terminal's notice (tag `host_id` + `terminal_id`,
//! grouped per Host) through `NoticeListener::on_needs_you_decision`.
//!
//! * created / updated: poll (this fetches the Notification into local data),
//!   which raises it, or replaces a rollup's notice under its tag. A failed
//!   fetch is `NotificationPoll::Failed`, which the app shows as the
//!   "New activity in Inbox" fallback.
//! * read / read_all: mark the mirror read locally (no write queued) and clear
//!   the notices raised for it, with no network round trip.
//! * on connect: poll, to raise whatever was missed while down. A failed poll
//!   here is silent (nothing is known to have happened); only a non-empty
//!   `Polled` is delivered. Then fetch the Hosts (conditional GET) and reconcile
//!   Needs you: raise each Terminal that Needs you now and isn't raised, clear
//!   those raised that no longer do. A failed fetch is silent.
//!
//! Work runs one item at a time, in arrival order, on one task.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use crate::hosts::HostsCache;
use crate::needs_you::{self, NeedsYouDecision, NeedsYouState};
use crate::notice::{apply_read_elsewhere, poll_decision, NotificationPoll};
use crate::{changes::Emitter, session::Session, CoreSettings};

/// Told what to do to the phone's System notifications, in order.
///
/// THREADING: called on a `jait-tokio` runtime thread. Hop off it before
/// touching UI, return quickly, and do not call back into the core from it.
/// `Polled` is delivered only when it has something to raise or clear;
/// `Failed` means an event arrived but its Notification could not be fetched
/// (show "New activity in Inbox").
#[uniffi::export(with_foreign)]
pub trait NoticeListener: Send + Sync {
    fn on_notice_decision(&self, decision: NotificationPoll);

    /// Needs you: raise and clear these on the `needs_you` channel (JRAN-158).
    /// Same threading rules as `on_notice_decision`. Never empty.
    fn on_needs_you_decision(&self, decision: NeedsYouDecision);
}

pub(crate) type NoticeSlot = Option<Arc<dyn NoticeListener>>;

enum Work {
    Connected,
    Event(Kind, Option<i64>),
    NeedsYou(needs_you::Event),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Created,
    Updated,
    Read,
    ReadAll,
}

fn parse(message: &Value) -> Option<(Kind, Option<i64>)> {
    let raw = message.get("type").or_else(|| message.get("event"))?.as_str()?;
    let norm = raw.to_ascii_lowercase().replace(['.', ':', '-'], "_");
    let kind = if norm.contains("read_all") {
        Kind::ReadAll
    } else if !norm.contains("notification") {
        return None;
    } else if norm.ends_with("created") {
        Kind::Created
    } else if norm.ends_with("updated") {
        Kind::Updated
    } else if norm.ends_with("read") {
        Kind::Read
    } else {
        return None;
    };
    let id = message.get("id").or_else(|| message.get("notification_id")).and_then(Value::as_i64);
    if kind == Kind::ReadAll && !norm.contains("notification") {
        return None;
    }
    Some((kind, id))
}

/// The two entry points the Live connection calls. Cheap to clone.
#[derive(Clone)]
pub(crate) struct InboxFeed(UnboundedSender<Work>);

impl InboxFeed {
    /// Start the worker on `runtime`. `current` says whether the connection
    /// this feed belongs to is still the live one (a stopped connection's late
    /// events are dropped); `listener` is read per decision.
    pub(crate) fn start(
        runtime: &tokio::runtime::Handle,
        storage: jait_data::Storage,
        settings: Arc<Mutex<CoreSettings>>,
        emitter: Emitter,
        session: Session,
        hosts: Arc<HostsCache>,
        needs_you: Arc<Mutex<NeedsYouState>>,
        current: Arc<dyn Fn() -> bool + Send + Sync>,
        listener: Arc<dyn Fn() -> NoticeSlot + Send + Sync>,
    ) -> Self {
        let (tx, mut rx) = unbounded_channel::<Work>();
        runtime.spawn(async move {
            while let Some(work) = rx.recv().await {
                if !current() {
                    continue;
                }
                let (decision, quiet_failure) = match work {
                    Work::NeedsYou(event) => {
                        let d = needs_you.lock().unwrap().apply_event(event);
                        if current() && !d.is_empty() {
                            if let Some(l) = listener() {
                                l.on_needs_you_decision(d);
                            }
                        }
                        continue;
                    }
                    Work::Connected => (poll_decision(&storage, &settings, &emitter, &session).await, true),
                    Work::Event(Kind::Read, Some(id)) => (apply_read_elsewhere(&storage, &emitter, Some(id)), false),
                    Work::Event(Kind::ReadAll, _) => (apply_read_elsewhere(&storage, &emitter, None), false),
                    // created / updated, and a `read` without an id (poll finds it).
                    Work::Event(..) => (poll_decision(&storage, &settings, &emitter, &session).await, false),
                };
                if let Ok(decision) = decision {
                    let deliver = match &decision {
                        NotificationPoll::Polled { raise, clear } => !raise.is_empty() || !clear.is_empty(),
                        NotificationPoll::Failed { .. } => !quiet_failure,
                        NotificationPoll::SignedOut => false,
                    };
                    if deliver && current() {
                        if let Some(l) = listener() {
                            l.on_notice_decision(decision);
                        }
                    }
                }
                if quiet_failure {
                    // On connect: catch Needs you up from Rails' last-known Hosts.
                    // A failed fetch says nothing; the next connect tries again.
                    if let Ok(rows) = crate::hosts::refresh(&settings, &hosts).await {
                        let d = needs_you.lock().unwrap().catch_up(&rows);
                        if let Some(d) = d {
                            if current() {
                                if let Some(l) = listener() {
                                    l.on_needs_you_decision(d);
                                }
                            }
                        }
                    }
                }
            }
        });
        InboxFeed(tx)
    }

    /// The on-connect hook: call after each successful subscribe.
    pub(crate) fn on_connect(&self) {
        let _ = self.0.send(Work::Connected);
    }

    /// Feed one `LiveChannel` payload.
    pub(crate) fn on_message(&self, message: &Value) {
        if let Some((kind, id)) = parse(message) {
            let _ = self.0.send(Work::Event(kind, id));
        } else if let Some(event) = needs_you::parse(message) {
            let _ = self.0.send(Work::NeedsYou(event));
        }
    }
}

#[cfg(test)]
mod parse_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kinds_and_ids() {
        assert_eq!(parse(&json!({"type": "notification_created", "id": 4})), Some((Kind::Created, Some(4))));
        assert_eq!(parse(&json!({"event": "notification.updated", "id": 4})), Some((Kind::Updated, Some(4))));
        assert_eq!(parse(&json!({"type": "notification_read", "id": 4})), Some((Kind::Read, Some(4))));
        assert_eq!(parse(&json!({"type": "notification_read_all"})), Some((Kind::ReadAll, None)));
        assert_eq!(parse(&json!({"type": "needs_you", "id": 4})), None);
        assert_eq!(parse(&json!({"type": "needs_you_cleared", "host_id": 1, "terminal_id": "t"})), None);
        assert_eq!(parse(&json!({"id": 4})), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::needs_you::NeedsYouNotice;
    use crate::{JaitCore, LiveState};
    use jait_data::fake_cable::{eventually, FakeCable};
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(5);
    const PATH: &str = "/api/v1/notifications";

    #[derive(Default)]
    struct Decisions(Mutex<Vec<NotificationPoll>>, Mutex<Vec<NeedsYouDecision>>);
    impl NoticeListener for Decisions {
        fn on_notice_decision(&self, d: NotificationPoll) {
            self.0.lock().unwrap().push(d);
        }
        fn on_needs_you_decision(&self, d: NeedsYouDecision) {
            self.1.lock().unwrap().push(d);
        }
    }
    impl Decisions {
        fn take(&self) -> Vec<NotificationPoll> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
        fn wait_needs_you(&self) -> NeedsYouDecision {
            assert!(eventually(WAIT, || !self.1.lock().unwrap().is_empty()), "no needs-you decision arrived");
            let mut all = std::mem::take(&mut *self.1.lock().unwrap());
            assert_eq!(all.len(), 1, "{all:?}");
            all.remove(0)
        }
        fn wait_one(&self) -> NotificationPoll {
            assert!(eventually(WAIT, || !self.0.lock().unwrap().is_empty()), "no decision arrived");
            let mut all = self.take();
            assert_eq!(all.len(), 1, "{all:?}");
            all.remove(0)
        }
    }

    fn note(id: i64, updated: &str, read: Option<&str>, message: &str) -> serde_json::Value {
        json!({"id": id, "action": "mentioned", "message": message, "read_at": read,
               "created_at": format!("2026-10-31T0{id}:00:00.000Z"), "updated_at": updated,
               "actor": {"id": 1, "name": "Ann"},
               "issue": {"id": 100 + id, "identifier": format!("COR-{id}"), "title": format!("Title {id}"), "team_id": 5}})
    }

    fn feed(rails: &FakeRails, items: Vec<serde_json::Value>) {
        let unread = items.iter().filter(|i| i["read_at"].is_null()).count();
        rails.json("GET", PATH, json!({"notifications": items, "meta": {"unread_count": unread, "server_time": "2026-10-31T12:00:00.000Z"}}));
    }

    const HOSTS: &str = "/api/v1/hosts";

    /// Rails' last-known Hosts: `(host id, [(terminal id, state)])`.
    fn hosts(rails: &FakeRails, rows: &[(i64, &[(&str, &str)])]) {
        let hosts: Vec<_> = rows
            .iter()
            .map(|(id, terms)| {
                json!({"id": id, "status": "online",
                       "terminals": terms.iter().map(|(t, s)| json!({"id": t, "state": s})).collect::<Vec<_>>()})
            })
            .collect();
        rails.json("GET", HOSTS, json!({"hosts": hosts}));
    }

    fn tags(v: &[NeedsYouNotice]) -> Vec<&str> {
        v.iter().map(|n| n.tag.as_str()).collect()
    }

    fn tag(d: &NotificationPoll) -> (Vec<(String, bool, String)>, Vec<String>) {
        match d {
            NotificationPoll::Polled { raise, clear } => {
                (raise.iter().map(|n| (n.tag.clone(), n.replaces, n.headline.clone())).collect(), clear.clone())
            }
            other => panic!("expected Polled, got {other:?}"),
        }
    }

    /// One base URL (the cable's) serving both `/cable` and the REST API; the
    /// core is Live and past its baseline connect poll of an empty feed.
    fn live(name: &str) -> (FakeRails, FakeCable, Arc<JaitCore>, Arc<Decisions>) {
        live_timed(name, None)
    }

    /// As [`live`], with the reconnect loop's clocks shrunk when `timing` is given.
    fn live_timed(name: &str, timing: Option<jait_data::live::LiveTiming>) -> (FakeRails, FakeCable, Arc<JaitCore>, Arc<Decisions>) {
        let rails = FakeRails::start();
        let cable = FakeCable::start();
        cable.serve_rest_from(&rails);
        feed(&rails, vec![]);
        hosts(&rails, &[]);
        let dir = std::env::temp_dir().join(format!("jait-notices-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = JaitCore::new(dir.join("db.sqlite").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        core.set_credentials(cable.base_url(), "tok".into()).unwrap();
        let decisions = Arc::new(Decisions::default());
        core.set_notice_listener(Some(decisions.clone()));
        if let Some(t) = timing {
            core.live.set_timing(t);
        }
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        assert!(eventually(WAIT, || rails.requests_to("GET", PATH).len() == 1), "connect poll");
        assert!(eventually(WAIT, || cable.open_connections() == 1));
        (rails, cable, core, decisions)
    }

    #[test]
    fn a_created_event_fetches_then_raises() {
        let (rails, cable, _core, d) = live("created");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "Ann mentioned you on COR-1")]);
        cable.broadcast(json!({"type": "notification_created", "id": 1}));
        assert_eq!(tag(&d.wait_one()), (vec![("notification-1".into(), false, "Ann mentioned you on COR-1".into())], vec![]));
        assert_eq!(rails.requests_to("GET", PATH).len(), 2);
    }

    #[test]
    fn an_updated_rollup_replaces_by_tag() {
        let (rails, cable, _core, d) = live("rollup");
        feed(&rails, vec![note(3, "2026-10-31T03:00:00.000Z", None, "Ann created 2 issues")]);
        cable.broadcast(json!({"type": "notification_created", "id": 3}));
        d.wait_one();
        feed(&rails, vec![note(3, "2026-10-31T04:00:00.000Z", None, "Ann created 5 issues")]);
        cable.broadcast(json!({"type": "notification_updated", "id": 3}));
        assert_eq!(tag(&d.wait_one()), (vec![("notification-3".into(), true, "Ann created 5 issues".into())], vec![]));
    }

    #[test]
    fn read_and_read_all_clear_without_a_fetch() {
        let (rails, cable, _core, d) = live("clear");
        feed(&rails, vec![
            note(1, "2026-10-31T01:00:00.000Z", None, "a"),
            note(2, "2026-10-31T02:00:00.000Z", None, "b"),
        ]);
        cable.broadcast(json!({"type": "notification_created", "id": 2}));
        let first = d.wait_one();
        assert_eq!(tag(&first).0.len(), 2);
        let fetches = rails.requests_to("GET", PATH).len();

        cable.broadcast(json!({"type": "notification_read", "id": 1}));
        assert_eq!(tag(&d.wait_one()), (vec![], vec!["notification-1".to_string()]));
        cable.broadcast(json!({"type": "notification_read_all"}));
        assert_eq!(tag(&d.wait_one()), (vec![], vec!["notification-2".to_string()]));
        assert_eq!(rails.requests_to("GET", PATH).len(), fetches);

        // Already clear: a repeat decides nothing.
        cable.broadcast(json!({"type": "notification_read", "id": 1}));
        cable.broadcast(json!({"type": "notification_created", "id": 9})); // sentinel: a later event is still handled
        feed(&rails, vec![note(4, "2026-10-31T04:00:00.000Z", None, "sentinel")]);
        assert_eq!(tag(&d.wait_one()).0[0].0, "notification-4");
    }

    #[test]
    fn a_failed_fetch_is_the_fallback_decision() {
        let (rails, cable, _core, d) = live("fail");
        rails.on("GET", PATH, |_| Reply { status: 500, body: json!({"error": "boom"}) });
        cable.broadcast(json!({"type": "notification_created", "id": 1}));
        assert!(matches!(d.wait_one(), NotificationPoll::Failed { .. }));
    }

    fn fast() -> jait_data::live::LiveTiming {
        jait_data::live::LiveTiming {
            stale_after: Duration::from_millis(400),
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(300),
        }
    }

    #[test]
    fn a_reconnect_polls_and_raises_what_was_missed() {
        let (rails, cable, _core, d) = live_timed("missed", Some(fast()));
        // Events while the socket was down never arrive; the poll on the automatic resubscribe finds them.
        cable.refuse_handshakes(1);
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "missed one")]);
        cable.drop_connections();
        assert_eq!(tag(&d.wait_one()), (vec![("notification-1".into(), false, "missed one".into())], vec![]));
        assert_eq!(cable.subscribe_identifiers().len(), 2);
        assert_eq!(rails.requests_to("GET", PATH).len(), 2);
        // Missed reads clear the same way.
        feed(&rails, vec![note(1, "2026-10-31T05:00:00.000Z", Some(&jait_data::db::now_iso()), "missed one")]);
        cable.drop_connections();
        assert_eq!(tag(&d.wait_one()), (vec![], vec!["notification-1".to_string()]));
    }

    #[test]
    fn a_reconnect_after_a_stale_socket_runs_a_new_notification_poll() {
        let (rails, cable, core, d) = live_timed("stale", Some(fast())); // the cable never pings
        feed(&rails, vec![note(7, "2026-10-31T01:00:00.000Z", None, "while stale")]);
        // The watchdog drops the mute socket, the loop reconnects, and the confirmed subscribe polls again.
        assert!(eventually(WAIT, || cable.handshakes().len() >= 2), "reconnected");
        assert!(eventually(WAIT, || rails.requests_to("GET", PATH).len() >= 2), "second poll");
        assert_eq!(tag(&d.wait_one()), (vec![("notification-7".into(), false, "while stale".into())], vec![]));
        assert_ne!(core.live_state(), LiveState::Stopped);
    }

    #[test]
    fn a_quiet_or_failed_connect_poll_says_nothing_and_stopped_connections_stay_silent() {
        let (rails, cable, core, d) = live_timed("quiet", Some(fast()));
        rails.on("GET", PATH, |_| Reply { status: 500, body: json!({"error": "boom"}) });
        cable.drop_connections();
        assert!(eventually(WAIT, || rails.requests_to("GET", PATH).len() == 2));
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        std::thread::sleep(Duration::from_millis(200));
        assert!(d.take().is_empty());

        core.stop_live();
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "x")]);
        cable.broadcast(json!({"type": "notification_created", "id": 1}));
        std::thread::sleep(Duration::from_millis(200));
        assert!(d.take().is_empty());
    }

    #[test]
    fn needs_you_events_raise_and_clear_by_host_and_terminal() {
        let (_rails, cable, core, d) = live("ny-events");
        cable.broadcast(json!({"type": "needs_you", "host_id": 12, "terminal_id": "t1"}));
        let raised = d.wait_needs_you();
        assert_eq!(tags(&raised.raise), ["needs-you-12-t1"]);
        assert_eq!(raised.raise[0].group, "needs-you-host-12");
        assert_eq!((raised.raise[0].host_id.as_str(), raised.raise[0].terminal_id.as_str()), ("12", "t1"));
        assert_eq!(raised.raise[0].headline, "A Terminal needs you");
        assert!(raised.clear.is_empty());

        // A name the phone already knows goes in; nothing else changes.
        core.set_terminal_name("12".into(), "t2".into(), Some("deploy".into()));
        cable.broadcast(json!({"type": "needs_you", "host_id": "12", "terminal_id": "t2"}));
        assert_eq!(d.wait_needs_you().raise[0].headline, "deploy needs you");

        cable.broadcast(json!({"type": "needs_you.cleared", "host_id": 12, "terminal_id": "t1"}));
        let cleared = d.wait_needs_you();
        assert!(cleared.raise.is_empty());
        assert_eq!((cleared.clear[0].tag.as_str(), cleared.clear[0].group.as_str()), ("needs-you-12-t1", "needs-you-host-12"));

        // Malformed (no terminal) and Inbox events leave it alone.
        cable.broadcast(json!({"type": "needs_you", "host_id": 12}));
        cable.broadcast(json!({"type": "needs_you", "host_id": 13, "terminal_id": "z"})); // sentinel
        assert_eq!(tags(&d.wait_needs_you().raise), ["needs-you-13-z"]);
        assert!(d.take().is_empty());
    }

    #[test]
    fn the_terminal_on_screen_raises_no_notice() {
        let (_rails, cable, core, d) = live("ny-focus");
        core.set_focused_terminal(Some("12".into()), Some("t1".into()));
        cable.broadcast(json!({"type": "needs_you", "host_id": 12, "terminal_id": "t1"}));
        cable.broadcast(json!({"type": "needs_you", "host_id": 12, "terminal_id": "t2"})); // sentinel
        assert_eq!(tags(&d.wait_needs_you().raise), ["needs-you-12-t2"]);
        core.set_focused_terminal(None, None);
        std::thread::sleep(Duration::from_millis(200));
        assert!(d.take().is_empty());
        cable.broadcast(json!({"type": "needs_you", "host_id": 12, "terminal_id": "t1"}));
        assert_eq!(tags(&d.wait_needs_you().raise), ["needs-you-12-t1"]);
    }

    #[test]
    fn a_reconnect_fetches_hosts_and_catches_needs_you_up() {
        let (rails, cable, core, d) = live_timed("ny-catchup", Some(fast()));
        cable.ping_every(Some(Duration::from_millis(50))); // later sockets stay fresh
        assert!(eventually(WAIT, || !rails.requests_to("GET", HOSTS).is_empty()), "the first connect fetches too");

        // A Terminal started Needing you while the socket was down.
        hosts(&rails, &[(7, &[("a", "needs_you"), ("b", "working")]), (8, &[("c", "needs_you")])]);
        cable.drop_connections();
        let up = d.wait_needs_you();
        assert_eq!(tags(&up.raise), ["needs-you-7-a", "needs-you-8-c"]);
        assert!(up.clear.is_empty());
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));

        // Reconnect with the same state: already raised, nothing to say.
        let before = rails.requests_to("GET", HOSTS).len();
        cable.drop_connections();
        assert!(eventually(WAIT, || rails.requests_to("GET", HOSTS).len() > before));
        assert!(eventually(WAIT, || cable.open_connections() == 1));
        std::thread::sleep(Duration::from_millis(200));
        assert!(d.1.lock().unwrap().is_empty());

        // 7/a stopped Needing you during the next drop; 8/d started.
        hosts(&rails, &[(7, &[("a", "idle")]), (8, &[("c", "needs_you"), ("d", "needs_you")])]);
        cable.drop_connections();
        let up = d.wait_needs_you();
        assert_eq!(tags(&up.raise), ["needs-you-8-d"]);
        assert_eq!(up.clear.iter().map(|c| c.tag.as_str()).collect::<Vec<_>>(), ["needs-you-7-a"]);
    }

    #[test]
    fn a_failed_hosts_fetch_on_connect_is_silent_and_retried_on_the_next_one() {
        let (rails, cable, core, d) = live_timed("ny-fail", Some(fast()));
        rails.on("GET", HOSTS, |_| Reply { status: 500, body: json!({"error": "boom"}) });
        cable.drop_connections();
        assert!(eventually(WAIT, || rails.requests_to("GET", HOSTS).len() == 2));
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        std::thread::sleep(Duration::from_millis(200));
        assert!(d.1.lock().unwrap().is_empty() && d.take().is_empty());

        hosts(&rails, &[(7, &[("a", "needs_you")])]);
        cable.drop_connections();
        assert_eq!(tags(&d.wait_needs_you().raise), ["needs-you-7-a"]);
    }
}
