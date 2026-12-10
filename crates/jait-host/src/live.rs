//! The Host's per-Terminal runtime: the one place that owns a running shell.
//!
//! A Terminal is **Stopped** (a record, no process) or **Open** (a [`Running`]
//! entry in [`Live`]: a PTY engine with its `Emulator`, a seq counter and the
//! set of attached sessions). Open is exactly "present in `Live`".
//!
//! Threading: the engine's owner thread parses output and calls `StreamTap`,
//! which numbers it and fans it out to attached sessions' [`Sink`]s. Everything
//! that must agree with the seq counter (a snapshot, joining the attached set)
//! runs on that same thread through `Cmd::Inspect`, so a client's snapshot is
//! current as of exactly the seq it is given and the next frame is `seq + 1`.
//! Nothing here polls: threads block on the PTY or on a channel.
//!
//! Extension points for later tickets:
//! - [`Live::with_running`]: borrow a Running Terminal by id; `Running::engine`
//!   for input/resize/foreground, `Running::stream` for seq and sessions.
//! - [`Stream`]: `seq` (last seq sent), `sessions` ([`Attached`]); take a new
//!   seq under the stream lock (`Stream::push` fans encoded frames out).
//! - [`Live::open_ids`], [`Live::is_open`], [`Live::set_program`].
//! - Stopped -> Open: `Ctx::attach` (via [`Live::start`]).
//! - Open -> Stopped: `Ctx::stop_terminal(id)` (close, JRST-792, calls this);
//!   it is also what the reaper runs when the shell exits on its own.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use jait_proto::control::{EndedReason, TerminalState};
use jait_proto::envelope::{split_output, split_reemit, split_snapshot, Body, Frame, Size};
use jait_proto::hello::SnapshotFormat;
use jait_term::engine::{Cmd, Engine, Tap, Wake};
use jait_term::{SpawnConfig, TermTheme};
use tokio::sync::{mpsc, oneshot};

use crate::backlog::{self, Charge, Backlog};
use crate::host::Ctx;
use crate::locked;
use crate::ring::Ring;
use crate::session::{Session, Sink};
use crate::store::terminals;

/// Size of a fresh Terminal until a client resizes it (JRST-796).
pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_ROWS: u16 = 24;

#[derive(Debug)]
pub enum AttachError {
    NotFound,
    Internal(String),
}

/// One attached session of a Terminal.
pub struct Attached {
    pub session_id: u64,
    pub sink: Sink,
    /// Unsent live bytes queued for this session (JRST-803).
    pub backlog: Arc<Mutex<Backlog>>,
    /// Over the cap: live frames are held back until a catch-up snapshot goes out.
    pub catching_up: bool,
    /// The snapshot format this session negotiated (JRST-784/814); catch-ups use it.
    pub format: SnapshotFormat,
}

impl Attached {
    pub fn new(session_id: u64, sink: Sink, format: SnapshotFormat) -> Attached {
        Attached { session_id, sink, backlog: Arc::default(), catching_up: false, format }
    }
}

/// A Terminal's stream state, shared by the owner thread and the Host's tasks.
/// Lock briefly; never across `.await`.
pub struct Stream {
    /// The seq of the last frame sent (0 before any). Counts every Output frame.
    pub seq: u64,
    pub sessions: Vec<Attached>,
    /// The most recent encoded frames (JRST-802), every client's catch-up.
    pub ring: Ring,
}

impl Stream {
    /// Send already-encoded frames to every attached session, dropping the
    /// sessions whose connection is gone.
    ///
    /// A session whose unsent backlog would pass [`backlog::CAP`] stops getting
    /// frames: its queued frames are dropped and it is marked `catching_up`
    /// until [`Ctx::catch_up`] sends a fresh snapshot (JRST-803). Returns true
    /// if some session newly needs that.
    pub fn push(&mut self, frames: &[Vec<u8>]) -> bool {
        let mut overflowed = false;
        self.sessions.retain_mut(|s| {
            if s.catching_up {
                return !s.sink.is_closed();
            }
            for f in frames {
                let charge = s.backlog.lock().unwrap_or_else(|p| p.into_inner()).charge(f.len(), backlog::CAP);
                match charge {
                    Charge::Queue(generation) => {
                        if !s.sink.send_charged(f.clone(), &s.backlog, generation) {
                            return false;
                        }
                    }
                    Charge::Overflow => {
                        s.backlog.lock().unwrap_or_else(|p| p.into_inner()).reset();
                        s.catching_up = true;
                        overflowed = true;
                        break;
                    }
                }
            }
            true
        });
        overflowed
    }
}

