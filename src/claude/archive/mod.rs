//! Session archive import (project 348): reads Claude Code's transcripts into
//! the local archive tables (`db::claude_archive`).
//!
//! The `Importer` is the synchronous core the watcher drives. It reads only
//! the new complete lines of a transcript (from the file's saved cursor),
//! dedupes usage by `message.id` per thread, fans it out to in-memory hourly
//! buckets, and writes them in one transaction per flush with each file's
//! cursor in the same transaction. A crash therefore loses nothing: the bytes
//! past the saved cursor are simply read again.
//!
//! Cost to know: archive-only reading skips every line without the bytes
//! `"usage"` (and the few metadata markers) without a JSON parse; a file that
//! did not change is never opened (a `stat` decides); between flushes nothing
//! is written to the database.

#[cfg(test)]
pub(crate) mod fixture;
mod source;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_backfill;
#[cfg(test)]
mod tests_end;
#[cfg(test)]
mod tests_reimport;
#[cfg(test)]
mod tests_scan;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::Value;

use crate::claude::transcript::meta::SessionMeta;
use crate::claude::transcript::reader::{complete_len, timestamp_of, TranscriptReader};
use crate::claude::transcript::subagent::read_meta_file;
use crate::claude::watcher::LiveSession;
use crate::db::claude_archive::{self as db, ClaudeSession, ClaudeSubagent, Flush, ImportCursor, Reset, TokenBucket};
use crate::db::TS_FORMAT;
use source::{Source, ThreadKey, HASH_BYTES};

/// Opens the database the archive is written to. Production: the app's DB;
/// tests pass a temp file.
pub type Opener = Arc<dyn Fn() -> rusqlite::Result<Connection> + Send + Sync>;

/// The version of what the importer extracts from transcripts (lines kept,
/// fields read, how usage is counted). Raise it whenever the parser learns
/// something new: on the next launch the archive is rebuilt from the
/// transcript files that still exist (a session whose file was swept keeps
/// what was extracted earlier).
pub const PARSER_VERSION: u32 = 1;

/// How often live sessions nobody is looking at are read for the archive.
pub const LIVE_READ: Duration = Duration::from_secs(60);
/// How often pending buckets are written.
pub const FLUSH_EVERY: Duration = Duration::from_secs(5 * 60);
/// Most bytes read from one file in one go before yielding (backfill reads
/// slice by slice so one huge file cannot hold up live sessions).
pub const SLICE: u64 = 8 * 1024 * 1024;
/// How far back from a cursor a restarted import re-reads to re-learn which
/// `message.id`s it has seen (a response can straddle two flushes).
/// The least read from a file at a time, however small a chunk's budget.
const MIN_SLICE: u64 = 64 * 1024;
const SEED_TAIL: u64 = 64 * 1024;
/// While a session has no first prompt yet, lines of the first part of its
/// file are parsed even without usage, to find it.
const PROMPT_SEARCH: u64 = 1024 * 1024;
/// How often `projects/` is scanned for files changed outside the watcher's
/// live sessions (and at launch).
pub const SCAN_EVERY: Duration = Duration::from_secs(5 * 60);
/// Backfill reads about this many bytes per chunk...
pub const BACKFILL_CHUNK: u64 = 16 * 1024 * 1024;
/// ...then yields this long, so it never holds a core.
pub const BACKFILL_GAP: Duration = Duration::from_millis(400);
const NEVER: Duration = Duration::MAX;

/// How far the launch backfill has got, in files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackfillProgress {
    pub done: usize,
    pub total: usize,
}


/// Where a file got to, mirrored from its stored cursor.
#[derive(Debug, Clone, Default)]
struct FileState {
    /// Just past the last complete line imported.
    offset: u64,
    /// Bytes of the file seen so far (offset plus any partial last line).
    size: u64,
    /// Hash of the first `min(size, 4 KB)` bytes.
    hash: String,
    mtime: Option<std::time::SystemTime>,
    /// This run has re-learned the file's recent `message.id`s.
    seeded: bool,
}

