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

mod cadence;
mod gauges;
mod open;
mod probe;
mod runner;
mod terminals;
mod session;
mod tail;
use crate::claude::transcript_path;
mod usage_feed;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

pub use probe::{ProcessProbe, SystemProbe};
pub use runner::{stream, CommandSender, Output};
pub use crate::claude::usage::reading::UsageState;
pub use gauges::Gauges;
pub use open::{SubagentGauges, SubagentRef, SubagentsChanged, TranscriptRows};
pub use session::Status;
pub use tail::NewLines;
pub use terminals::{SessionClass, TabRef, TerminalFg, TerminalPlace, TerminalRef};

pub use crate::claude::archive::BackfillProgress;
use crate::claude::archive::{Importer, Opener};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Where the watcher reads from, and how it asks about processes.
#[derive(Clone)]
pub struct WatcherConfig {
    /// Claude Code's home folder (production: `~/.claude`).
    pub claude_home: PathBuf,
    /// The app's own data folder (holds the Usage file and script).
    pub app_data: PathBuf,
    /// Claude Code's `~/.claude.json`; only the plan fields are read.
    pub claude_json: PathBuf,
    /// Pid liveness and process start time.
    pub probe: Arc<dyn ProcessProbe>,
    /// Wall clock, epoch milliseconds (injected so tests control it).
    pub now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl WatcherConfig {
    /// `~/.claude`, the app's data folder, and the real process probe.
    pub fn production() -> Self {
        let paths = crate::claude::ClaudePaths::production();
        WatcherConfig {
            claude_home: paths.home,
            claude_json: paths.claude_json,
            app_data: dirs::data_local_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(crate::config::APP_DIR),
            probe: Arc::new(SystemProbe),
            now_ms: Arc::new(|| chrono::Utc::now().timestamp_millis()),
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
    /// The session's transcript file, once it exists on disk.
    pub transcript: Option<PathBuf>,
    /// The app Terminal running it, when its foreground pid is this pid.
    pub terminal: Option<TerminalPlace>,
}

impl LiveSession {
    /// This session as seen from the tab `tab`: in one of its Terminals, in
    /// another tab's Terminal, or outside the app.
    pub fn class_for(&self, tab: &TabRef) -> SessionClass {
        match &self.terminal {
            Some(place) if place.tab == *tab => SessionClass::ThisTab(place.terminal),
            Some(place) => SessionClass::OtherTab(*place),
            None => SessionClass::Outside,
        }
    }
}

/// One difference between two scans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChange {
    Started(LiveSession),
    /// The last known state of the session that ended.
    Ended(LiveSession),
    /// Status, status time, name or folder changed (the new state).
    StatusChanged(LiveSession),
    /// The same process now runs another session (`/clear`, a fresh `claude`
    /// or `--resume`). Follows an `Ended` for the old session and a `Started`
    /// for the new one.
    NewSessionId { pid: i32, old: String, new: String },
}

/// What the watcher tells the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The Session archive's first backfill got further (files done / total).
    /// Sent when a chunk finishes a file, never while idle.
    BackfillProgress(BackfillProgress),
    /// The account's Usage changed (or was read for the first time).
    UsageChanged(UsageState),
    /// Live sessions changed: what changed, and the full list now (by pid).
    SessionsChanged {
        changes: Vec<SessionChange>,
        live: Vec<LiveSession>,
    },
    /// New Transcript rows for a session on screen (or one of its
    /// Subagents). Only sent while the session is in `SetScreen`.
    TranscriptRows(TranscriptRows),
    /// A Subagent of a session on screen started or finished.
    SubagentsChanged(SubagentsChanged),
    /// Context, Cache hit and estimated cost of a session on screen changed.
    /// Only sent when a figure differs from the last one sent.
    GaugesChanged(Gauges),
    /// Figures of a Subagent whose own Transcript is on screen
    /// (`SetSubagentsOnScreen`). Only sent when a figure changed.
    SubagentGauges(SubagentGauges),
}

/// What the app tells the watcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// The window gained or lost focus. Gaining it catches up at once.
    SetWindowFocus(bool),
    /// What Claude panels show: the sessions on screen, and whether any
    /// Claude panel is open at all.
    SetScreen { sessions_on_screen: Vec<String>, any_claude_panel: bool },
    /// Every app Terminal's foreground pid, with the tab it is in (ADR 0004).
    /// Replaces the previous list; send it whenever a Terminal's foreground,
    /// tab or focus changes. A changed attribution is reported by the very
    /// next `tick`.
    SetTerminals(Vec<TerminalFg>),
    /// Write the Session archive's pending buckets now (Clean quit). The
    /// watcher marks the `FlushAck` when they are written.
    FlushNow(FlushAck),
    /// The Subagents whose own Transcript is on screen (replaces the list).
    /// Their rows are sent as `TranscriptRows` with an `agent_id`; a
    /// Subagent not listed is still followed for its status and totals while
    /// its session is on screen, but its rows are not built.
    SetSubagentsOnScreen(Vec<SubagentRef>),
}