/// A Terminal that is Open.
pub struct Running {
    pub engine: Engine,
    pub stream: Arc<Mutex<Stream>>,
}

/// The last screen of a Terminal whose shell exited by itself (JRST-869), kept
/// so an attach can show it without starting a shell. Both wire formats are
/// held, as sessions negotiate either.
pub struct LastScreen {
    /// The stream's seq when the shell exited; nothing follows it.
    seq: u64,
    snapshot: Option<jait_term::snapshot::Snapshot>,
    reemit: Vec<u8>,
    size: Size,
}

impl LastScreen {
    /// The frames that draw this screen for a session in `format`, all at `seq`.
    fn frames(&self, id: &str, format: SnapshotFormat) -> Vec<Frame> {
        match (format, &self.snapshot) {
            (SnapshotFormat::Versioned(_), Some(snap)) => {
                split_snapshot(id, self.seq, &snap.bytes, snap.ready_offset).unwrap_or_default()
            }
            _ => {
                let mut frames = vec![Frame::new(id, self.seq, Body::Resize(self.size))];
                frames.extend(split_reemit(id, self.seq, &self.reemit).unwrap_or_default());
                frames
            }
        }
    }
}

/// All Open Terminals.
pub struct Live {
    terminals: Mutex<HashMap<String, Running>>,
    exited: Mutex<HashMap<String, LastScreen>>,
    program: Mutex<Option<(String, Vec<String>)>>,
    /// The desktop's palette (JRST-871); new Terminals start with it.
    theme: Mutex<TermTheme>,
    ring_bytes: std::sync::atomic::AtomicUsize,
    exits: mpsc::UnboundedSender<String>,
    catch_ups: mpsc::UnboundedSender<String>,
}

impl Live {
    /// The runtime plus the receiver for "this Terminal's shell ended" (give it
    /// to [`spawn_reaper`]) and the one for "a client of this Terminal fell too
    /// far behind" (give it to [`spawn_catch_up`]).
    pub fn new() -> (Live, mpsc::UnboundedReceiver<String>, mpsc::UnboundedReceiver<String>) {
        let (exits, rx) = mpsc::unbounded_channel();
        let (catch_ups, catch_rx) = mpsc::unbounded_channel();
        (Live { terminals: Mutex::new(HashMap::new()), exited: Mutex::new(HashMap::new()), program: Mutex::new(None), theme: Mutex::new(default_theme()), ring_bytes: crate::ring::RING_BYTES.into(), exits, catch_ups }, rx, catch_rx)
    }

    /// The program to run in new Terminals; `None` (default) is the login shell.
    pub fn set_program(&self, program: Option<(String, Vec<String>)>) {
        *self.program.lock().unwrap_or_else(|p| p.into_inner()) = program;
    }