/// In-memory state of one (session, agent) thread, shared by its files.
struct Thread {
    reader: TranscriptReader,
    meta: SessionMeta,
    first_ts: Option<DateTime<Utc>>,
    last_ts: Option<DateTime<Utc>>,
    /// Start time already stored, so a restart does not move it later.
    started: Option<String>,
    /// Compactions already stored for bytes this run will not re-read.
    compaction_base: i64,
    /// A Subagent's `meta.json` sidecar.
    sidecar: Option<PathBuf>,
    /// The model a Subagent's own records show (used when its sidecar has none).
    observed_model: Option<String>,
}

/// What has been read since the last flush.
#[derive(Default)]
struct Pending {
    buckets: HashMap<(String, String, String, String), TokenBucket>,
    cursors: HashMap<String, ImportCursor>,
    sessions: HashMap<String, ClaudeSession>,
    subagents: HashMap<(String, String), ClaudeSubagent>,
    /// Threads being re-imported: their stored buckets and cursors go first.
    resets: Vec<Reset>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.resets.is_empty() && self.buckets.is_empty() && self.cursors.is_empty() && self.sessions.is_empty() && self.subagents.is_empty()
    }

    fn to_flush(&self) -> Flush {
        Flush {
            resets: self.resets.clone(),
            sessions: self.sessions.values().cloned().collect(),
            subagents: self.subagents.values().cloned().collect(),
            buckets: self.buckets.values().cloned().collect(),
            cursors: self.cursors.values().cloned().collect(),
        }
    }
}

/// How one file's import went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Not a transcript, or gone.
    Skipped,
    /// Caught up with the file.
    Done,
    /// The budget ran out first; call again.
    More,
    /// The database could not be opened.
    Failed,
}

pub struct Importer {
    projects: PathBuf,
    open: Opener,
    conn: Option<Connection>,
    files: HashMap<PathBuf, FileState>,
    /// The files with a cursor, by thread (no directory listing needed to
    /// find a file's siblings).
    index: HashMap<ThreadKey, Vec<PathBuf>>,
    cursors_loaded: bool,
    threads: HashMap<ThreadKey, Thread>,
    pending: Pending,
    /// Live sessions: id and transcript.
    live: Vec<(String, Option<PathBuf>)>,
    read_due: Duration,
    flush_due: Option<Duration>,
    /// When `projects/` is next scanned (`Some(ZERO)`: at launch).
    scan_due: Duration,
    /// Files a scan found changed, not yet imported (newest first).
    queue: VecDeque<PathBuf>,
    /// When the next chunk of the queue may run.
    queue_due: Duration,
    /// The launch scan's progress (`None` once finished, or for later scans).
    backfill: Option<BackfillProgress>,
    /// Whether the launch scan has run (only it reports progress).
    launch_scanned: bool,
    chunk: u64,
    stats: Stats,
    /// Files the watcher's tail is feeding through `take_lines`: the
    /// periodic read leaves them alone.
    tailed: std::collections::HashSet<PathBuf>,
    /// Whether the stored parser version was compared with `PARSER_VERSION` yet.
    version_checked: bool,
}

/// Counters, so tests (and the curious) can see what the importer did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Transcript files opened for reading.
    pub files_opened: u64,
    /// Bytes read from transcript files.
    pub bytes_read: u64,
    /// Database transactions that committed.
    pub writes: u64,
}

impl Importer {
    /// An importer for the Claude home folder `claude_home`, writing through `open`.
    pub fn new(claude_home: &Path, open: Opener) -> Self {
        Importer {
            projects: claude_home.join("projects"),
            open,
            conn: None,
            files: HashMap::new(),
            index: HashMap::new(),
            cursors_loaded: false,
            threads: HashMap::new(),
            pending: Pending::default(),
            live: Vec::new(),
            read_due: Duration::ZERO,
            flush_due: None,
            scan_due: Duration::ZERO,
            queue: VecDeque::new(),
            queue_due: Duration::ZERO,
            backfill: None,
            launch_scanned: false,
            chunk: BACKFILL_CHUNK,
            stats: Stats::default(),
            tailed: Default::default(),
            version_checked: false,
        }
    }

    /// Tells the importer which sessions are live (it keeps reading their
    /// transcripts) after a sessions scan. A newly live session is read at once.
    pub fn set_live(&mut self, live: &[LiveSession], now: Duration) {
        let next: Vec<(String, Option<PathBuf>)> =
            live.iter().map(|s| (s.session_id.clone(), s.transcript.clone())).collect();
        if next.iter().any(|n| !self.live.iter().any(|o| o.0 == n.0)) {
            self.read_due = now;
        }
        self.live = next;
    }

