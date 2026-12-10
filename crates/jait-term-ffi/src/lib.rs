//! The Terminal companion core for mobile apps (ADR 0013, ADR 0023): one
//! object, [`TermCore`], that Kotlin holds next to `jait-ffi`'s `JaitCore`.
//!
//! It wraps `jait-host-client` (pairing, roster, connection), `jait-term` (the
//! Emulator) and `jait-proto`. Every call from C2 on is one more method on
//! [`TermCore`]; see `notes/jait-term-ffi.md` for the layout and how to add one.
//!
//! Today: open at a data dir with a Kotlin-supplied [`SecretStore`], list the
//! paired Hosts (empty on a fresh dir), and the [`TermListener`] change callback.

mod changes;
mod close;
mod create;
mod error;
mod handshake;
mod hosts;
mod input;
mod live;
mod pairing;
mod rename;
mod roster;
mod screen;
mod scrollback;
mod secrets;
mod start_again;
mod unpair;
mod version;
mod view;
pub mod terminal_thread;

pub use close::CloseOutcome;
pub use changes::{TermChange, TermListener};
pub use error::TermError;
pub use hosts::PairedHost;
pub use input::{KeyMods, TermKey};
pub use live::{ConnectionState, HostConnection};
pub use roster::{StoppedHow, HolderKind, HostRosterView, TabGroup, TermHolder, TermNeed, TermState, TerminalRow};
pub use version::UpdateSide;
pub use screen::{
    AttachStatus, GridCell, GridCursor, GridCursorShape, GridHolder, GridHolderKind, GridRow, TermGrid, ATTR_BOLD,
    ATTR_FAINT, ATTR_ITALIC, ATTR_STRIKE, ATTR_UNDERLINE,
};
pub use pairing::{parse_pair_code, PairListener, PairProgress, PairTarget, RefuseKind};
pub use view::TerminalRef;
pub use unpair::{HostCheck, UnpairAllReport};
pub use scrollback::{LinkSpan, ScrolledGrid, TermLink};
pub use secrets::{SecretStore, SecretStoreError};

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

uniffi::setup_scaffolding!();

/// The one object the app holds. Open it once at startup.
#[derive(uniffi::Object)]
pub struct TermCore {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    listener: changes::ListenerSlot,
    emitter: changes::Emitter,
    hosts: Mutex<hosts::HostBook>,
    /// The running `pair` call's cancel switch.
    pairing: Mutex<Option<Arc<tokio::sync::Notify>>>,
    pair_settings: Mutex<pairing::PairSettings>,
    /// The Host connections, started on first use.
    live: std::sync::OnceLock<live::Live>,
    roster: Arc<roster::RosterStore>,
    rename_replies: Arc<rename::RenameReplies>,
    closer: Arc<close::Waiters>,
    creates: Arc<create::Creates>,
    screen: Arc<screen::ScreenStore>,
    view: Arc<view::ViewStore>,
    me: std::sync::Weak<TermCore>,
}

#[uniffi::export]
impl TermCore {
    /// Open the core on `data_dir` (created if missing; the app passes Android's
    /// files dir, the core never looks a path up). `secrets` keeps each Host's
    /// device secret in the Keystore: the core never writes one to disk.
    #[uniffi::constructor]
    pub fn new(data_dir: String, secrets: Arc<dyn SecretStore>) -> Result<Arc<Self>, TermError> {
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir).map_err(|e| TermError::Storage(e.to_string()))?;
        let book = hosts::HostBook::open(&dir)?;
        let listener: changes::ListenerSlot = Arc::new(Mutex::new(None));
        let emitter = changes::start_dispatcher(listener.clone()).map_err(|e| TermError::Setup(e.to_string()))?;
        Ok(Arc::new_cyclic(|me| Self {
            dir,
            secrets,
            listener,
            roster: Arc::new(roster::RosterStore::new(emitter.clone())),
            screen: Arc::new(screen::ScreenStore::new(emitter.clone())),
            emitter,
            view: Default::default(),
            closer: Default::default(),
            creates: Default::default(),
            hosts: Mutex::new(book),
            pairing: Mutex::new(None),
            pair_settings: Mutex::new(Default::default()),
            live: std::sync::OnceLock::new(),
            rename_replies: Default::default(),
            me: me.clone(),
        }))
    }

    /// Register (or, with `None`, remove) the one change listener. See
    /// [`TermListener`] for the thread it is called on.
    pub fn set_listener(&self, listener: Option<Arc<dyn TermListener>>) {
        *self.listener.lock().unwrap() = listener;
    }

    /// The paired Hosts, oldest pairing first. Empty on a fresh data dir.
    pub fn hosts(&self) -> Vec<PairedHost> {
        self.hosts.lock().unwrap().list()
    }
}

#[uniffi::export]
impl TermCore {
    /// Start (or keep) one connection to every paired Host. Returns at once;
    /// progress is `TermChange::Connection` and `host_connections()`. Safe to
    /// call again (new pairings, app foregrounded): only missing connections
    /// start. Call with the app's foreground lifecycle.
    pub fn connect(&self) -> Result<(), TermError> {
        let Some(core) = self.me.upgrade() else { return Ok(()) };
        let live = self.live()?;
        let ids: Vec<String> = self.hosts().into_iter().filter(|h| !h.not_paired).map(|h| h.host_id).collect();
        live.start(&core, ids);
        Ok(())
    }