    /// Ring size for Terminals opened from now on (tests; default 1 MiB).
    /// The palette new Terminals start with.
    pub fn theme(&self) -> TermTheme {
        self.theme.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Adopt the desktop's palette: new Terminals start with it and every
    /// Open one switches now (its emulator answers theme queries from it, and
    /// tells a mode-2031 subscriber when light/dark changed).
    pub fn set_theme(&self, theme: TermTheme) {
        *self.theme.lock().unwrap_or_else(|p| p.into_inner()) = theme.clone();
        for r in self.map().values() {
            r.engine.send(Cmd::Theme(theme.clone()));
        }
    }

    pub fn set_ring_bytes(&self, bytes: usize) {
        self.ring_bytes.store(bytes, std::sync::atomic::Ordering::Relaxed);
    }

    /// Does this Terminal hold the last screen of a shell that exited by itself?
    pub fn has_exited(&self, id: &str) -> bool {
        self.exited.lock().unwrap_or_else(|p| p.into_inner()).contains_key(id)
    }

    /// Drop a kept last screen (restart, close). True if there was one.
    pub fn forget_exited(&self, id: &str) -> bool {
        self.exited.lock().unwrap_or_else(|p| p.into_inner()).remove(id).is_some()
    }

    fn keep_exited(&self, id: &str, screen: LastScreen) {
        self.exited.lock().unwrap_or_else(|p| p.into_inner()).insert(id.to_string(), screen);
    }

    /// The frames of a kept last screen for a session in `format`.
    fn exited_frames(&self, id: &str, format: SnapshotFormat) -> Option<(u64, Vec<Frame>)> {
        let map = self.exited.lock().unwrap_or_else(|p| p.into_inner());
        map.get(id).map(|s| (s.seq, s.frames(id, format)))
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.map().contains_key(id)
    }

    pub fn open_ids(&self) -> Vec<String> {
        self.map().keys().cloned().collect()
    }

    /// Borrow a Running Terminal. The registry lock is held inside `f`: keep it
    /// short and never `.await` in it.
    pub fn with_running<R>(&self, id: &str, f: impl FnOnce(&Running) -> R) -> Option<R> {
        self.map().get(id).map(f)
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Running>> {
        self.terminals.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stop streaming `id` to one session; the Terminal keeps running. Takes
    /// the stream lock, so a frame being fanned out is either sent first or
    /// not at all. Returns true if the session was attached.
    pub fn detach(&self, id: &str, session_id: u64) -> bool {
        self.with_running(id, |run| {
            let mut s = run.stream.lock().unwrap_or_else(|p| p.into_inner());
            let before = s.sessions.len();
            s.sessions.retain(|a| a.session_id != session_id);
            s.sessions.len() != before
        })
        .unwrap_or(false)
    }

    /// Detach a session from every Terminal (its connection closed).
    pub fn detach_all(&self, session_id: u64) {
        for run in self.map().values() {
            let mut s = run.stream.lock().unwrap_or_else(|p| p.into_inner());
            s.sessions.retain(|a| a.session_id != session_id);
        }
    }

    /// Spawn the shell for `id` in `cwd` unless it is already Open. Returns true
    /// if it was started now (Stopped -> Open). Persisting and the roster are the
    /// caller's job (see `Ctx::attach`).
    pub fn start(&self, id: &str, cwd: Option<&str>) -> std::io::Result<bool> {
        let mut map = self.map();
        if map.contains_key(id) {
            return Ok(false);
        }
        let config = SpawnConfig {
            team: String::new(),
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            theme: self.theme(),
            cwd: cwd.map(PathBuf::from),
            program: self.program.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        };
        let stream = Arc::new(Mutex::new(Stream { seq: 0, sessions: Vec::new(), ring: Ring::with_capacity(self.ring_bytes.load(std::sync::atomic::Ordering::Relaxed)) }));
        let tap = StreamTap { id: id.to_string(), stream: stream.clone(), exits: self.exits.clone(), catch_ups: self.catch_ups.clone() };
        // The Host draws nothing: no wake-ups, and `Visible(false)` stops the
        // owner thread building frames nobody reads.
        let engine = Engine::spawn_tapped(config, Arc::new(Wake::new(|| {})), Some(Box::new(tap)))?;
        engine.send(Cmd::Visible(false));
        map.insert(id.to_string(), Running { engine, stream });
        Ok(true)
    }

    /// Remove a Terminal from the runtime, returning it. `engine.shutdown()`
    /// blocks: run it off the async workers.
    pub fn take(&self, id: &str) -> Option<Running> {
        self.map().remove(id)
    }

    /// Stop every Terminal (Host shutdown). Blocks until each shell is reaped.
    /// In parallel: each shell may take seconds to go, and one after another
    /// would outlast the app's wait for a clean exit (JRST-873).
    pub fn shutdown_all(&self) {
        let all: Vec<Running> = self.map().drain().map(|(_, r)| r).collect();
        std::thread::scope(|scope| {
            for r in all {
                scope.spawn(move || {
                    r.engine.shutdown();
                });
            }
        });
    }
}

/// The owner thread's observer: numbers output and fans it out.
struct StreamTap {
    id: String,
    stream: Arc<Mutex<Stream>>,
    exits: mpsc::UnboundedSender<String>,
    catch_ups: mpsc::UnboundedSender<String>,
}

impl Tap for StreamTap {
    fn output(&mut self, bytes: &[u8]) {
        let mut s = self.stream.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(frames) = split_output(&self.id, s.seq + 1, bytes) else { return };
        s.seq += frames.len() as u64;
        // Every frame goes in the ring, attached or not: a later resume needs it.
        let mut encoded = Vec::with_capacity(frames.len());
        for f in &frames {
            if let Ok(bytes) = f.encode() {
                s.ring.push(f.seq, bytes.clone());
                encoded.push(bytes);
            }
        }
        if s.push(&encoded) {
            let _ = self.catch_ups.send(self.id.clone());
        }
    }

    fn resized(&mut self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) {
        let mut s = self.stream.lock().unwrap_or_else(|p| p.into_inner());
        s.seq += 1;
        let frame = Frame::new(&self.id, s.seq, Body::Resize(Size { cols, rows, cell_w, cell_h }));
        if let Ok(f) = frame.encode() {
            let seq = s.seq;
            s.ring.push(seq, f.clone());
            if s.push(&[f]) {
                let _ = self.catch_ups.send(self.id.clone());
            }
        }
    }

    fn exited(&mut self) {
        let _ = self.exits.send(self.id.clone());
    }
}

pub fn default_theme() -> TermTheme {
    let mut ansi = [[0u8; 3]; 16];
    for (i, c) in ansi.iter_mut().enumerate() {
        let v = if i < 8 { 0xaa } else { 0xff };
        *c = [
            if i & 1 != 0 { v } else { 0 },
            if i & 2 != 0 { v } else { 0 },
            if i & 4 != 0 { v } else { 0 },
        ];
    }
    TermTheme {
        fg: [0xdd, 0xdd, 0xdd],
        bg: [0x10, 0x10, 0x10],
        cursor: [0xdd, 0xdd, 0xdd],
        selection: [0x44, 0x44, 0x66],
        light: false,
        ansi,
    }
}

/// The frames that bring a client up to date as of a seq, in the format it
/// negotiated: a binary snapshot, or for `VtReemit` a `Resize` frame (the
/// re-emit bytes carry no size) followed by `VtReemit` frames, all at that seq.
/// Run on the engine thread (`Cmd::Inspect`); the returned closure takes the
/// stream's seq (read under its lock) and builds the frames. Every path that
/// sends a snapshot (attach, resume fallback, catch-up) goes through this.
fn catch_up_frames(
    emu: &mut jait_term::engine::emulator::Emulator,
    format: SnapshotFormat,
    id: &str,
) -> Result<Box<dyn FnOnce(u64) -> Vec<Frame>>, String> {
    let id = id.to_string();
    match format {
        SnapshotFormat::Versioned(_) => {
            let snap = emu.snapshot().map_err(|e| format!("snapshot failed: {e:?}"))?;
            Ok(Box::new(move |seq| {
                split_snapshot(&id, seq, &snap.bytes, snap.ready_offset).unwrap_or_default()
            }))
        }
        SnapshotFormat::VtReemit => {
            emu.invalidate();
            let bytes = jait_term::reemit::encode(emu);
            let (cols, rows, cw, ch) = emu.size();
            let size = Size { cols, rows, cell_w: cw as u16, cell_h: ch as u16 };
            Ok(Box::new(move |seq| {
                let mut frames = vec![Frame::new(&id, seq, Body::Resize(size))];
                frames.extend(split_reemit(&id, seq, &bytes).unwrap_or_default());
                frames
            }))
        }
    }
}

impl Ctx {
    /// Attach `session` to Terminal `id`: start it if Stopped (its record's
    /// working directory; roster -> Idle, durable Open mark), then send the
    /// session a snapshot and, from then on, every Output frame. Returns the
    /// snapshot's seq (the next frame is seq + 1). Attaching twice sends a fresh
    /// snapshot without a second subscription.
    pub async fn attach(&self, session: &Session, id: &str) -> Result<u64, AttachError> {
        self.attach_as(session, id, false).await
    }

    /// `attach` with the person's choice to restart (JRST-869). A Terminal whose
    /// shell exited by itself is shown (its last screen, nothing started) unless
    /// `restart`; every other Stopped Terminal starts as always.
    pub async fn attach_as(&self, session: &Session, id: &str, restart: bool) -> Result<u64, AttachError> {
        let record = {
            let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
            terminals::get(&db, id).map_err(|e| AttachError::Internal(e.to_string()))?
        }
        .ok_or(AttachError::NotFound)?;

        if restart {
            self.live.forget_exited(id);
        } else if !self.live.is_open(id) {
            if let Some((seq, frames)) = self.live.exited_frames(id, session.snapshot_format) {
                let sink = session.sink();
                for f in frames.iter().filter_map(|f| f.encode().ok()) {
                    if !sink.send_binary(f) {
                        break;
                    }
                }
                return Ok(seq);
            }
        }

        let started = self
            .live
            .start(id, record.cwd.as_deref())
            .map_err(|e| AttachError::Internal(format!("could not start the shell: {e}")))?;
        if started {
            if let Err(e) = self.terminals_opened(&[id]) {
                if let Some(r) = self.live.take(id) {
                    tokio::task::spawn_blocking(move || r.engine.shutdown());
                }
                return Err(AttachError::Internal(e.to_string()));
            }
            self.roster.update(id, |e| e.state = TerminalState::Idle);
            self.status.poke();
        }

        let (tx, rx) = oneshot::channel();
        let sink = session.sink();
        let session_id = session.id;
        let format = session.snapshot_format;
        let terminal_id = id.to_string();
        let sent = self.live.with_running(id, |run| {
            let stream = run.stream.clone();
            run.engine.send(Cmd::Inspect(Box::new(move |emu| {
                let result = catch_up_frames(emu, format, &terminal_id);
                let _ = tx.send(result.map(|make| {
                    let mut s = stream.lock().unwrap_or_else(|p| p.into_inner());
                    let frames = make(s.seq);
                    let encoded: Vec<Vec<u8>> =
                        frames.iter().filter_map(|f| f.encode().ok()).collect();
                    let ok = encoded.iter().all(|f| sink.send_binary(f.clone()));
                    if ok && !s.sessions.iter().any(|a| a.session_id == session_id) {
                        s.sessions.push(Attached::new(session_id, sink, format));
                    }
                    s.seq
                }));
            })));
        });
        if sent.is_none() {
            return Err(AttachError::Internal("the Terminal stopped".into()));
        }
        match rx.await {
            Ok(Ok(seq)) => {
                self.git.poke(id);
                Ok(seq)
            }
            Ok(Err(m)) => Err(AttachError::Internal(m)),
            Err(_) => Err(AttachError::Internal("the Terminal stopped".into())),
        }
    }

    /// Send a fresh snapshot to every session of `id` that fell past the
    /// backlog cap, then let live frames flow to it again (JRST-803). The
    /// snapshot is current as of the stream's seq (taken on the owner thread
    /// under the stream lock); the client follows from seq + 1.
    pub fn catch_up(&self, id: &str) {
        let terminal_id = id.to_string();
        self.live.with_running(id, |run| {
            let stream = run.stream.clone();
            run.engine.send(Cmd::Inspect(Box::new(move |emu| {
                let mut formats: Vec<SnapshotFormat> = Vec::new();
                for a in stream.lock().unwrap_or_else(|p| p.into_inner()).sessions.iter() {
                    if a.catching_up && !formats.contains(&a.format) {
                        formats.push(a.format);
                    }
                }
                if formats.is_empty() {
                    return;
                }
                // One set of frames per distinct negotiated format (a failure drops those sessions).
                let makers: Vec<_> =
                    formats.into_iter().map(|f| (f, catch_up_frames(emu, f, &terminal_id).ok())).collect();
                let mut s = stream.lock().unwrap_or_else(|p| p.into_inner());
                let seq = s.seq;
                let built: Vec<(SnapshotFormat, Option<Vec<Vec<u8>>>)> = makers
                    .into_iter()
                    .map(|(f, make)| {
                        let enc = make.and_then(|make| make(seq).iter().map(|fr| fr.encode().ok()).collect());
                        (f, enc)
                    })
                    .collect();
                s.sessions.retain_mut(|a| {
                    if !a.catching_up {
                        return true;
                    }
                    let Some(frames) = built.iter().find(|(f, _)| *f == a.format).and_then(|(_, e)| e.as_ref())
                    else {
                        return false;
                    };
                    // Charged (past the cap) so the next catch-up drops an unread one.
                    let sent = frames.iter().all(|f| {
                        let generation =
                            a.backlog.lock().unwrap_or_else(|p| p.into_inner()).force(f.len());
                        a.sink.send_charged(f.clone(), &a.backlog, generation)
                    });
                    if !sent {
                        return false;
                    }
                    a.catching_up = false;
                    true
                });
            })));
        });
    }

    /// Resume streaming an Open Terminal to `session` from `last_seq` (JRST-802).
    /// If the ring still holds every frame after `last_seq`, exactly those are
    /// sent (no snapshot) and the result is `(seq, true)`; otherwise the session
    /// gets a fresh snapshot like [`Ctx::attach`] and `(seq, false)`. Replay and
    /// joining happen under the stream lock, so nothing is missed or repeated.
    /// A Terminal that is not Open is `NotFound` here (resume never starts one).
    pub async fn resume(
        &self,
        session: &Session,
        id: &str,
        last_seq: u64,
    ) -> Result<(u64, bool), AttachError> {
        let sink = session.sink();
        let session_id = session.id;
        let replayed = self
            .live
            .with_running(id, |run| {
                let mut s = run.stream.lock().unwrap_or_else(|p| p.into_inner());
                let frames = s.ring.since(last_seq)?;
                let ok = frames.iter().all(|f| sink.send_binary(f.to_vec()));
                let seq = s.seq;
                if ok && !s.sessions.iter().any(|a| a.session_id == session_id) {
                    s.sessions.push(Attached::new(session_id, sink.clone(), session.snapshot_format));
                }
                Some(seq)
            })
            .ok_or(AttachError::NotFound)?;
        match replayed {
            Some(seq) => {
                self.git.poke(id);
                Ok((seq, true))
            }
            None => self.attach(session, id).await.map(|seq| (seq, false)),
        }
    }

    /// Resize an Open Terminal's PTY and emulator. A `Resize` frame goes out in
    /// seq order with the output (ADR 0009). Returns false if it is not Open.
    /// Who may call this (the Input holder) is JRST-800/801.
    pub fn resize_terminal(&self, id: &str, size: Size) -> bool {
        self.live
            .with_running(id, |run| {
                run.engine.send(Cmd::Resize {
                    cols: size.cols,
                    rows: size.rows,
                    cell_w: size.cell_w as f32,
                    cell_h: size.cell_h as f32,
                })
            })
            .is_some()
    }

    /// Typing from `session` (key, paste, mouse): it becomes the Input holder
    /// and the PTY resizes to its reported size (before the input is sent, so
    /// the program sees the right size). Roster gets one delta on a change.
    /// False if the Terminal is not Open (nothing recorded).
    pub fn take_input(&self, terminal_id: &str, session: &Session) -> bool {
        if !self.live.is_open(terminal_id) {
            return false;
        }
        let effect = locked(&self.input).take(terminal_id, &who(session));
        self.apply_input(terminal_id, effect);
        true
    }

    /// Record the size `session` shows the Terminal at; resizes the PTY only
    /// when `session` is the holder.
    pub fn report_size(&self, terminal_id: &str, session: &Session, size: Size) {
        let effect = locked(&self.input).report(terminal_id, &who(session), size);
        self.apply_input(terminal_id, effect);
    }

    /// `session` looks at `terminal` (JRST-801/805): replaces its previous
    /// focus, clears Needs you, and, when nobody holds input, becomes the
    /// holder (the PTY takes its size). False if the Terminal is not in the
    /// roster.
    pub fn focus(&self, terminal_id: &str, session: &Session) -> bool {
        if self.roster.get(terminal_id).is_none() {
            return false;
        }
        let open = self.live.is_open(terminal_id);
        let (focused, watched_now, left_watched) = {
            let mut h = locked(&self.input);
            let f = h.focus(terminal_id, &who(session), open);
            let left = f.left.clone().map(|l| (h.is_focused(&l), l));
            let now = h.is_focused(terminal_id);
            (f, now, left)
        };
        self.status.set_watched(terminal_id, watched_now);
        if let Some((still, left)) = left_watched {
            self.status.set_watched(&left, still);
        }
        self.apply_input(terminal_id, focused.effect);
        self.status.clear_need(terminal_id);
        crate::status::tick(self, std::time::Instant::now());
        true
    }

    /// `session` looks at no Terminal (window blurred): clear its focus so
    /// the Terminal is no longer watched by it. Holder and sizes stay.
    pub fn blur(&self, session: &Session) {
        let unfocused = {
            let mut h = locked(&self.input);
            h.release_focus(session.id).map(|t| (h.is_focused(&t), t))
        };
        if let Some((still, t)) = unfocused {
            self.status.set_watched(&t, still);
        }
    }

    /// A connection ended: forget its sizes and focus; Terminals it held
    /// become unheld.
    pub fn release_input(&self, session_id: u64) {
        let (freed, unfocused) = {
            let mut h = locked(&self.input);
            let freed = h.release_session(session_id);
            let unfocused = h.release_focus(session_id).map(|t| (h.is_focused(&t), t));
            (freed, unfocused)
        };
        if let Some((still, t)) = unfocused {
            self.status.set_watched(&t, still);
        }
        for id in freed {
            self.roster.update(&id, |e| e.input_holder = None);
        }
    }

    fn apply_input(&self, terminal_id: &str, effect: crate::input::Effect) {
        if let Some(holder) = effect.holder {
            self.roster.update(terminal_id, |e| e.input_holder = holder);
        }
        if let Some(size) = effect.resize {
            self.resize_terminal(terminal_id, size);
        }
    }

    /// End an Open Terminal's shell and mark it Stopped (durable + roster).
    /// Returns false if it was not Open. Used when the shell exits by itself
    /// and by close (JRST-792; flush last bytes to sessions before calling if
    /// the roster `removed` delta must follow them).
    pub async fn stop_terminal(&self, id: &str) -> bool {
        self.stop_with(id, None).await
    }

    /// The shell of `id` exited by itself (the reaper): keep its last screen,
    /// stop it and mark it `ended: Exited` so the person decides (JRST-869).
    pub async fn shell_exited(&self, id: &str) -> bool {
        let Some(screen) = self.capture_screen(id).await else { return self.stop_terminal(id).await };
        self.live.keep_exited(id, screen);
        if self.stop_with(id, Some(EndedReason::Exited)).await {
            true
        } else {
            self.live.forget_exited(id);
            false
        }
    }

    /// Read the screen off the (exited, but still owned) emulator.
    async fn capture_screen(&self, id: &str) -> Option<LastScreen> {
        let (tx, rx) = oneshot::channel();
        self.live.with_running(id, |run| {
            let stream = run.stream.clone();
            run.engine.send(Cmd::Inspect(Box::new(move |emu| {
                let snapshot = emu.snapshot().ok();
                emu.invalidate();
                let reemit = jait_term::reemit::encode(emu);
                let (cols, rows, cw, ch) = emu.size();
                let size = Size { cols, rows, cell_w: cw as u16, cell_h: ch as u16 };
                let seq = stream.lock().unwrap_or_else(|p| p.into_inner()).seq;
                let _ = tx.send(LastScreen { seq, snapshot, reemit, size });
            })));
        })?;
        rx.await.ok()
    }

    async fn stop_with(&self, id: &str, ended: Option<EndedReason>) -> bool {
        let Some(run) = self.live.take(id) else { return false };
        // Reaps the child and joins the threads: off the async workers.
        let _ = tokio::task::spawn_blocking(move || run.engine.shutdown()).await;
        let _ = self.terminals_stopped(&[id]);
        self.status.forget(id);
        locked(&self.input).forget_terminal(id);
        self.roster.update(id, |e| {
            e.state = TerminalState::Stopped;
            e.busy = false;
            e.need = None;
            e.sidebar = None;
            e.input_holder = None;
            e.ended = ended;
        });
        true
    }
}

/// Send catch-up snapshots to clients that fell behind. Runs until the Host is gone.
pub fn spawn_catch_up(ctx: &Arc<Ctx>, mut requests: mpsc::UnboundedReceiver<String>) {
    let ctx: Weak<Ctx> = Arc::downgrade(ctx);
    tokio::spawn(async move {
        while let Some(id) = requests.recv().await {
            let Some(ctx) = ctx.upgrade() else { return };
            ctx.catch_up(&id);
        }
    });
}

/// Mark Terminals Stopped when their shell ends. Runs until the Host is gone.
pub fn spawn_reaper(ctx: &Arc<Ctx>, mut exits: mpsc::UnboundedReceiver<String>) {
    let ctx: Weak<Ctx> = Arc::downgrade(ctx);
    tokio::spawn(async move {
        while let Some(id) = exits.recv().await {
            let Some(ctx) = ctx.upgrade() else { return };
            ctx.shell_exited(&id).await;
        }
    });
}

fn who(session: &Session) -> crate::input::Who {
    crate::input::Who { session: session.id, kind: session.client, device_name: session.device_name.clone() }
}