    /// The files the watcher's tail is reading right now and feeding here;
    /// the periodic live read skips them (one read, not two).
    pub fn set_tailed<'a>(&mut self, files: impl Iterator<Item = &'a PathBuf>) {
        self.tailed.clear();
        self.tailed.extend(files.cloned());
    }

    /// Reads at most about `bytes` of the backlog per chunk (tests use small ones).
    #[cfg(test)]
    pub(crate) fn with_chunk(mut self, bytes: u64) -> Self {
        self.chunk = bytes;
        self
    }

    #[cfg(test)]
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// When the importer next has something to do, on the watcher's clock
    /// (`Duration::MAX` when idle).
    pub fn next_due(&self) -> Duration {
        let mut due = NEVER;
        if !self.live.is_empty() {
            due = due.min(self.read_due);
        }
        if !self.pending.is_empty() {
            due = due.min(self.flush_due.unwrap_or(Duration::ZERO));
        }
        due = due.min(if self.queue.is_empty() { self.scan_due } else { self.queue_due });
        due
    }

    /// Does whatever is due at `now`: reads live sessions' new bytes, and
    /// writes the pending buckets when a flush is due.
    pub fn tick(&mut self, now: Duration) -> Vec<BackfillProgress> {
        if self.flush_due.is_none() {
            self.flush_due = Some(now + FLUSH_EVERY);
        }
        // Before anything is read this run, so a rebuild never meets pending data.
        self.check_parser_version();
        if now >= self.read_due && !self.live.is_empty() {
            self.read_live(true);
            self.read_due = now + LIVE_READ;
        }
        let mut events = Vec::new();
        if now >= self.scan_due {
            self.scan();
            self.scan_due = now + SCAN_EVERY;
            if !self.launch_scanned {
                self.launch_scanned = true;
                if !self.queue.is_empty() {
                    let total = self.queue.len();
                    self.backfill = Some(BackfillProgress { done: 0, total });
                    events.push(BackfillProgress { done: 0, total });
                }
            }
        }
        if !self.queue.is_empty() && now >= self.queue_due {
            let before = self.queue.len();
            self.import_queue(self.chunk);
            self.queue_due = now + BACKFILL_GAP;
            if let Some(p) = &mut self.backfill {
                // A file still in progress stays at the front of the queue.
                p.done = p.total.saturating_sub(self.queue.len());
                if self.queue.len() != before || self.queue.is_empty() {
                    events.push(*p);
                }
                if self.queue.is_empty() {
                    self.backfill = None;
                }
            }
        }
        if self.flush_due.is_some_and(|due| now >= due) {
            self.flush_pending();
            self.flush_due = Some(now + FLUSH_EVERY);
        }
        events
    }

    /// Reads every live session's transcript (and Subagents') to its end into
    /// the pending buckets. Touches no database table apart from reading
    /// cursors once.
    fn read_live(&mut self, skip_tailed: bool) {
        let mut pending = std::mem::take(&mut self.pending);
        let live_ids: Vec<String> = self.live.iter().map(|l| l.0.clone()).collect();
        let files: Vec<PathBuf> = self
            .live
            .iter()
            .filter_map(|l| l.1.as_deref())
            .flat_map(|main| source::session_files(&self.projects, main))
            .filter(|f| !(skip_tailed && self.tailed.contains(f)))
            .collect();
        for file in files {
            while self.import_file(&file, &mut pending, SLICE, &live_ids) == Step::More {}
        }
        self.pending = pending;
    }

    /// Scans `projects/` and queues every transcript file whose size or
    /// modified time differs from its cursor (newest first). Only `stat`s:
    /// nothing is opened, nothing written. Live sessions' files are left to
    /// the live path, which owns their pending data.
    fn scan(&mut self) {
        if !self.ensure_loaded() {
            return;
        }
        let live: Vec<&str> = self.live.iter().map(|l| l.0.as_str()).collect();
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = source::walk(&self.projects)
            .into_iter()
            .filter(|p| source::classify(&self.projects, p).is_some_and(|s| !live.contains(&s.session_id.as_str())))
            .filter_map(|p| self.changed_since_cursor(&p).map(|m| (m, p)))
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.queue = found.into_iter().map(|f| f.1).collect();
    }

    /// The modified time of `path` if it differs from its cursor, `None`
    /// when it is unchanged (or gone).
    fn changed_since_cursor(&self, path: &Path) -> Option<std::time::SystemTime> {
        let md = std::fs::metadata(path).ok()?;
        let mtime = md.modified().ok();
        match self.files.get(path) {
            Some(s) if !s.hash.is_empty() && md.len() == s.size && s.mtime.is_none_or(|m| Some(m) == mtime) => None,
            _ => Some(mtime.unwrap_or(std::time::UNIX_EPOCH)),
        }
    }

    /// Imports queued files, one transaction per file (slice), until about
    /// `budget` bytes have been read.
    fn import_queue(&mut self, budget: u64) {
        let start_bytes = self.stats.bytes_read;
        while self.stats.bytes_read - start_bytes < budget {
            let left = budget - (self.stats.bytes_read - start_bytes);
            let Some(path) = self.queue.pop_front() else { break };
            let live_ids: Vec<String> = self.live.iter().map(|l| l.0.clone()).collect();
            let before = self.files.get(&path).cloned();
            let mut local = Pending::default();
            let step = self.import_file(&path, &mut local, left, &live_ids);
            if step == Step::Failed {
                self.queue.push_front(path);
                break;
            }
            if !self.flush(&mut local) {
                // Not stored: forget what was read so it is read again.
                self.restore(&path, before);
                self.queue.push_front(path);
                break;
            }
            if step == Step::More {
                self.queue.push_front(path);
            }
        }
    }

    /// Puts a file's read state back after its data could not be stored.
    fn restore(&mut self, path: &Path, before: Option<FileState>) {
        match before {
            Some(s) => self.files.insert(path.to_path_buf(), s),
            None => self.files.remove(path),
        };
        if let Some(src) = source::classify(&self.projects, path) {
            self.threads.remove(&src.thread());
        }
    }

    /// Writes everything pending in one transaction. On failure the pending
    /// data is kept and tried again at the next flush.
    pub fn flush_pending(&mut self) {
        let mut pending = std::mem::take(&mut self.pending);
        self.flush(&mut pending);
        self.pending = pending;
    }

    fn flush(&mut self, pending: &mut Pending) -> bool {
        if pending.is_empty() {
            return true;
        }
        let flush = pending.to_flush();
        let Some(conn) = self.conn() else { return false };
        match db::write_flush(conn, &flush) {
            Ok(()) => {
                self.stats.writes += 1;
                *pending = Pending::default();
                true
            }
            Err(e) => {
                eprintln!("claude archive: flush failed: {e}");
                self.conn = None;
                false
            }
        }
    }

    fn conn(&mut self) -> Option<&mut Connection> {
        if self.conn.is_none() {
            match (self.open)() {
                Ok(c) => self.conn = Some(c),
                Err(e) => {
                    eprintln!("claude archive: cannot open the database: {e}");
                    return None;
                }
            }
        }
        self.conn.as_mut()
    }

    /// Loads the stored cursors once, so unchanged files need no query.
    fn ensure_loaded(&mut self) -> bool {
        if self.cursors_loaded {
            return true;
        }
        let Some(conn) = self.conn() else { return false };
        let Ok(all) = db::all_cursors(conn) else { return false };
        for c in all {
            if let Some(src) = source::classify(&self.projects, Path::new(&c.path)) {
                self.index.entry(src.thread()).or_default().push(PathBuf::from(&c.path));
            }
            self.files.entry(PathBuf::from(&c.path)).or_insert(FileState {
                offset: c.byte_offset.max(0) as u64,
                size: c.size.max(0) as u64,
                hash: c.prefix_hash,
                mtime: None,
                seeded: false,
            });
        }
        self.cursors_loaded = true;
        true
    }

    /// A thread's in-memory state, created on first use. When the thread was
    /// imported by an earlier run it starts from what that run stored.
    fn thread(&mut self, src: &Source) -> &mut Thread {
        let key = src.thread();
        if !self.threads.contains_key(&key) {
            let stored = self.index.contains_key(&key);
            let (mut started, mut base) = (None, 0);
            if stored {
                if let Some(conn) = self.conn() {
                    match &src.agent_id {
                        None => {
                            if let Ok(Some(s)) = db::get_session(conn, &src.session_id) {
                                started = s.started_at;
                                base = s.compaction_count;
                            }
                        }
                        Some(agent) => {
                            if let Ok(subs) = db::list_subagents(conn, &src.session_id) {
                                started = subs.into_iter().find(|a| &a.agent_id == agent).and_then(|a| a.started_at);
                            }
                        }
                    }
                }
            }
            self.threads.insert(
                key.clone(),
                Thread {
                    reader: TranscriptReader::new(),
                    meta: SessionMeta::default(),
                    first_ts: None,
                    last_ts: None,
                    started,
                    compaction_base: base,
                    sidecar: src.sidecar(),
                    observed_model: None,
                },
            );
        }
        self.threads.get_mut(&key).expect("just inserted")
    }

    /// Imports the new complete lines of one transcript file into `pending`,
    /// reading at most `budget` bytes. `live_ids` are the sessions that are
    /// still running (their end time is not set).
    fn import_file(&mut self, path: &Path, pending: &mut Pending, budget: u64, live_ids: &[String]) -> Step {
        let Some(src) = source::classify(&self.projects, path) else { return Step::Skipped };
        if !self.ensure_loaded() {
            return Step::Failed;
        }
        let Ok(md) = std::fs::metadata(path) else { return Step::Skipped };
        let (len, mtime) = (md.len(), md.modified().ok());
        let state = self.files.get(path).cloned().unwrap_or_default();
        if !state.hash.is_empty() && len == state.size && state.mtime.is_none_or(|m| Some(m) == mtime) {
            // Unchanged since its cursor: never opened.
            self.files.entry(path.to_path_buf()).and_modify(|s| s.mtime = mtime);
            return Step::Done;
        }
        if !state.hash.is_empty() && self.rewritten(path, &state, len) {
            // Shrunk, or its first 4 KB changed: everything counted from this
            // thread's files is dropped and read again from the start.
            self.reset_thread(&src, pending);
            for file in source::thread_files(&src) {
                while self.import_file(&file, pending, SLICE, live_ids) == Step::More {}
            }
            return Step::Done;
        }
        let start = state.offset;
        let remaining = len.saturating_sub(start);
        let mut want = budget.clamp(MIN_SLICE, SLICE).min(remaining).max(1);
        let buf = loop {
            self.stats.files_opened += 1;
            let Ok(buf) = source::read_range(path, start, want) else { return Step::Skipped };
            self.stats.bytes_read += buf.len() as u64;
            if complete_len(&buf) > 0 || buf.len() as u64 >= remaining || want >= remaining {
                break buf;
            }
            want = want.saturating_mul(2);
        };
        let read_to = start + buf.len() as u64;
        self.ingest(&src, path, &state, start, &buf, mtime, pending, live_ids);
        if read_to < len { Step::More } else { Step::Done }
    }

    /// Takes the complete lines the watcher's tail already read from `path`
    /// (bytes `range` of the file; `bytes` ends at a line boundary) so a file
    /// on screen is read once, not twice. Only the part at or beyond the
    /// archive's own cursor counts: the tail starts at the top of the file on
    /// every launch, the cursor is persisted. `false` means the lines were not
    /// taken (a gap before them, a rewritten file, no database) and the
    /// archive's own read must cover this file.
    pub fn take_lines(&mut self, path: &Path, range: std::ops::Range<u64>, bytes: &[u8]) -> bool {
        let Some(src) = source::classify(&self.projects, path) else { return false };
        if bytes.len() as u64 != range.end - range.start || !self.ensure_loaded() {
            return false;
        }
        self.check_parser_version();
        let state = self.files.get(path).cloned().unwrap_or_default();
        if state.hash.is_empty() {
            // Never imported: only a read from the top can start it.
            if range.start != 0 {
                return false;
            }
        } else {
            if state.offset < range.start {
                return false;
            }
            // Once per run: is it still the file the cursor was saved for?
            if !state.seeded {
                let len = std::fs::metadata(path).map_or(0, |m| m.len());
                if self.rewritten(path, &state, len) {
                    return false;
                }
            }
            if state.offset >= range.end {
                return true;
            }
        }
        let start = state.offset.max(range.start);
        let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        let live_ids: Vec<String> = self.live.iter().map(|l| l.0.clone()).collect();
        let mut pending = std::mem::take(&mut self.pending);
        self.ingest(&src, path, &state, start, &bytes[(start - range.start) as usize..], mtime, &mut pending, &live_ids);
        self.pending = pending;
        true
    }

    /// Imports `buf`, the bytes of `path` from `start` on, into `pending`:
    /// its complete lines count, a partial last line is left for next time.
    #[allow(clippy::too_many_arguments)]
    fn ingest(
        &mut self,
        src: &Source,
        path: &Path,
        state: &FileState,
        start: u64,
        buf: &[u8],
        mtime: Option<std::time::SystemTime>,
        pending: &mut Pending,
        live_ids: &[String],
    ) {
        let consumed = complete_len(buf);
        let read_to = start + buf.len() as u64;
        let ended = !live_ids.contains(&src.session_id);

        if !state.seeded && start > 0 {
            self.seed(&src, path, start, false);
        }
        if start == 0 && !self.threads.contains_key(&src.thread()) {
            // A new file of a thread an earlier run imported: learn the
            // responses its siblings already counted, so they are not counted twice.
            let siblings: Vec<(PathBuf, u64)> = self
                .index
                .get(&src.thread())
                .into_iter()
                .flatten()
                .filter(|p| p.as_path() != path)
                .filter_map(|p| self.files.get(p).filter(|s| !s.seeded).map(|s| (p.clone(), s.offset)))
                .collect();
            for (sibling, offset) in siblings {
                self.seed(&src, &sibling, offset, true);
            }
        }
        let need_prompt = src.agent_id.is_none() && start < PROMPT_SEARCH;
        let thread = self.thread(&src);
        let keep_all = need_prompt && thread.meta.first_prompt.is_none();
        let filtered = filter_lines(&buf[..consumed], keep_all);
        let fed = thread.reader.feed(&filtered);
        if src.agent_id.is_none() {
            thread.meta.apply(&fed.lines);
        }
        let (first, last) = edge_timestamps(&buf[..consumed]);
        if let Some(t) = first {
            thread.first_ts = Some(thread.first_ts.map_or(t, |c| c.min(t)));
        }
        if let Some(t) = last {
            thread.last_ts = Some(thread.last_ts.map_or(t, |c| c.max(t)));
        }
        let fallback = thread.last_ts.or(mtime.map(DateTime::<Utc>::from)).unwrap_or_else(Utc::now);
        let mut observed_model = None;
        for u in &fed.usage {
            let agent = src.agent_id.clone().or_else(|| if u.sidechain { u.agent_id.clone() } else { None });
            if agent.is_some() && observed_model.is_none() && !u.model.is_empty() {
                observed_model = Some(u.model.clone());
            }
            let hour = u.timestamp.unwrap_or(fallback).format("%Y-%m-%dT%H:00:00Z").to_string();
            let key = (src.session_id.clone(), agent.clone().unwrap_or_default(), u.model.clone(), hour.clone());
            let b = pending.buckets.entry(key).or_insert_with(|| TokenBucket {
                session_id: src.session_id.clone(),
                agent_id: agent,
                model: u.model.clone(),
                hour,
                ..TokenBucket::default()
            });
            b.input_tokens += u.input as i64;
            b.output_tokens += u.output as i64;
            b.cache_write_5m_tokens += u.cache_write_5m as i64;
            b.cache_write_1h_tokens += u.cache_write_1h as i64;
            b.cache_read_tokens += u.cache_read as i64;
            b.requests += 1;
        }

        if thread.observed_model.is_none() {
            thread.observed_model = observed_model;
        }
        self.write_rows(&src.thread(), ended, pending);

        // The cursor, saved with the buckets.
        let hash = if start == 0 || state.size < HASH_BYTES {
            let head = if start == 0 { buf[..buf.len().min(HASH_BYTES as usize)].to_vec() } else {
                source::read_head(path, read_to.min(HASH_BYTES)).unwrap_or_default()
            };
            source::hash(&head)
        } else {
            state.hash.clone()
        };
        let new_state = FileState { offset: start + consumed as u64, size: read_to, hash, mtime, seeded: true };
        pending.cursors.insert(
            path.to_string_lossy().into_owned(),
            ImportCursor {
                path: path.to_string_lossy().into_owned(),
                byte_offset: new_state.offset as i64,
                size: new_state.size as i64,
                prefix_hash: new_state.hash.clone(),
            },
        );
        if self.files.insert(path.to_path_buf(), new_state).is_none() {
            self.index.entry(src.thread()).or_default().push(path.to_path_buf());
        }
    }

    /// Puts the session (or Subagent) row of a thread as it stands now into
    /// `pending`. `ended`: the session is no longer running, so the row gets
    /// the last record's timestamp as its end time.
    fn write_rows(&mut self, key: &ThreadKey, ended: bool, pending: &mut Pending) {
        let Some(thread) = self.threads.get_mut(key) else { return };
        let ts = |t: DateTime<Utc>| t.format(TS_FORMAT).to_string();
        let started = thread.started.clone().or(thread.first_ts.map(ts));
        thread.started = started.clone();
        match &key.1 {
            None => {
                let m = &thread.meta;
                pending.sessions.insert(
                    key.0.clone(),
                    ClaudeSession {
                        session_id: key.0.clone(),
                        cwd: m.cwd.clone(),
                        git_branch: m.git_branch.clone(),
                        title: m.title.clone(),
                        first_prompt: m.first_prompt.clone(),
                        started_at: started,
                        ended_at: if ended { thread.last_ts.map(ts) } else { None },
                        version: m.version.clone(),
                        compaction_count: thread.compaction_base + m.compaction_count() as i64,
                    },
                );
            }
            Some(agent) => {
                let side = thread.sidecar.as_deref().map(read_meta_file).unwrap_or_default();
                pending.subagents.insert(
                    (key.0.clone(), agent.clone()),
                    ClaudeSubagent {
                        session_id: key.0.clone(),
                        agent_id: agent.clone(),
                        agent_type: side.agent_type,
                        description: side.description,
                        model: side.model.or(thread.observed_model.clone()),
                        started_at: started,
                        ended_at: if ended || side.finished { thread.last_ts.map(ts) } else { None },
                    },
                );
            }
        }
    }

    /// A session ended: reads its transcript and Subagents to the end one
    /// last time, stamps the end time with the last record's timestamp, and
    /// writes everything pending.
    pub fn session_ended(&mut self, session: &LiveSession) {
        self.live.retain(|l| l.0 != session.session_id);
        let mut pending = std::mem::take(&mut self.pending);
        let live_ids: Vec<String> = self.live.iter().map(|l| l.0.clone()).collect();
        if let Some(main) = &session.transcript {
            for file in source::session_files(&self.projects, main) {
                while self.import_file(&file, &mut pending, SLICE, &live_ids) == Step::More {}
            }
        }
        // Rows are refreshed even for files that did not change since the
        // last read: only now do they get an end time.
        let keys: Vec<ThreadKey> = self.threads.keys().filter(|k| k.0 == session.session_id).cloned().collect();
        for key in keys {
            self.write_rows(&key, true, &mut pending);
        }
        self.flush(&mut pending);
        self.pending = pending;
    }

    /// Reads every live session to its end and writes everything pending
    /// now (Clean quit).
    pub fn flush_now(&mut self) {
        self.read_live(false);
        self.flush_pending();
    }

    /// Whether a file whose cursor says `state` is no longer the same file:
    /// it is shorter, or its first (up to) 4 KB hash differently.
    fn rewritten(&mut self, path: &Path, state: &FileState, len: u64) -> bool {
        if len < state.size {
            return true;
        }
        self.stats.files_opened += 1;
        let want = state.size.min(HASH_BYTES);
        match source::read_head(path, want) {
            Ok(head) => head.len() as u64 != want || source::hash(&head) != state.hash,
            Err(_) => false,
        }
    }

    /// Forgets everything imported from one thread's files: pending data,
    /// read state, and (at the next flush) stored buckets and cursors.
    fn reset_thread(&mut self, src: &Source, pending: &mut Pending) {
        let key = src.thread();
        let mut paths: Vec<PathBuf> = self.index.remove(&key).unwrap_or_default();
        paths.extend(source::thread_files(src));
        paths.sort();
        paths.dedup();
        let agent = key.1.clone().unwrap_or_default();
        pending.buckets.retain(|k, _| !(k.0 == key.0 && k.1 == agent));
        for p in &paths {
            pending.cursors.remove(p.to_string_lossy().as_ref());
            self.files.remove(p);
        }
        self.threads.remove(&key);
        pending.resets.push(Reset {
            session_id: key.0.clone(),
            agent_id: key.1.clone(),
            cursor_paths: paths.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        });
    }

    /// Once per run: an archive built by an older parser is re-imported. The
    /// files are then read again by the ordinary catch-up scan that follows
    /// (chunked, with progress, off the UI thread), so nothing is read here.
    fn check_parser_version(&mut self) {
        if self.version_checked || !self.ensure_loaded() {
            return;
        }
        self.version_checked = true;
        let Some(conn) = self.conn() else { return };
        let Ok(stored) = db::parser_version(conn) else { return };
        if stored >= PARSER_VERSION {
            return;
        }
        // An archive with no cursors holds nothing an older parser extracted.
        if self.files.is_empty() || self.reimport_existing() {
            if let Some(conn) = self.conn() {
                let _ = db::set_parser_version(conn, PARSER_VERSION);
            }
        }
    }

    /// The parser got better: forgets what was imported from every file that
    /// still exists so the next scan reads them again from the start. A
    /// session whose files were swept keeps what was extracted earlier.
    pub fn reimport_existing(&mut self) -> bool {
        if !self.ensure_loaded() {
            return false;
        }
        let mut pending = Pending::default();
        let mut seen = std::collections::HashSet::new();
        for path in source::walk(&self.projects) {
            if let Some(src) = source::classify(&self.projects, &path) {
                if seen.insert(src.thread()) {
                    self.reset_thread(&src, &mut pending);
                }
            }
        }
        let stored = self.flush(&mut pending);
        if stored {
            self.scan_due = Duration::ZERO;
        }
        stored
    }

    /// Re-learns the `message.id`s just before `offset`, so a response whose
    /// lines straddle the cursor is not counted twice after a restart.
    fn seed(&mut self, src: &Source, path: &Path, offset: u64, whole: bool) {
        let from = if whole { 0 } else { offset.saturating_sub(SEED_TAIL) };
        let Ok(mut tail) = source::read_range(path, from, offset - from) else { return };
        if from > 0 {
            let skip = tail.iter().position(|b| *b == b'\n').map_or(tail.len(), |i| i + 1);
            tail.drain(..skip);
        }
        let filtered = filter_lines(&tail, false);
        let thread = self.thread(src);
        thread.reader.feed(&filtered);
        if let Some(s) = self.files.get_mut(path) {
            s.seeded = true;
        }
    }
}