    /// Close every Host connection and stop reconnecting (app backgrounded).
    /// States go back to `Idle`.
    pub fn disconnect(&self) {
        if let Some(live) = self.live.get() {
            live.stop_all();
        }
    }

    /// The network changed or the user tapped Retry: skip the backoff and dial
    /// now. A connection that looks up is dropped and redialed (it may be dead
    /// on the old network). No-op before `connect()`.
    pub fn reconnect_now(&self) {
        if let Some(live) = self.live.get() {
            live.nudge();
        }
    }

    /// Each paired Host's connection state and last-connected time, in `hosts()`
    /// order. Re-run on `TermChange::Connection` and `TermChange::Hosts`.
    pub fn host_connections(&self) -> Vec<HostConnection> {
        self.hosts()
            .into_iter()
            .map(|h| {
                let (state, detail) = if h.not_paired {
                    (ConnectionState::NotPaired, None)
                } else {
                    self.live.get().and_then(|l| l.state_of(&h.host_id)).unwrap_or((ConnectionState::Idle, None))
                };
                let update_jait = self.screen.notices.update_jait(&h.host_id);
                HostConnection { host_id: h.host_id, state, last_connected: h.last_connected, detail, update_jait }
            })
            .collect()
    }

    /// Every paired Host's Terminals grouped by desktop Tab (C6), in `hosts()`
    /// order. A Host with no connection yet has `loaded = false` and no Tabs.
    /// Re-run on `TermChange::Roster` (and `TermChange::Hosts`).
    pub fn roster(&self) -> Vec<HostRosterView> {
        self.hosts().into_iter().map(|h| self.host_roster(h.host_id)).collect()
    }

    /// One Host's roster; the same as its entry in `roster()`.
    pub fn host_roster(&self, host_id: String) -> HostRosterView {
        self.roster.view(&host_id).unwrap_or(HostRosterView { host_id, has_tabs: false, loaded: false, tabs: vec![] })
    }

    /// Rename a Terminal (C16). Blocks until the Host answers: call off the
    /// main thread, never from a callback. The name is trimmed; an empty or
    /// whitespace-only one throws `EmptyName` without calling the Host. Needs a
    /// live connection (`NotConnected`); a Host refusal is `HostRefused`. The
    /// new name reaches `roster()` (and every other client) through the Host.
    pub fn rename(&self, host_id: String, terminal_id: String, name: String) -> Result<(), TermError> {
        self.rename_impl(&host_id, &terminal_id, &name)
    }

    /// What Rails last heard: the Host reported `asleep` (or not). While a Host
    /// cannot be reached and this is true its state is `Asleep`, not `CantReach`.
    /// Rails state is a hint only; a live connection always wins.
    pub fn note_host_asleep(&self, host_id: String, asleep: bool) {
        if let Ok(live) = self.live() {
            live.note_asleep(&host_id, asleep);
        }
    }
}

impl TermCore {
    fn live(&self) -> Result<&live::Live, TermError> {
        if let Some(l) = self.live.get() {
            return Ok(l);
        }
        let l = live::Live::new(self.emitter.clone()).map_err(|e| TermError::Setup(e.to_string()))?;
        let store = self.roster.clone();
        l.add_consumer(Arc::new(move |host_id, ev| store.on_live(host_id, ev)));
        let replies = self.rename_replies.clone();
        l.add_consumer(Arc::new(move |host_id, ev| replies.on_live(host_id, ev)));
        let closer = self.closer.clone();
        l.add_consumer(Arc::new(move |host_id, ev| closer.on_live(host_id, ev)));
        let creates = self.creates.clone();
        l.add_consumer(Arc::new(move |host_id, ev| creates.on_live(host_id, ev)));
        let screen = self.screen.clone();
        l.add_consumer(Arc::new(move |host_id, ev| screen.on_live(host_id, ev)));
        let view = self.view.clone();
        l.add_consumer(Arc::new(move |host_id, ev| view.on_live(host_id, ev)));
        let store = self.roster.clone();
        let screen = self.screen.clone();
        l.set_resume_provider(Arc::new(move |host_id| (screen.resume_points(host_id), store.revision(host_id))));
        Ok(self.live.get_or_init(|| l))
    }

    /// A pairing was stored: connect it too if the app is connected.
    pub(crate) fn host_paired(&self, host_id: &str) {
        if let (Some(live), Some(core)) = (self.live.get(), self.me.upgrade()) {
            if live.wanted() {
                live.start(&core, vec![host_id.to_string()]);
            }
        }
    }

    /// Unpair or forget: stop that Host's connection first.
    pub(crate) fn stop_host_connection(&self, host_id: &str) {
        if let Some(live) = self.live.get() {
            live.stop_host(host_id);
        }
        self.roster.forget(host_id);
        self.screen.forget(host_id);
        self.view.forget(host_id);
    }

    /// The data dir this core was opened at.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.dir
    }
}
