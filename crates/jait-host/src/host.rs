//! The Host entry point: open the store, bind the socket, serve clients.
//!
//! `Host::start(DataDir)` is used by the `jait-host` binary and by tests alike.
//! It must be called inside a tokio runtime. Dropping a `Host` (or calling
//! [`Host::shutdown`]) stops accepting, closes every connection and releases the
//! socket and lock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jait_proto::control::Event;
use rusqlite::Connection;
use tokio::sync::{broadcast, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::roster::Roster;
use crate::socket::{BindError, Listener};
use crate::store::{self, DataDir, StoreError};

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
}

impl Ctx {
    /// Push an event to every connected client. No clients is fine.
    pub fn broadcast(&self, event: Event) {
        let _ = self.events.send(event);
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
}

impl Host {
    /// Open the store in `data_dir`, bind its socket and start serving.
    pub fn start(data_dir: DataDir) -> Result<Host, StartError> {
        let conn = store::open(&data_dir).map_err(StartError::Store)?;
        let listener = Listener::bind(data_dir.path()).map_err(StartError::Bind)?;
        let socket_path = listener.path().to_path_buf();
        let (events, _) = broadcast::channel(256);
        let roster = Roster::load(&conn, events.clone()).map_err(|e| StartError::Store(e.into()))?;
        let ctx = Arc::new(Ctx {
            data_dir,
            db: Mutex::new(conn),
            events,
            roster,
            pairing: Default::default(),
        });
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(accept_loop(listener, ctx.clone(), stop_rx));
        Ok(Host { ctx, socket_path, stop, task: Some(task) })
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
                    // Handshake in the connection's own task: a slow client cannot stall accept.
                    if let Ok(conn) = peer.handshake().await {
                        crate::session::serve(ctx, conn, stop).await;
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
