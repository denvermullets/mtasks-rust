//! The Host entry point: open the store, bind the socket, serve clients.
//!
//! `Host::start(DataDir)` is used by the `jait-host` binary and by tests alike.
//! It must be called inside a tokio runtime. Dropping a `Host` (or calling
//! [`Host::shutdown`]) stops accepting, closes every connection and releases the
//! socket and lock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jait_proto::control::{Event, TerminalState};
use rusqlite::Connection;
use tokio::sync::{broadcast, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::roster::Roster;
use crate::socket::{BindError, Listener};
use crate::store::{self, DataDir, StoreError};
use crate::tailnet::Tailscale;

/// Shared state every call handler gets.
pub struct Ctx {
    pub data_dir: DataDir,
    /// The Host store. Lock briefly; never hold the guard across an `.await`.
    pub db: Mutex<Connection>,
    /// Host-wide events: anything sent here reaches every connected client
    /// (roster deltas, notifications). Per-client frames go through `Session`.
    pub events: broadcast::Sender<Event>,
    /// In-memory Terminal roster; its mutations broadcast the deltas.
    pub roster: Roster,
    /// The live pairing token (in memory only; JRST-852).
    pub pairing: crate::pairing::Pairing,
    /// The running Terminals (PTY + Emulator + seq counter + attached sessions).
    pub live: crate::live::Live,
    /// Busy / Needs you / Working / Idle memory and the sampler (JRST-804).
    pub status: crate::status::Status,
    /// The idle-sleep assertion, held while any Terminal is Open (JRST-815).
    pub sleep: crate::sleep::SleepGuard,
    /// Git bar data for attached Terminals (JRST-807).
    pub git: crate::git_watch::GitWatch,
    /// Input holders and per-client reported sizes (JRST-800).
    pub input: Mutex<crate::input::Holders>,
    /// A newer Host binary is installed and waiting for the Terminals to end
    /// (set by the upgrade watcher, JRST-842).
    pub update_waiting: std::sync::atomic::AtomicBool,
    /// Tailnet listener state (JRST-850).
    pub tailnet: crate::tailnet::Tailnet,
    /// Live device connections, so removing a device can end them (JRST-857).
    pub device_sessions: crate::device_sessions::DeviceSessions,
    /// Devices' `open_tab` requests waiting on the desktop, and whether one is connected.
    pub tab_requests: crate::tab_requests::TabRequests,
    /// Wakes the Rails reporter when the registration is set or cleared.
    pub rails_kick: Arc<tokio::sync::Notify>,
    /// The deadline for an unauthenticated peer's upgrade + `hello` (tests shorten it).
    hello_timeout: Mutex<std::time::Duration>,
}

impl Ctx {
    /// How long a peer has to upgrade and send `hello` before it is dropped.
    pub fn hello_timeout(&self) -> std::time::Duration {
        *self.hello_timeout.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Tests only: shorten the hello deadline.
    pub fn set_hello_timeout(&self, t: std::time::Duration) {
        *self.hello_timeout.lock().unwrap_or_else(|p| p.into_inner()) = t;
    }

    /// Push an event to every connected client. No clients is fine.
    pub fn broadcast(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// The Rails registration was set or cleared: the reporter starts over.
    pub fn rails_changed(&self) {
        self.rails_kick.notify_one();
    }

    /// Tell every client the Paired device list changed (a device paired or
    /// was removed). Call after the store write.
    pub fn devices_changed(&self) {
        self.broadcast(Event::DevicesChanged {});
    }

    /// Remove a Paired device and close its live connections (JRST-857).
    /// False if there was no such device.
    pub fn remove_device(&self, device_id: &str) -> bool {
        let removed = {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::store::devices::remove(&db, device_id).unwrap_or(false)
        };
        if removed {
            self.close_device_sessions(device_id);
            self.devices_changed();
        }
        removed
    }

    /// End every live connection of one device and release its input (JRST-857).
    pub fn close_device_sessions(&self, device_id: &str) {
        for session_id in self.device_sessions.close_device(device_id) {
            self.release_input(session_id);
        }
    }

    /// End every live device connection (JRST-859).
    pub fn close_all_device_sessions(&self) {
        for session_id in self.device_sessions.close_all() {
            self.release_input(session_id);
        }
    }

    /// If the Mac's Tailscale login is not the one a device paired under, every
    /// pairing is void: delete all devices, close their connections (ADR 0010,
    /// JRST-859). Returns how many were removed. Checked at Host start and
    /// when a device connects, never on a timer.
    pub fn void_pairings_if_login_changed(&self, mac_login: &str) -> usize {
        let removed = {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            let stale = crate::store::devices::list(&db)
                .map(|l| l.iter().any(|d| d.login != mac_login))
                .unwrap_or(false);
            if !stale {
                return 0;
            }
            crate::store::devices::remove_all(&db).unwrap_or(0)
        };
        self.close_all_device_sessions();
        if removed > 0 {
            self.devices_changed();
        }
        removed
    }

    /// Whether a newer Host is waiting to take over (JRST-842).
    pub fn is_update_waiting(&self) -> bool {
        self.update_waiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Record whether an upgrade is waiting; broadcasts only on a change.
    pub fn set_update_waiting(&self, waiting: bool) {
        let before = self.update_waiting.swap(waiting, std::sync::atomic::Ordering::SeqCst);
        if before != waiting {
            self.broadcast(Event::UpdateWaiting { waiting });
        }
    }

    /// Is this Terminal Busy (a program other than the shell is running in
    /// the foreground)? The seam `close` asks before ending a shell. An Open
    /// Terminal asks its live engine; otherwise the roster's `busy` flag is
    /// used. A Stopped Terminal is never Busy.
    pub fn is_busy(&self, terminal_id: &str) -> bool {
        if let Some(busy) = self.live.with_running(terminal_id, |r| r.engine.busy()) {
            return busy;
        }
        self.roster.get(terminal_id).is_some_and(|e| e.busy && e.state != TerminalState::Stopped)
    }

    /// Record these Terminals as Open (durable, one transaction) and clear
    /// any "ended by a crash" mark. Call on the Stopped -> Open transition only
    /// (JRST-844). The roster mark is cleared as one delta.
    pub fn terminals_opened(&self, ids: &[&str]) -> rusqlite::Result<()> {
        {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::store::runs::mark_open(&db, ids)?;
        }
        self.sleep.sync(self.live.open_ids().len());
        self.roster.change(|b| {
            for id in ids {
                if let Some(mut e) = self.roster.get(id) {
                    e.ended = None;
                    b.upsert(e);
                }
            }
        });
        Ok(())
    }

    /// Record these Terminals as Stopped (durable, one transaction). Call on
    /// the Open -> Stopped transition only.
    pub fn terminals_stopped(&self, ids: &[&str]) -> rusqlite::Result<()> {
        let result = {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            crate::store::runs::mark_stopped(&db, ids)
        };
        // The engines are already out of `live` here, so this counts what is left.
        self.sleep.sync(self.live.open_ids().len());
        result
    }
}

#[derive(Debug)]
pub enum StartError {
    Store(StoreError),
    Bind(BindError),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Store(e) => write!(f, "{e}"),
            StartError::Bind(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StartError {}

/// A running Host.
pub struct Host {
    ctx: Arc<Ctx>,
    socket_path: PathBuf,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
    tailnet_task: Option<JoinHandle<()>>,
}

impl Host {
    /// Open the store in `data_dir`, bind its socket and start serving.
    pub fn start(data_dir: DataDir) -> Result<Host, StartError> {
        // Tests (and any run with a test data dir) never touch the machine's Tailscale.
        let tailnet: Option<(Arc<dyn Tailscale>, u16)> = if std::env::var_os("MTASKS_TEST_DATA_DIR").is_some() {
            None
        } else {
            Some((Arc::new(crate::tailnet::Cli), crate::tailnet::PORT))
        };
        Self::start_with(data_dir, tailnet)
    }

    /// Like `start`, with an explicit Tailscale backend and localhost port
    /// (0 = any free port); `None` leaves the tailnet unconfigured.
    pub fn start_with(
        data_dir: DataDir,
        tailnet: Option<(Arc<dyn Tailscale>, u16)>,
    ) -> Result<Host, StartError> {
        let conn = store::open(&data_dir).map_err(StartError::Store)?;
        let listener = Listener::bind(data_dir.path()).map_err(StartError::Bind)?;
        let socket_path = listener.path().to_path_buf();
        let (events, _) = broadcast::channel(256);
        store::runs::recover_after_crash(&conn).map_err(|e| StartError::Store(e.into()))?;
        let roster = Roster::load(&conn, events.clone()).map_err(|e| StartError::Store(e.into()))?;
        let (live, exits, catch_ups) = crate::live::Live::new();
        let ctx = Arc::new(Ctx {
            data_dir,
            db: Mutex::new(conn),
            events,
            roster,
            pairing: Default::default(),
            live,
            status: Default::default(),
            sleep: crate::sleep::SleepGuard::system(),
            git: Default::default(),
            input: Default::default(),
            update_waiting: Default::default(),
            tailnet: Default::default(),
            device_sessions: Default::default(),
            tab_requests: Default::default(),
            rails_kick: Default::default(),
            hello_timeout: Mutex::new(crate::session::HELLO_TIMEOUT),
        });
        crate::live::spawn_reaper(&ctx, exits);
        crate::live::spawn_catch_up(&ctx, catch_ups);
        crate::status::spawn(&ctx);
        crate::git_watch::spawn(&ctx);
        crate::rails_report::spawn(&ctx);
        let (stop, stop_rx) = watch::channel(false);
        let tailnet_task = tailnet
            .clone()
            .map(|(backend, port)| crate::tailnet::spawn(&ctx, backend, port, stop_rx.clone()));
        // A Tailscale login change since the devices paired voids them (JRST-859).
        if let Some((backend, _)) = &tailnet {
            let (backend, ctx) = (backend.clone(), ctx.clone());
            tokio::task::spawn_blocking(move || {
                if let Some(login) = backend.status().and_then(|s| s.login) {
                    ctx.void_pairings_if_login_changed(&login);
                }
            });
        }
        let task = tokio::spawn(accept_loop(listener, ctx.clone(), stop_rx));
        Ok(Host { ctx, socket_path, stop, task: Some(task), tailnet_task })
    }

    pub fn ctx(&self) -> &Arc<Ctx> {
        &self.ctx
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Stop serving and wait until every connection is closed and the socket released.
    pub async fn shutdown(mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        if let Some(task) = self.tailnet_task.take() {
            let _ = task.await;
        }
        self.ctx.live.shutdown_all();
        self.ctx.sleep.sync(0);
        // A clean exit: nothing was ended by a crash (ADR 0008, JRST-844).
        // Recorded before the Tailscale CLI call below, which can be slow.
        {
            let db = self.ctx.db.lock().unwrap_or_else(|p| p.into_inner());
            let _ = store::runs::clear_open(&db);
        }
        // Take our Serve entry down (only ours).
        crate::tailnet::tear_down(&self.ctx).await;
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

async fn accept_loop(listener: Listener, ctx: Arc<Ctx>, mut stop: watch::Receiver<bool>) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            peer = listener.accept() => {
                let Ok(peer) = peer else { continue };
                let ctx = ctx.clone();
                let stop = stop.clone();
                conns.spawn(async move {
                    // Handshake in the connection's own task: a slow client cannot stall accept,
                    // and one that never upgrades is dropped at the hello deadline.
                    if let Ok(Ok(conn)) = tokio::time::timeout(ctx.hello_timeout(), peer.handshake()).await {
                        crate::session::serve(ctx, conn, stop, crate::tailnet::Origin::Local).await;
                    }
                });
            }
            // Reap finished connections so the set does not grow.
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
    // Connections watch `stop` too; wait for them to send their Close frame.
    while conns.join_next().await.is_some() {}
    drop(listener);
}
