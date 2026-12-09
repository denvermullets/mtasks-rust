//! The Live connection (ADR 0015, JRAN-146): an ActionCable socket to Rails
//! with the phone's user token, subscribed to the per-user `LiveChannel`.
//!
//! The app starts it with [`JaitCore::start_live`] (from the foreground
//! service) and stops it with [`JaitCore::stop_live`]; [`LiveState`] says where
//! it is, readable with [`JaitCore::live_state`] and pushed to a
//! [`LiveListener`]. A 401 (a rejected handshake, or ActionCable's
//! `unauthorized` disconnect) ends the connection and flips the session to
//! `SignedOut` exactly as a 401 on sync does. The socket itself is
//! `jait_data::live`; this file holds the state and the lifecycle.
//!
//! Inbox events and the poll on each subscribe live in `live_notices`
//! (JRAN-152). Not here yet: reconnect, backoff and the watchdog (JRAN-151),
//! and Needs you (JRAN-158). A socket that ends for another reason is
//! `Stopped`.

use std::sync::{Arc, Mutex};

use jait_data::live::{self as socket, LiveHandle, LiveParams};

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
    /// Not running: never started, `stop_live` was called, or the socket ended.
    Stopped,
    /// Rails rejected the token. The connection is stopped, and the session is
    /// `SignedOut` (see `SessionListener`); sign in again before `start_live`.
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
}

impl Live {
    pub(crate) fn new() -> Self {
        Live(Arc::new(Mutex::new(Inner { state: LiveState::Stopped, listener: None, generation: 0, handle: None, notices: None, needs_you: Arc::default() })))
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
        let (on_live, on_session, on_connect_feed) = (live.clone(), self.session.clone(), feed.clone());
        let on_state: Arc<dyn Fn(socket::LiveState) + Send + Sync> = Arc::new(move |s| {
            if s == socket::LiveState::Live {
                on_connect_feed.on_connect(); // the on-connect hook: runs on every subscribe
            }
            let state = LiveState::from(s);
            if on_live.report(generation, state) && state == LiveState::Unauthorized {
                on_session.token_rejected();
            }
        });
        // Inbox events (JRAN-152) and Needs you events (JRAN-158).
        let on_message: Arc<dyn Fn(serde_json::Value) + Send + Sync> = Arc::new(move |m| feed.on_message(&m));
        let handle = socket::spawn(self.runtime.handle(), LiveParams { base_url, token }, on_state, on_message);
        let mut i = live.0.lock().unwrap();
        if i.generation == generation {
            i.handle = Some(handle);
        } else {
            let mut handle = handle; // stopped while starting
            handle.stop();
        }
        Ok(())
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
    fn a_401_stops_live_and_signs_the_session_out() {
        let cable = FakeCable::start();
        cable.require_token("right");
        let (core, states, dir) = core("401", &cable, "revoked");
        let sessions = Arc::new(Sessions::default());
        core.set_session_listener(Some(sessions.clone()));
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Unauthorized));
        assert!(eventually(WAIT, || core.session_state() == SessionState::SignedOut));
        assert_eq!(*sessions.0.lock().unwrap(), vec![SessionState::SignedOut]);
        assert_eq!(*states.0.lock().unwrap(), vec![LiveState::Connecting, LiveState::Unauthorized]);
        assert!(matches!(core.start_live(), Err(CoreError::SignedOut)));
        core.stop_live(); // stays Unauthorized
        assert_eq!(core.live_state(), LiveState::Unauthorized);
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

    #[test]
    fn an_unreachable_server_ends_stopped_and_can_be_retried() {
        let dir = std::env::temp_dir().join(format!("jait-live-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = JaitCore::new(dir.join("db.sqlite").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        core.set_credentials("http://127.0.0.1:1".into(), "t".into()).unwrap();
        core.start_live().unwrap();
        assert!(eventually(WAIT, || core.live_state() == LiveState::Stopped));
        core.start_live().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