/// Lets the app wait, briefly, for a `FlushNow` to finish before it exits.
#[derive(Debug, Clone)]
pub struct FlushAck(Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);

impl FlushAck {
    pub fn new() -> Self {
        FlushAck(Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())))
    }

    fn done(&self) {
        *self.0 .0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.0 .1.notify_all();
    }

    /// Blocks until the flush is done or `timeout` passes. True when done.
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self.0 .1.wait_timeout_while(guard, timeout, |done| !*done).unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

impl PartialEq for FlushAck {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for FlushAck {}

pub struct Watcher {
    config: WatcherConfig,
    live: BTreeMap<i32, LiveSession>,
    /// Transcript files already found, by session id (the id, never a
    /// Terminal, is the key). A missing file is looked for again each scan.
    transcripts: HashMap<String, PathBuf>,
    screen: cadence::Screen,
    /// Sessions on screen, with their parsed Transcripts. Dropped when the
    /// session leaves the screen.
    open: BTreeMap<String, open::OpenSession>,
    shown_subs: std::collections::BTreeSet<SubagentRef>,
    /// The app's Terminals and their foreground pids, as last sent.
    terminals: Vec<TerminalFg>,
    usage: usage_feed::UsageFeed,
    /// Files whose new lines the tail handed to the archive, with the session
    /// that tails them.
    fed: HashMap<PathBuf, String>,
    /// Imports transcripts into the Session archive (none until `with_archive`).
    archive: Option<Importer>,
    /// When the sessions folder was last read, on the caller's clock.
    last_scan: Duration,
    /// When it is next due, on the same clock.
    next_due: Duration,
}

impl Watcher {
    pub fn new(config: WatcherConfig) -> Self {
        Watcher { config, live: BTreeMap::new(), transcripts: HashMap::new(),
            screen: cadence::Screen::default(),
            open: BTreeMap::new(),
            shown_subs: Default::default(),
            terminals: Vec::new(),
            usage: usage_feed::UsageFeed::new(),
            fed: HashMap::new(),
            archive: None,
            last_scan: Duration::ZERO,
            next_due: Duration::ZERO,
        }
    }

    /// Records every session this watcher sees in the Session archive,
    /// writing through `open` (production: the app's database).
    pub fn with_archive(mut self, open: Opener) -> Self {
        self.archive = Some(Importer::new(&self.config.claude_home, open));
        self
    }

    /// The live sessions as of the last scan, by pid.
    pub fn live(&self) -> Vec<LiveSession> {
        self.live.values().cloned().collect()
    }

    /// Applies a command from the app. It only moves the schedule (never
    /// reads files): the next `tick` does the reading.
    pub fn command(&mut self, command: Command, now: Duration) {
        let was = self.screen.clone();
        match command {
            Command::SetTerminals(terminals) => {
                if terminals != self.terminals {
                    self.terminals = terminals;
                    // Reported by the next tick, not 2-60 seconds from now.
                    self.next_due = now;
                }
                return;
            }
            Command::FlushNow(ack) => {
                if let Some(archive) = &mut self.archive {
                    archive.flush_now();
                }
                ack.done();
                return;
            }
            Command::SetSubagentsOnScreen(subs) => {
                let subs: std::collections::BTreeSet<_> = subs.into_iter().collect();
                for changed in subs.symmetric_difference(&self.shown_subs) {
                    if let Some(session) = self.open.get_mut(&changed.session_id) {
                        session.next_read = now;
                    }
                }
                self.shown_subs = subs;
                return;
            }
            Command::SetWindowFocus(focused) => self.screen.window_focused = focused,
            Command::SetScreen { sessions_on_screen, any_claude_panel } => {
                self.screen.sessions_on_screen = sessions_on_screen.into_iter().collect();
                self.screen.any_claude_panel = any_claude_panel;
            }
        }
        self.sync_open(&was, now);
        if self.screen == was {
            return;
        }
        if self.screen.window_focused && !was.window_focused {
            // Back in front: catch up now.
            self.next_due = now;
        } else {
            self.next_due = self.last_scan + self.screen.sessions_interval();
        }
    }

