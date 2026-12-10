//! The Live connection (ADR 0015, JRAN-146): an ActionCable socket to Rails
//! with the phone's user token, subscribed to the per-user `LiveChannel`.
//!
//! The app starts it with [`JaitCore::start_live`] (from the foreground
//! service) and stops it with [`JaitCore::stop_live`]; [`LiveState`] says where
//! it is, readable with [`JaitCore::live_state`] and pushed to a
//! [`LiveListener`]. A refusal (a 401 or 403 at the handshake, or ActionCable's
//! `unauthorized` disconnect) ends the connection as `Unauthorized` and leaves
//! the session alone (JRAN-229, ADR 0015): only a sync or Notification poll 401
//! signs the phone out. A server without bearer-token ActionCable auth, or with
//! a stricter Origin policy, refuses the socket while REST accepts the same
//! token, so a refusal says nothing about the token. The app falls back to the
//! Notification poll. The socket itself is `jait_data::live`; this file holds
//! the state and the lifecycle.
//!
//! The connection keeps itself up (JRAN-151): a socket that errors, closes or
//! goes 6 s without an ActionCable ping is dropped and re-opened with a capped
//! backoff, reporting `Connecting` meanwhile. `Stopped` is only ever the
//! caller's `stop_live`. [`JaitCore::reconnect_now`] is the hint for a network
//! change: drop the socket and reconnect at once. Sockets are never bound to a
//! network, so the new connection follows the new default network.
//!
//! Inbox events and the poll on each (re)subscribe live in `live_notices`
//! (JRAN-152); Needs you (JRAN-158, JRAN-162) in `needs_you`.

use std::sync::{Arc, Mutex};

use jait_data::live::{self as socket, LiveHandle, LiveParams, LiveTiming};

use crate::live_notices::{InboxFeed, NoticeListener};
use crate::needs_you::NeedsYouState;
use crate::session::SessionState;
use crate::{CoreError, JaitCore};

/// Where the Live connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LiveState {
    /// Connecting, or connected and waiting for the subscription to be confirmed.
    Connecting,
    /// Subscribed to `LiveChannel`: events will arrive.
    Live,
    /// Not running: never started, or `stop_live` was called. A socket that
    /// ends or goes quiet is `Connecting` again while it retries, not `Stopped`.
    Stopped,
    /// Rails refused the connection. It is stopped and does not retry; the
    /// session is untouched (a refusal is not a sign-out, JRAN-229), so the app
    /// keeps polling. `start_live` makes a fresh attempt.
    Unauthorized,
}

impl From<socket::LiveState> for LiveState {
    fn from(s: socket::LiveState) -> Self {
        match s {
            socket::LiveState::Connecting => LiveState::Connecting,
            socket::LiveState::Live => LiveState::Live,
            socket::LiveState::Stopped => LiveState::Stopped,
            socket::LiveState::Unauthorized => LiveState::Unauthorized,
        }
    }
}

/// Told whenever [`LiveState`] changes, including by `start_live` (to
/// `Connecting`) and `stop_live` (to `Stopped`), so one Flow can follow it.
///
/// THREADING: called on a `jait-tokio` runtime thread, or on the thread that
/// called `start_live` / `stop_live`. Hop off it before touching UI and return
/// quickly. Do not call back into the core from it.
#[uniffi::export(with_foreign)]
pub trait LiveListener: Send + Sync {
    fn on_live_state(&self, state: LiveState);
}

#[derive(Clone)]
pub(crate) struct Live(Arc<Mutex<Inner>>);

struct Inner {
    state: LiveState,
    listener: Option<Arc<dyn LiveListener>>,
    /// Bumped by each start and stop, so a stale connection's late report is dropped.
    generation: u64,
    handle: Option<LiveHandle>,
    /// Hears the Inbox raise / replace / clear decisions (JRAN-152).
    notices: Option<Arc<dyn NoticeListener>>,
    /// What Needs you notices are up, and the Terminal names the phone knows (JRAN-158).
    needs_you: Arc<Mutex<NeedsYouState>>,
    /// The reconnect loop's clocks; tests shrink them.
    timing: LiveTiming,
}