/// The lines of `bytes` worth parsing for the archive: those with usage, a
/// title or a compaction (or every line when `keep_all`). The rest are skipped
/// without a JSON parse.
fn filter_lines(bytes: &[u8], keep_all: bool) -> Vec<u8> {
    if keep_all {
        return bytes.to_vec();
    }
    let usage = memchr::memmem::Finder::new(b"\"usage\"");
    let title = memchr::memmem::Finder::new(b"\"ai-title\"");
    let compact = memchr::memmem::Finder::new(b"compact_boundary");
    let mut out = Vec::new();
    for line in bytes.split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if usage.find(line).is_some() || title.find(line).is_some() || compact.find(line).is_some() {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
    }
    out
}

/// The timestamps of the first and last lines that have one (a few lines are
/// tried from each end), so the end time is the last record's even when that
/// record was skipped by the cheap filter.
fn edge_timestamps(bytes: &[u8]) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let ts = |line: &[u8]| serde_json::from_slice::<Value>(line).ok().and_then(|v| timestamp_of(&v));
    let mut lines = bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty());
    let first = lines.by_ref().take(8).find_map(ts);
    let mut tail = bytes.split(|b| *b == b'\n').rev().filter(|l| !l.is_empty());
    let last = tail.by_ref().take(8).find_map(ts);
    (first, last)
}
