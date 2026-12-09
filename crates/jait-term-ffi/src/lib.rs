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
mod error;
mod handshake;
mod hosts;
mod pairing;
mod secrets;
mod unpair;
pub mod terminal_thread;

pub use changes::{TermChange, TermListener};
pub use error::TermError;
pub use hosts::PairedHost;
pub use pairing::{parse_pair_code, PairListener, PairProgress, PairTarget, RefuseKind};
pub use unpair::{HostCheck, UnpairAllReport};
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
        Ok(Arc::new(Self { dir, secrets, listener, emitter, hosts: Mutex::new(book),
            pairing: Mutex::new(None),
            pair_settings: Mutex::new(Default::default()),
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

impl TermCore {
    /// The data dir this core was opened at.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.dir
    }
}