impl Live {
    pub(crate) fn new() -> Self {
        Live(Arc::new(Mutex::new(Inner { state: LiveState::Stopped, listener: None, generation: 0, handle: None, notices: None, needs_you: Arc::default(), timing: LiveTiming::default() })))
    }

    /// Test hook: shrink the reconnect loop's clocks before `start_live`.
    #[cfg(test)]
    pub(crate) fn set_timing(&self, timing: LiveTiming) {
        self.0.lock().unwrap().timing = timing;
    }

    /// Move to `state` if `generation` is still current; tell the listener on a change.
    fn report(&self, generation: u64, state: LiveState) -> bool {
        let listener = {
            let mut i = self.0.lock().unwrap();
            if i.generation != generation || i.state == state {
                return false;
            }
            i.state = state;
            i.listener.clone()
        };
        if let Some(l) = listener {
            l.on_live_state(state);
        }
        true
    }
}

#[uniffi::export]
impl JaitCore {
    /// Register (or remove, with `None`) the listener for [`LiveState`] changes.
    pub fn set_live_listener(&self, listener: Option<Arc<dyn LiveListener>>) {
        self.live.0.lock().unwrap().listener = listener;
    }

    /// Register (or remove, with `None`) the listener for Inbox notice decisions
    /// (raise, replace, clear) made from Live connection events and from the
    /// poll run on every (re)connect. See [`NoticeListener`].
    pub fn set_notice_listener(&self, listener: Option<Arc<dyn NoticeListener>>) {
        self.live.0.lock().unwrap().notices = listener;
    }

    /// Tell the core a Terminal's name, from the Host roster the phone already
    /// has, so its Needs you notice can say "{name} needs you". `None` forgets it.
    /// Without a name the notice says "A Terminal needs you".
    pub fn set_terminal_name(&self, host_id: String, terminal_id: String, name: Option<String>) {
        let state = self.live.0.lock().unwrap().needs_you.clone();
        state.lock().unwrap().set_name(host_id, terminal_id, name);
    }

    /// Tell the core which Terminal is on screen (`None` when none is). A Needs
    /// you for it raises nothing, live or in the reconnect catch-up; clearing
    /// focus doesn't raise an alert the user already saw.
    pub fn set_focused_terminal(&self, host_id: Option<String>, terminal_id: Option<String>) {
        let state = self.live.0.lock().unwrap().needs_you.clone();
        state.lock().unwrap().set_focused(host_id.zip(terminal_id));
    }

    /// Where the Live connection is now (`Stopped` before the first start).
    pub fn live_state(&self) -> LiveState {
        self.live.0.lock().unwrap().state
    }