    /// The live session in the focused Terminal of tab `tab`, if that
    /// Terminal is running Claude (as of the last read).
    #[cfg(test)]
    pub fn focused_session(&self, tab: &TabRef) -> Option<LiveSession> {
        let focused = self.terminals.iter().find(|t| t.tab == *tab && t.focused_in_tab)?;
        let place = TerminalPlace { tab: focused.tab, terminal: focused.terminal };
        self.live.values().find(|s| s.terminal == Some(place)).cloned()
    }

    /// When the next read is due, on the caller's clock.
    pub fn next_due(&self) -> Duration {
        let due = match self.open.values().map(|o| o.next_read).min() {
            Some(read) => read.min(self.next_due),
            None => self.next_due,
        };
        match &self.archive {
            Some(a) => due.min(a.next_due()),
            None => due,
        }
    }

    /// Reads and reports if a read is due at `now`; otherwise nothing.
    /// Empty when nothing changed.
    pub fn tick(&mut self, now: Duration) -> Vec<Event> {
        let mut events = Vec::new();
        if now >= self.next_due {
            self.last_scan = now;
            self.next_due = now + self.screen.sessions_interval();
            events = self.scan();
        }
        events.extend(self.tail(now));
        // After the sessions and the on-screen tails: the archive never
        // delays a live-session event.
        if let Some(archive) = &mut self.archive {
            self.fed.retain(|_, id| self.open.contains_key(id));
            archive.set_tailed(self.fed.keys());
            events.extend(archive.tick(now).into_iter().map(Event::BackfillProgress));
        }
        events
    }

    /// Opens sessions that came on screen, drops the ones that left, and
    /// reads everything at once when the window is back in front.
    fn sync_open(&mut self, was: &cadence::Screen, now: Duration) {
        let on = &self.screen.sessions_on_screen;
        self.open.retain(|id, _| on.contains(id));
        for id in on {
            self.open
                .entry(id.clone())
                .or_insert_with(|| open::OpenSession::new(id.clone(), now));
        }
        if self.screen.window_focused && !was.window_focused {
            for session in self.open.values_mut() {
                session.next_read = now;
            }
        }
    }

    /// Reads the new lines of every on-screen session that is due.
    fn tail(&mut self, now: Duration) -> Vec<Event> {
        let due: Vec<String> =
            self.open.values().filter(|o| o.next_read <= now).map(|o| o.session_id.clone()).collect();
        let mut events = Vec::new();
        for id in due {
            // Out of the map while it reads, so the tap may borrow `self`.
            let Some(mut session) = self.open.remove(&id) else { continue };
            let path = self.transcript_for(&id);
            let hints = self.usage.context_hints();
            let shown: std::collections::BTreeSet<String> = self
                .shown_subs
                .iter()
                .filter(|r| r.session_id == id)
                .map(|r| r.agent_id.clone())
                .collect();
            let (mut got, more) = session.poll(path, &shown, &hints, &mut |lines| self.on_new_lines(lines));
            session.next_read = if more { now } else { now + self.screen.transcript_interval(&id) };
            events.append(&mut got);
            self.open.insert(id, session);
        }
        events
    }

