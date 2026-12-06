//! The Claude watcher: one long-lived background task that tracks the live
//! Claude sessions on this device (see `crate::claude` module docs).
//!
//! `Watcher` is the synchronous core: it is given a Claude home folder, the
//! app's data folder and a process probe, and each `scan` returns the events
//! that changed since the last one (nothing when nothing changed). `runner`
//! owns the clock and the channels that wire it into iced.
//!
//! Pid files are re-read every scan; no session id is ever cached per
//! Terminal. `*.key` files and `lsof` are never touched.

mod probe;
mod runner;
mod session;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

pub use probe::{ProcessProbe, SystemProbe};
pub use runner::{stream, CommandSender, Output};
pub use session::Status;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Where the watcher reads from, and how it asks about processes.
#[derive(Clone)]
pub struct WatcherConfig {
    /// Claude Code's home folder (production: `~/.claude`).
    pub claude_home: PathBuf,
    /// The app's own data folder (holds the Usage file).
    pub app_data: PathBuf,
    /// Pid liveness and process start time.
    pub probe: Arc<dyn ProcessProbe>,
}

impl WatcherConfig {
    /// `~/.claude`, the app's data folder, and the real process probe.
    pub fn production() -> Self {
        WatcherConfig {
            claude_home: dirs::home_dir().unwrap_or_default().join(".claude"),
            app_data: dirs::data_local_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(crate::config::APP_DIR),
            probe: Arc::new(SystemProbe),
        }
    }
}

/// A Claude session that is running now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    pub pid: i32,
    pub session_id: String,
    pub cwd: Option<String>,
    pub status: Option<Status>,
    /// Epoch milliseconds, as Claude Code wrote it.
    pub status_updated_at: Option<i64>,
    pub kind: Option<String>,
    pub name: Option<String>,
}

/// One difference between two scans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChange {
    Started(LiveSession),
    /// The last known state of the session that ended.
    Ended(LiveSession),
    /// Status, status time, name or folder changed (the new state).
    StatusChanged(LiveSession),
}

/// What the watcher tells the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Live sessions changed: what changed, and the full list now (by pid).
    SessionsChanged {
        changes: Vec<SessionChange>,
        live: Vec<LiveSession>,
    },
}

/// What the app tells the watcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {}

pub struct Watcher {
    config: WatcherConfig,
    live: BTreeMap<i32, LiveSession>,
}

impl Watcher {
    pub fn new(config: WatcherConfig) -> Self {
        Watcher { config, live: BTreeMap::new() }
    }

    /// The live sessions as of the last scan, by pid.
    pub fn live(&self) -> Vec<LiveSession> {
        self.live.values().cloned().collect()
    }

    /// Reads `sessions/` once. Empty when nothing changed since the last scan.
    pub fn scan(&mut self) -> Vec<Event> {
        let now = self.read_live();
        let changes = diff(&self.live, &now);
        self.live = now;
        if changes.is_empty() {
            return Vec::new();
        }
        vec![Event::SessionsChanged { changes, live: self.live() }]
    }

    /// Every pid file whose process is alive and is the same process.
    fn read_live(&self) -> BTreeMap<i32, LiveSession> {
        let mut found = BTreeMap::new();
        let Ok(entries) = std::fs::read_dir(self.config.claude_home.join("sessions")) else {
            return found;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(session::pid_from_file_name) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
            let Some(file) = session::parse(pid, &text) else { continue };
            let Some(session_id) = file.session_id.clone() else { continue };
            if !self.is_live(&file) {
                continue;
            }
            found.insert(
                pid,
                LiveSession {
                    pid,
                    session_id,
                    cwd: file.cwd,
                    status: file.status,
                    status_updated_at: file.status_updated_at,
                    kind: file.kind,
                    name: file.name,
                },
            );
        }
        found
    }

    /// Alive, and (when the file says when it started) the same process.
    fn is_live(&self, file: &session::PidFile) -> bool {
        let Some(os_start) = self.config.probe.start_time(file.pid) else {
            return false;
        };
        match file.proc_start.as_deref().and_then(probe::parse_proc_start) {
            Some(written) => probe::same_start(written, os_start),
            None => true,
        }
    }
}

fn diff(old: &BTreeMap<i32, LiveSession>, new: &BTreeMap<i32, LiveSession>) -> Vec<SessionChange> {
    let mut changes = Vec::new();
    for (pid, was) in old {
        if !new.contains_key(pid) {
            changes.push(SessionChange::Ended(was.clone()));
        }
    }
    for (pid, now) in new {
        match old.get(pid) {
            None => changes.push(SessionChange::Started(now.clone())),
            Some(was) if was != now => changes.push(SessionChange::StatusChanged(now.clone())),
            Some(_) => {}
        }
    }
    changes
}