    /// Open the Live connection: connect to Rails with the user token, subscribe
    /// to `LiveChannel`, and report [`LiveState`] as it goes. Returns once the
    /// attempt is started, not when it is `Live`. Idempotent while one is
    /// running; after `Unauthorized` or `Stopped` it starts a fresh attempt.
    /// Errors: `SignedOut` (the session is `SignedOut`), `MissingToken` (no
    /// credentials set).
    pub fn start_live(&self) -> Result<(), CoreError> {
        if self.session.state() == SessionState::SignedOut {
            return Err(CoreError::SignedOut);
        }
        let (base_url, token) = {
            let s = self.settings.lock().unwrap();
            match (s.base_url.clone(), s.token.clone()) {
                (Some(b), Some(t)) => (b, t),
                _ => return Err(CoreError::MissingToken),
            }
        };
        let live = self.live.clone();
        let generation = {
            let mut i = live.0.lock().unwrap();
            if i.handle.as_ref().is_some_and(|h| !h.is_finished()) {
                return Ok(());
            }
            i.generation += 1;
            i.generation
        };
        // Report before spawning so `Connecting` is always first, and in order.
        live.report(generation, LiveState::Connecting);
        // Inbox: every confirmed subscribe (the on-connect hook) polls, and
        // id-only events raise, replace and clear. Work is serialised on one task.
        let needs_you = live.0.lock().unwrap().needs_you.clone();
        let feed = {
            let (cur, slot) = (live.clone(), live.clone());
            InboxFeed::start(
                self.runtime.handle(),
                self.storage().clone(),
                self.settings.clone(),
                self.emitter.clone(),
                self.session.clone(),
                self.rails_hosts.clone(),
                needs_you,
                Arc::new(move || cur.0.lock().unwrap().generation == generation),
                Arc::new(move || slot.0.lock().unwrap().notices.clone()),
            )
        };
        let (on_live, on_connect_feed) = (live.clone(), feed.clone());
        let on_state: Arc<dyn Fn(socket::LiveState) + Send + Sync> = Arc::new(move |s| {
            if s == socket::LiveState::Live {
                on_connect_feed.on_connect(); // the on-connect hook: runs on every subscribe
            }
            // A refusal is reported, never turned into a sign-out (JRAN-229).
            on_live.report(generation, LiveState::from(s));
        });
        // Inbox events (JRAN-152) and Needs you events (JRAN-158).
        let on_message: Arc<dyn Fn(serde_json::Value) + Send + Sync> = Arc::new(move |m| feed.on_message(&m));
        let timing = live.0.lock().unwrap().timing;
        let handle = socket::spawn_with_timing(self.runtime.handle(), LiveParams { base_url, token }, timing, on_state, on_message);
        let mut i = live.0.lock().unwrap();
        if i.generation == generation {
            i.handle = Some(handle);
        } else {
            let mut handle = handle; // stopped while starting
            handle.stop();
        }
        Ok(())
    }

    /// The default network changed (or came back): drop the current socket and
    /// reconnect immediately, skipping any backoff wait. A no-op when the Live
    /// connection is not running (it does not start one) or is `Unauthorized`.
    pub fn reconnect_now(&self) {
        if let Some(h) = self.live.0.lock().unwrap().handle.as_ref() {
            h.reconnect_now();
        }
    }