    /// Every file read by the tail passes through here once: the fan-out
    /// point for "the new complete lines are read once and fan out". Rows
    /// and gauge figures are made by the `OpenSession` itself; the archive
    /// import takes the same lines here instead of reading the file again.
    ///
    /// The archive takes the lines too, but only those at or beyond its own
    /// saved cursor for the file (a tail starts at the top of the file on
    /// every launch, the cursor is persisted, so nothing counts twice). A
    /// file it could not take lines from is left to its own periodic read.
    fn on_new_lines(&mut self, lines: &NewLines) {
        let Some(archive) = &mut self.archive else { return };
        if !lines.restarted && archive.take_lines(lines.path, lines.range.clone(), lines.bytes) {
            self.fed.insert(lines.path.to_path_buf(), lines.session_id.to_string());
        } else {
            self.fed.remove(lines.path);
        }
    }

    /// The main transcript of `session_id`: live sessions know it already;
    /// an ended one (a pinned pane) is looked for by its id.
    fn transcript_for(&mut self, session_id: &str) -> Option<PathBuf> {
        if let Some(path) = self.live.values().find(|s| s.session_id == session_id).and_then(|s| s.transcript.clone()) {
            return Some(path);
        }
        if let Some(path) = self.transcripts.get(session_id) {
            return Some(path.clone());
        }
        transcript_path::resolve(&self.config.claude_home, None, session_id)
    }

    /// Reads `sessions/` once. Empty when nothing changed since the last scan.
    pub fn scan(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some(state) = self.usage.poll(&self.config, self.last_scan) {
            events.push(Event::UsageChanged(state));
        }
        let now = self.read_live();
        let changes = diff(&self.live, &now);
        self.live = now;
        if let Some(archive) = &mut self.archive {
            archive.set_live(&self.live.values().cloned().collect::<Vec<_>>(), self.last_scan);
            for change in &changes {
                if let SessionChange::Ended(ended) = change {
                    archive.session_ended(ended);
                }
            }
        }
        let ids: std::collections::HashSet<_> = self.live.values().map(|s| &s.session_id).collect();
        self.transcripts.retain(|id, _| ids.contains(id));
        if !changes.is_empty() {
                events.push(Event::SessionsChanged { changes, live: self.live() });
        }
        events
    }

    /// Every pid file whose process is alive and is the same process.
    fn read_live(&mut self) -> BTreeMap<i32, LiveSession> {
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
            let transcript = self.transcript_of(&session_id, file.cwd.as_deref());
            if !self.is_live(&file, transcript.as_deref()) {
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
                    transcript,
                    terminal: terminals::place_of(&self.terminals, pid),
                },
            );
        }
        found
    }

    /// The transcript file for a session, remembered once found.
    fn transcript_of(&mut self, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
        if let Some(path) = self.transcripts.get(session_id) {
            return Some(path.clone());
        }
        let path = transcript_path::resolve(&self.config.claude_home, cwd, session_id)?;
        self.transcripts.insert(session_id.to_string(), path.clone());
        Some(path)
    }

    /// Alive, and the same process. The pid file's `procStart` proves that;
    /// when it is missing or unreadable (the format is undocumented) a live
    /// pid only counts if the session was active lately: its transcript was
    /// written or its status changed within `RECENT_MS`.
    fn is_live(&self, file: &session::PidFile, transcript: Option<&std::path::Path>) -> bool {
        let Some(os_start) = self.config.probe.start_time(file.pid) else {
            return false;
        };
        match file.proc_start.as_deref().filter(|t| !probe::parse_proc_start(t).is_empty()) {
            Some(text) => probe::proc_start_matches(text, os_start),
            None => {
                let now = (self.config.now_ms)();
                let status_recent = file.status_updated_at.is_some_and(|t| now - t <= RECENT_MS);
                status_recent || transcript_path::modified_ms(transcript).is_some_and(|t| now - t <= RECENT_MS)
            }
        }
    }
}

/// How recently a session must have shown activity to trust a live pid whose
/// pid file can't prove it is the same process.
const RECENT_MS: i64 = 30 * 60 * 1000;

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
            Some(was) if was.session_id != now.session_id => {
                changes.push(SessionChange::Ended(was.clone()));
                changes.push(SessionChange::Started(now.clone()));
                changes.push(SessionChange::NewSessionId {
                    pid: *pid,
                    old: was.session_id.clone(),
                    new: now.session_id.clone(),
                });
            }
            Some(was) if was != now => changes.push(SessionChange::StatusChanged(now.clone())),
            Some(_) => {}
        }
    }
    changes
}
