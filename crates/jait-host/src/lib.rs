//! The Terminal Host library: everything `jait-host` does, so it can be tested
//! without spawning the binary. No Iced dependency.

/// The Host's version: the app's root `[package]` version (see build.rs).
pub const VERSION: &str = env!("JAIT_APP_VERSION");

use std::sync::{Mutex, MutexGuard};

/// Lock `m`, ignoring poison: one panicked request must not take the db (or any
/// other shared state) away from every other connection.
pub(crate) fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub mod admission;
pub mod device_sessions;
pub mod backlog;
pub mod reporter;
pub mod roster;
pub mod store;
pub mod upgrade;
pub mod socket;
pub mod tailnet;
pub mod auth;
pub mod calls;
pub mod git_watch;
pub mod host;
pub mod input;
pub mod live;
pub mod ring;
pub mod pairing;
pub mod idle;
pub mod rails_report;
pub mod session;
pub mod sleep;
pub mod status;
pub mod tab_requests;
pub mod testing;