    /// Close the Live connection and report `Stopped`. Returns without waiting
    /// for the socket to close. A no-op when not running (an `Unauthorized`
    /// stays `Unauthorized`).
    pub fn stop_live(&self) {
        let (handle, listener) = {
            let mut i = self.live.0.lock().unwrap();
            i.generation += 1; // a late report from the closing socket is dropped
            let handle = i.handle.take();
            let changed = !matches!(i.state, LiveState::Stopped | LiveState::Unauthorized);
            if changed {
                i.state = LiveState::Stopped;
            }
            (handle, if changed { i.listener.clone() } else { None })
        };
        if let Some(mut h) = handle {
            h.stop();
        }
        if let Some(l) = listener {
            l.on_live_state(LiveState::Stopped);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionListener;
    use jait_data::fake_cable::{eventually, FakeCable};
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(5);

    #[derive(Default)]
    struct States(Mutex<Vec<LiveState>>);
    impl LiveListener for States {
        fn on_live_state(&self, state: LiveState) {
            self.0.lock().unwrap().push(state);
        }
    }
    #[derive(Default)]
    struct Sessions(Mutex<Vec<SessionState>>);
    impl SessionListener for Sessions {
        fn on_session_state(&self, state: SessionState) {
            self.0.lock().unwrap().push(state);
        }
    }

    fn core(name: &str, cable: &FakeCable, token: &str) -> (Arc<JaitCore>, Arc<States>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("jait-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = JaitCore::new(dir.join("db.sqlite").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        core.set_credentials(cable.base_url(), token.into()).unwrap();
        let states = Arc::new(States::default());
        core.set_live_listener(Some(states.clone()));
        (core, states, dir)
    }

    #[test]
    fn start_connects_subscribes_and_reports_live_then_stop_closes() {
        let cable = FakeCable::start();
        let (core, states, dir) = core("run", &cable, "tok");
        assert_eq!(core.live_state(), LiveState::Stopped);
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        assert_eq!(cable.handshakes()[0].authorization.as_deref(), Some("Bearer tok"));
        assert_eq!(cable.subscribe_identifiers().len(), 1);

        core.start_live().unwrap(); // idempotent while running
        assert_eq!(cable.handshakes().len(), 1);

        core.stop_live();
        assert_eq!(core.live_state(), LiveState::Stopped);
        assert!(eventually(WAIT, || cable.open_connections() == 0));
        assert_eq!(*states.0.lock().unwrap(), vec![LiveState::Connecting, LiveState::Live, LiveState::Stopped]);

        core.start_live().unwrap(); // and can start again
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        assert_eq!(cable.handshakes().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_refusal_stops_live_and_leaves_the_session_signed_in() {
        let cable = FakeCable::start();
        cable.require_token("right");
        let (core, states, dir) = core("401", &cable, "refused");
        let sessions = Arc::new(Sessions::default());
        core.set_session_listener(Some(sessions.clone()));
        let before = core.session_state();
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Unauthorized));
        std::thread::sleep(Duration::from_millis(200)); // room for a late sign-out, which must not come
        assert_eq!(core.session_state(), before);
        assert_ne!(core.session_state(), SessionState::SignedOut);
        assert!(sessions.0.lock().unwrap().is_empty());
        assert_eq!(*states.0.lock().unwrap(), vec![LiveState::Connecting, LiveState::Unauthorized]);
        assert_eq!(cable.handshakes().len(), 1); // no retry loop against a refusing server
        core.stop_live(); // stays Unauthorized
        assert_eq!(core.live_state(), LiveState::Unauthorized);
        core.start_live().unwrap(); // a fresh attempt is allowed
        assert!(eventually(WAIT, || cable.handshakes().len() == 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn start_needs_credentials() {
        let dir = std::env::temp_dir().join(format!("jait-live-nocred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = JaitCore::new(dir.join("db.sqlite").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        assert!(matches!(core.start_live(), Err(CoreError::MissingToken)));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn fast(core: &JaitCore) {
        core.live.0.lock().unwrap().timing = LiveTiming {
            stale_after: Duration::from_millis(300),
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(400),
        };
    }

    #[test]
    fn an_unreachable_server_stays_connecting_and_retries_until_stopped() {
        let dir = std::env::temp_dir().join(format!("jait-live-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = JaitCore::new(dir.join("db.sqlite").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        core.set_credentials("http://127.0.0.1:1".into(), "t".into()).unwrap();
        fast(&core);
        let states = Arc::new(States::default());
        core.set_live_listener(Some(states.clone()));
        core.start_live().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(core.live_state(), LiveState::Connecting);
        core.stop_live();
        assert_eq!(*states.0.lock().unwrap(), vec![LiveState::Connecting, LiveState::Stopped]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_mute_server_goes_stale_and_the_core_comes_back_live() {
        let cable = FakeCable::start(); // never pings
        let (core, states, dir) = core("stale", &cable, "tok");
        fast(&core);
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        assert!(eventually(WAIT, || cable.handshakes().len() >= 2));
        assert!(states.0.lock().unwrap().contains(&LiveState::Connecting));
        assert!(!states.0.lock().unwrap().contains(&LiveState::Stopped));
        core.stop_live();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reconnect_now_reconnects_at_once_and_is_a_no_op_when_not_running() {
        let cable = FakeCable::start();
        let (core, _states, dir) = core("nudge", &cable, "tok");
        core.reconnect_now(); // not running: nothing happens
        assert_eq!(core.live_state(), LiveState::Stopped);
        assert_eq!(cable.handshakes().len(), 0);

        core.live.0.lock().unwrap().timing =
            LiveTiming { stale_after: Duration::from_secs(60), backoff_initial: Duration::from_secs(60), backoff_max: Duration::from_secs(60) };
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Live));
        core.reconnect_now();
        assert!(eventually(WAIT, || cable.handshakes().len() == 2 && core.live_state() == LiveState::Live));
        core.stop_live();
        let _ = std::fs::remove_dir_all(dir);
    }
}
