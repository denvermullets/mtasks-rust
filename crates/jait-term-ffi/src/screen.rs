//! C7 (JRAN-170): attach to a Terminal and read its grid (ADRs 0009, 0011, 0024).
//!
//! `attach(host, terminal)` asks the Host to stream the Terminal. Each attached
//! Terminal is an actor: one thread (an [`Owner`]) that owns the phone's own
//! libghostty-vt `Emulator`. It reassembles the Host's snapshot (usable at the
//! READY part, history fills in at END), then follows the seq'd Output and
//! Resize frames. The Emulator is always at the Input holder's size: the Host
//! resizes the PTY to the holder and sends that as a Resize frame, so the grid
//! simply follows. Kotlin reads `grid()` when `TermChange::Screen` fires.
//!
//! Crate-private surface for C8, C9, C12, C13, C14: [`ScreenStore`] is the
//! `Live` consumer (registered in `TermCore::live()`); the per-Terminal state
//! machine is [`Machine`].

use std::collections::HashMap;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use jait_host_client::connection::{Event, Handle};
use jait_proto::control::{AttachResult, Call, Event as HostEvent, GitBar, ResumeResult, ClientKind, InputHolder, Outcome, RequestId};
use jait_proto::envelope::{Assembler, Body, Frame, Progress, Size};
use jait_term::engine::emulator::Emulator;
use jait_term::{CursorShape, Frame as TermFrame, TermTheme};

use crate::changes::{Emitter, TermChange};
use crate::live::LiveEvent;
use crate::terminal_thread::Owner;
use crate::{TermCore, TermError};

/// Rows of history the phone keeps per attached Terminal.
const SCROLLBACK_ROWS: usize = 5_000;

/// Bits of [`GridCell::attrs`].
pub const ATTR_BOLD: u8 = 1;
pub const ATTR_ITALIC: u8 = 2;
pub const ATTR_FAINT: u8 = 4;
pub const ATTR_UNDERLINE: u8 = 8;
pub const ATTR_STRIKE: u8 = 16;

/// One cell of the grid.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GridCell {
    /// What is drawn: one grapheme, `" "` for a blank. Empty for the second
    /// half of a wide character (the wide cell before it has `wide = true`).
    pub text: String,
    /// A double-width character: it covers this cell and the next.
    pub wide: bool,
    /// Foreground, `0xRRGGBB`, already resolved (inverse applied).
    pub fg: u32,
    /// Background, `0xRRGGBB`.
    pub bg: u32,
    /// Bits: bold 1, italic 2, faint 4, underline 8, strikethrough 16.
    pub attrs: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GridRow {
    /// Exactly `cols` cells.
    pub cells: Vec<GridCell>,
    /// The text soft-wraps onto the next row.
    pub wrapped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GridCursorShape {
    Block,
    Bar,
    Underline,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GridCursor {
    pub col: u16,
    pub row: u16,
    pub shape: GridCursorShape,
    /// `0xRRGGBB`.
    pub color: u32,
}

/// Who holds a Terminal's input (the one whose size the grid has).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GridHolderKind {
    /// Nobody typed yet: the grid keeps the last size the Host used.
    Nobody,
    /// The desktop.
    Desktop,
    /// This phone (see `set_device_name`).
    ThisPhone,
    /// Another paired device, named in `device_name`.
    OtherDevice,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GridHolder {
    pub kind: GridHolderKind,
    pub device_name: Option<String>,
    /// "On iPad" for another device holding it; `None` otherwise.
    pub badge: Option<String>,
}

/// The git bar for an attached Terminal: the Host's `Event::Git` (JRST-807).
/// Counts, not file lists. The Host reads git only while someone is attached.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TermGitBar {
    /// The work tree's folder.
    pub root: String,
    /// Branch name; `None` when detached.
    pub branch: Option<String>,
    /// Short commit when detached (`None` before the first commit).
    pub commit: Option<String>,
    /// Commits ahead of / behind the upstream; `None` without one.
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub staged: u32,
    pub modified: u32,
    pub untracked: u32,
    pub conflicted: u32,
    /// "Rebasing", "Merging", ... while git is mid-operation.
    pub operation: Option<String>,
}

impl From<GitBar> for TermGitBar {
    fn from(b: GitBar) -> Self {
        Self {
            root: b.root,
            branch: b.branch,
            commit: b.commit,
            ahead: b.ahead,
            behind: b.behind,
            staged: b.staged,
            modified: b.modified,
            untracked: b.untracked,
            conflicted: b.conflicted,
            operation: b.operation,
        }
    }
}

/// One screen of a Terminal, at the Input holder's size.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TermGrid {
    pub host_id: String,
    pub terminal_id: String,
    /// The grid's size: the Input holder's `cols` x `rows` (`rows.len()`).
    pub cols: u16,
    pub rows: Vec<GridRow>,
    /// Cell size in pixels the holder reported (0 when unknown).
    pub cell_width: u16,
    pub cell_height: u16,
    pub cursor: Option<GridCursor>,
    /// Default colours (`0xRRGGBB`), for the area outside the grid.
    pub fg: u32,
    pub bg: u32,
    pub title: String,
    /// The program is on the alternate screen (vim, less).
    pub alt_screen: bool,
    /// A program is capturing the mouse.
    pub mouse_tracking: bool,
    /// Older history is still arriving (the screen itself is complete).
    pub history_loading: bool,
    /// The connection to the Host dropped: this is the last screen it showed.
    pub stale: bool,
    /// The Host's seq this screen is current as of.
    pub seq: u64,
    pub holder: GridHolder,
    /// The git bar, as the Host last sent it. `None` outside a git repo or
    /// before the Host's first `Event::Git` (it sends one soon after attach).
    pub git: Option<TermGitBar>,
}

/// Where an attach stands.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AttachStatus {
    /// `attach` was not called (or `detach` was).
    NotAttached,
    /// Waiting for the Host (connecting, or the snapshot is on its way).
    Waiting,
    /// The screen is available through `grid()`.
    Ready,
    /// The Host refused or the snapshot was bad.
    Failed { message: String },
}

fn rgb(c: [u8; 3]) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

/// A Theme key's Terminal palette as the engine's theme (an unknown key is the default Theme).
fn theme_for_key(key: &str) -> TermTheme {
    let p = jait_theme::term_theme(&jait_theme::THEMES[jait_theme::index_for_key(key)]);
    TermTheme { fg: p.fg, bg: p.bg, cursor: p.cursor, selection: p.selection, light: p.light, ansi: p.ansi }
}

/// The current theme, shared by the store and every Terminal actor.
type SharedTheme = Arc<Mutex<TermTheme>>;

/// A fixed theme for tests that do not care about colours.
#[cfg(test)]
fn default_theme() -> TermTheme {
    let ansi: [[u8; 3]; 16] = [
        [0x1d, 0x1f, 0x21],
        [0xcc, 0x66, 0x66],
        [0xb5, 0xbd, 0x68],
        [0xf0, 0xc6, 0x74],
        [0x81, 0xa2, 0xbe],
        [0xb2, 0x94, 0xbb],
        [0x8a, 0xbe, 0xb7],
        [0xc5, 0xc8, 0xc6],
        [0x96, 0x98, 0x96],
        [0xde, 0x93, 0x5f],
        [0xa8, 0xc2, 0x7b],
        [0xf5, 0xd5, 0x8a],
        [0x93, 0xb6, 0xd2],
        [0xc7, 0xa8, 0xd0],
        [0x9c, 0xd0, 0xca],
        [0xff, 0xff, 0xff],
    ];
    TermTheme {
        fg: [0xc5, 0xc8, 0xc6],
        bg: [0x1d, 0x1f, 0x21],
        cursor: [0xc5, 0xc8, 0xc6],
        selection: [0x37, 0x3b, 0x41],
        light: false,
        ansi,
    }
}

/// What every thread sees of one attached Terminal.
struct Shared {
    /// A change was announced and `grid()` has not been read since.
    dirty: AtomicBool,
    status: Mutex<AttachStatus>,
    stale: AtomicBool,
    /// A screen exists (the resume point below is meaningful).
    has_screen: AtomicBool,
    /// The Host's seq the screen is current as of (C12: sent in `hello` to resume).
    seq: AtomicU64,
    /// The Host's last `Event::Git` for this Terminal.
    git: Mutex<Option<TermGitBar>>,
}

/// An event after the snapshot, replayed onto the full Emulator when the
/// history arrives.
enum Later {
    Output(Vec<u8>),
    Resize(Size),
}

/// The per-Terminal state machine. Lives on the actor thread (the Emulator is !Send).
pub(crate) struct Machine {
    host_id: String,
    terminal_id: String,
    shared: Arc<Shared>,
    emitter: Emitter,
    /// The current Theme's palette: Emulators built from a snapshot or re-emit start in it.
    theme: SharedTheme,
    pub(crate) emu: Option<Emulator>,
    frame: Option<TermFrame>,
    asm: Assembler,
    /// A snapshot is expected (first attach, or a reconnect): output before it is not ours.
    awaiting: bool,
    /// READY arrived, END has not.
    history_pending: bool,
    backlog: Vec<Later>,
    last_seq: u64,
    /// Seq of the snapshot being assembled or last installed (C12: tells a
    /// catch-up snapshot from a duplicate of one already applied).
    snap_seq: Option<u64>,
    /// A resume was sent and the Host has not answered: the first snapshot is
    /// the Host's current state whatever its seq (a Terminal reopened fresh
    /// while the phone was away restarts its seqs lower).
    resuming: bool,
    /// C13: the size of the last Resize seen before a snapshot, which a VT
    /// re-emit is replayed into (the Host sends `Resize` then the re-emit).
    reemit_size: Option<Size>,
    /// A VT re-emit being replayed (its parts share one seq).
    reemit: Option<(Emulator, u64)>,
}

impl Machine {
    fn new(host_id: String, terminal_id: String, shared: Arc<Shared>, emitter: Emitter, theme: SharedTheme) -> Self {
        Self {
            host_id,
            terminal_id,
            shared,
            emitter,
            theme,
            emu: None,
            frame: None,
            asm: Assembler::new(),
            awaiting: true,
            history_pending: false,
            backlog: vec![],
            last_seq: 0,
            snap_seq: None,
            resuming: false,
            reemit_size: None,
            reemit: None,
        }
    }

    fn current_theme(&self) -> TermTheme {
        self.theme.lock().unwrap().clone()
    }

    /// Recolor the live Emulator (and a re-emit being replayed) and make Kotlin redraw.
    fn apply_theme(&mut self) {
        let t = self.current_theme();
        if let Some(emu) = &mut self.emu {
            emu.set_theme(&t);
        }
        if let Some((emu, _)) = &mut self.reemit {
            emu.set_theme(&t);
        }
        self.frame = None;
        self.changed();
    }

    fn changed(&self) {
        if !self.shared.dirty.swap(true, Ordering::SeqCst) {
            self.emitter.emit(vec![TermChange::Screen {
                host_id: self.host_id.clone(),
                terminal_id: self.terminal_id.clone(),
            }]);
        }
    }

    fn fail(&mut self, message: String) {
        *self.shared.status.lock().unwrap() = AttachStatus::Failed { message };
        self.changed();
    }

    /// The connection came back and a new attach was sent: the next snapshot
    /// replaces the Emulator; until it arrives the old screen stays, stale.
    fn restart(&mut self) {
        self.resuming = false;
        self.asm = Assembler::new();
        self.awaiting = true;
        self.history_pending = false;
        self.backlog.clear();
        self.snap_seq = None;
        self.shared.has_screen.store(false, Ordering::SeqCst);
        self.reemit = None;
        if self.emu.is_some() {
            self.shared.stale.store(true, Ordering::SeqCst);
        } else {
            *self.shared.status.lock().unwrap() = AttachStatus::Waiting;
        }
    }

    /// The connection came back and the screen is kept: a `Resume` was sent from
    /// `last_seq`. Replayed frames after it are applied in order; if the Host's
    /// ring no longer has them, a catch-up snapshot arrives instead and replaces
    /// the screen (see `snapshot_part`).
    fn resuming(&mut self) {
        self.resuming = true;
        self.asm = Assembler::new();
        self.history_pending = false;
        self.backlog.clear();
        self.awaiting = false;
        if self.emu.is_some() {
            self.shared.stale.store(true, Ordering::SeqCst);
        }
    }

    /// The Host accepted the resume (replayed or snapshot on the way).
    fn resumed(&mut self) {
        self.resuming = false;
        if self.emu.is_some() && !self.awaiting {
            self.shared.stale.store(false, Ordering::SeqCst);
            self.changed();
        }
    }

    fn set_seq(&mut self, seq: u64) {
        self.last_seq = seq;
        self.shared.seq.store(seq, Ordering::SeqCst);
    }

    fn mark_stale(&mut self) {
        if self.emu.is_some() {
            self.shared.stale.store(true, Ordering::SeqCst);
            self.changed();
        }
    }

    fn frame(&mut self, f: Frame) {
        match f.body {
            Body::SnapshotPart { .. } => self.snapshot_part(&f),
            Body::Output(ref data) => {
                if self.awaiting || f.seq <= self.last_seq {
                    return;
                }
                self.set_seq(f.seq);
                if let Some(emu) = &mut self.emu {
                    emu.feed(data);
                }
                if self.history_pending {
                    self.backlog.push(Later::Output(data.clone()));
                }
                self.changed();
            }
            Body::Resize(size) => {
                if self.awaiting {
                    self.reemit_size = Some(size);
                }
                if self.awaiting || f.seq <= self.last_seq {
                    return;
                }
                self.set_seq(f.seq);
                apply_resize(self.emu.as_mut(), size);
                if self.history_pending {
                    self.backlog.push(Later::Resize(size));
                }
                self.changed();
            }
            Body::VtReemit { end, ref data } if self.awaiting => self.reemit_part(f.seq, end, data),
            Body::VtReemit { .. } => {}
        }
    }

    /// The version-mismatch fallback (ADR 0009): the Host re-emits the screen as
    /// VT bytes, which a fresh Emulator at the Resize frame's size replays.
    /// No history, and the Host is flagged through `AttachResult::reemit`.
    fn reemit_part(&mut self, seq: u64, end: bool, data: &[u8]) {
        if !matches!(&self.reemit, Some((_, s)) if *s == seq) {
            let size = self.reemit_size.unwrap_or(Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 });
            let mut emu = Emulator::new(size.cols, size.rows, SCROLLBACK_ROWS, &self.current_theme(), |_| {}, |_| {});
            apply_resize(Some(&mut emu), size);
            self.reemit = Some((emu, seq));
        }
        if let Some((emu, _)) = &mut self.reemit {
            emu.feed(data);
        }
        if end {
            if let Some((emu, seq)) = self.reemit.take() {
                self.install(emu, seq);
            }
        }
    }

    fn snapshot_part(&mut self, f: &Frame) {
        if self.resuming && self.snap_seq.is_some_and(|s| f.seq != s) {
            // First snapshot since the resume, from a Host whose seqs restarted: it replaces ours.
            self.snap_seq = None;
            self.asm = Assembler::new();
            self.history_pending = false;
            self.backlog.clear();
            self.awaiting = true;
        }
        match self.snap_seq {
            Some(s) if f.seq == s => {
                // The rest of the snapshot in progress; a copy of one already applied is ignored.
                if !(self.awaiting || self.history_pending) {
                    return;
                }
            }
            Some(s) if f.seq < s => return,
            Some(_) => {
                // A newer snapshot (resume fallback, or a catch-up after the backlog cap):
                // it replaces the screen; the old one stays until its READY part.
                self.asm = Assembler::new();
                self.history_pending = false;
                self.backlog.clear();
                self.awaiting = true;
                self.snap_seq = Some(f.seq);
            }
            None => self.snap_seq = Some(f.seq),
        }
        match self.asm.push(f) {
            Err(e) => self.fail(format!("bad snapshot: {e}")),
            Ok(Progress::Pending) => {}
            Ok(Progress::Ready) => {
                let prefix = self.asm.bytes().to_vec();
                match Emulator::from_snapshot_ready(&prefix, SCROLLBACK_ROWS, &self.current_theme(), |_| {}, |_| {}) {
                    Ok(emu) => {
                        self.install(emu, f.seq);
                        self.history_pending = true;
                    }
                    Err(e) => self.fail(format!("bad snapshot: {e}")),
                }
            }
            Ok(Progress::Done(bytes)) => match Emulator::from_snapshot(&bytes, SCROLLBACK_ROWS, &self.current_theme(), |_| {}, |_| {}) {
                Ok(mut emu) => {
                    for later in std::mem::take(&mut self.backlog) {
                        match later {
                            Later::Output(d) => emu.feed(&d),
                            Later::Resize(s) => apply_resize(Some(&mut emu), s),
                        }
                    }
                    let seq = if self.history_pending { self.last_seq } else { f.seq };
                    self.install(emu, seq);
                    self.history_pending = false;
                }
                Err(e) => {
                    self.history_pending = false;
                    self.fail(format!("bad snapshot: {e}"));
                }
            },
        }
    }

    fn install(&mut self, emu: Emulator, seq: u64) {
        self.emu = Some(emu);
        self.frame = None;
        self.set_seq(seq);
        self.shared.has_screen.store(true, Ordering::SeqCst);
        self.awaiting = false;
        self.shared.stale.store(false, Ordering::SeqCst);
        *self.shared.status.lock().unwrap() = AttachStatus::Ready;
        self.changed();
    }

    fn grid(&mut self, holder: GridHolder) -> Option<TermGrid> {
        // Cleared on the actor thread, at the instant the state is read: a change after this re-announces.
        self.shared.dirty.store(false, Ordering::SeqCst);
        let emu = self.emu.as_mut()?;
        if let Some(f) = emu.frame(false) {
            self.frame = Some(f);
        }
        let f = self.frame.clone()?;
        let (_, _, cw, ch) = self.emu.as_ref()?.size();
        Some(self.make_grid(&f, cw, ch, holder))
    }

    /// A grid from a frame (the live one or a scrolled view of history).
    pub(crate) fn make_grid(&self, f: &TermFrame, cw: u32, ch: u32, holder: GridHolder) -> TermGrid {
        TermGrid {
            host_id: self.host_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cols: f.cols,
            rows: f.rows.iter().map(|r| expand_row(r, f)).collect(),
            cell_width: cw as u16,
            cell_height: ch as u16,
            cursor: f.cursor.map(|c| GridCursor {
                col: c.x,
                row: c.y,
                shape: match c.shape {
                    CursorShape::Block => GridCursorShape::Block,
                    CursorShape::Bar => GridCursorShape::Bar,
                    CursorShape::Underline => GridCursorShape::Underline,
                },
                color: rgb(c.color),
            }),
            fg: rgb(f.fg),
            bg: rgb(f.bg),
            title: f.title.clone(),
            alt_screen: f.alt,
            mouse_tracking: f.tracking,
            history_loading: self.history_pending,
            stale: self.shared.stale.load(Ordering::SeqCst),
            seq: self.last_seq,
            holder,
            git: self.shared.git.lock().unwrap().clone(),
        }
    }
}

fn apply_resize(emu: Option<&mut Emulator>, s: Size) {
    if let Some(emu) = emu {
        emu.resize(s.cols, s.rows, s.cell_w as f32, s.cell_h as f32);
    }
}

/// One row as exactly `cols` cells (runs and background spans, expanded).
fn expand_row(row: &jait_term::RowData, f: &TermFrame) -> GridRow {
    let cols = f.cols as usize;
    let blank = GridCell { text: " ".into(), wide: false, fg: rgb(f.fg), bg: rgb(f.bg), attrs: 0 };
    let mut cells = vec![blank; cols];
    for bg in &row.bgs {
        for c in cells.iter_mut().skip(bg.col as usize).take(bg.len as usize) {
            c.bg = rgb(bg.color);
        }
    }
    for run in &row.runs {
        let attrs = (run.bold as u8) * ATTR_BOLD
            | (run.italic as u8) * ATTR_ITALIC
            | (run.faint as u8) * ATTR_FAINT
            | (run.underline as u8) * ATTR_UNDERLINE
            | (run.strike as u8) * ATTR_STRIKE;
        let mut put = |col: usize, text: String, wide: bool| {
            if let Some(c) = cells.get_mut(col) {
                c.text = text;
                c.wide = wide;
                c.fg = rgb(run.fg);
                c.attrs = attrs;
            }
        };
        let col = run.col as usize;
        if run.ascii {
            for (i, ch) in run.text.chars().enumerate() {
                put(col + i, ch.to_string(), false);
            }
        } else {
            // A non-ASCII run is one grapheme, one or two cells wide.
            put(col, run.text.clone(), run.cells == 2);
            if run.cells == 2 {
                put(col + 1, String::new(), false);
            }
        }
    }
    GridRow { cells, wrapped: row.wrapped }
}

/// One attached Terminal.
pub(crate) struct Actor {
    pub(crate) owner: Owner<Machine>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Inner {
    /// The live connection's handle, per Host (`Up` .. `Down`).
    handles: HashMap<String, Handle>,
    /// Attached (wanted) Terminals, by (host, terminal).
    actors: HashMap<(String, String), Arc<Actor>>,
    /// Attach calls awaiting their answer.
    /// (Terminal, was it a `Resume`).
    pending: HashMap<(String, RequestId), (String, bool)>,
}

pub(crate) struct ScreenStore {
    inner: Mutex<Inner>,
    emitter: Emitter,
    /// An override for how the Host names this phone in the Input holder (see `set_device_name`).
    pub(crate) device_name: Mutex<Option<String>>,
    /// What each Host says it calls this phone (its `hello` answer, K9), by Host id.
    host_names: Mutex<HashMap<String, String>>,
    /// C13: which Hosts sent a VT re-emit (the "update JAIT" flag).
    pub(crate) notices: Arc<crate::version::Notices>,
    theme: SharedTheme,
}

impl ScreenStore {
    pub(crate) fn new(emitter: Emitter) -> Self {
        Self { theme: Arc::new(Mutex::new(theme_for_key(jait_theme::DEFAULT_THEME_KEY))), inner: Default::default(), notices: Arc::new(crate::version::Notices::new(emitter.clone())), emitter, device_name: Default::default(), host_names: Default::default() }
    }

    /// Store the Theme's palette and recolor every attached Terminal.
    pub(crate) fn set_theme(&self, key: &str) {
        let inner = self.inner.lock().unwrap();
        *self.theme.lock().unwrap() = theme_for_key(key);
        for a in inner.actors.values() {
            a.owner.post(|m| m.apply_theme());
        }
    }

    fn attach(&self, host_id: &str, terminal_id: &str) -> Result<(), TermError> {
        let mut inner = self.inner.lock().unwrap();
        if self.ensure_actor(&mut inner, host_id, terminal_id)? {
            Self::send_attach(&mut inner, host_id, terminal_id);
        }
        Ok(())
    }

    /// C14: send `Restart` for a Terminal (attaching it first when it is not),
    /// and make its screen wait for the new snapshot (the old one stays, stale).
    pub(crate) fn restart_terminal(&self, host_id: &str, terminal_id: &str) -> Result<(), TermError> {
        let mut inner = self.inner.lock().unwrap();
        let handle = inner.handles.get(host_id).cloned().ok_or(TermError::NotConnected)?;
        self.ensure_actor(&mut inner, host_id, terminal_id)?;
        let id = handle.call(Call::Restart { terminal_id: terminal_id.to_string() });
        inner.pending.insert((host_id.to_string(), id), (terminal_id.to_string(), false));
        if let Some(a) = inner.actors.get(&(host_id.to_string(), terminal_id.to_string())) {
            a.owner.post(|m| m.restart());
        }
        Ok(())
    }

    /// Make the actor for a Terminal; true when it was new.
    fn ensure_actor(&self, inner: &mut Inner, host_id: &str, terminal_id: &str) -> Result<bool, TermError> {
        let key = (host_id.to_string(), terminal_id.to_string());
        if inner.actors.contains_key(&key) {
            return Ok(false);
        }
        let shared = Arc::new(Shared {
            dirty: AtomicBool::new(false),
            status: Mutex::new(AttachStatus::Waiting),
            stale: AtomicBool::new(false),
            has_screen: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            git: Mutex::new(None),
        });
        let (h, t, s, e, th) = (host_id.to_string(), terminal_id.to_string(), shared.clone(), self.emitter.clone(), self.theme.clone());
        let owner = Owner::spawn("jait-term-screen", move || Machine::new(h, t, s, e, th))
            .map_err(|e| TermError::Setup(e.to_string()))?;
        inner.actors.insert(key, Arc::new(Actor { owner, shared }));
        Ok(true)
    }

    fn send_attach(inner: &mut Inner, host_id: &str, terminal_id: &str) {
        if let Some(h) = inner.handles.get(host_id) {
            let id = h.call(Call::Attach { terminal_id: terminal_id.to_string() });
            inner.pending.insert((host_id.to_string(), id), (terminal_id.to_string(), false));
        }
    }

    /// A Terminal with a screen picks up from its seq (the Host replays what it
    /// still has, else sends a catch-up snapshot).
    fn send_resume(inner: &mut Inner, host_id: &str, terminal_id: &str, last_seq: u64) {
        if let Some(h) = inner.handles.get(host_id) {
            let id = h.call(Call::Resume { terminal_id: terminal_id.to_string(), last_seq });
            inner.pending.insert((host_id.to_string(), id), (terminal_id.to_string(), true));
        }
    }

    /// `hello` resume points: each attached Terminal that has a screen, with the seq it is current as of.
    pub(crate) fn resume_points(&self, host_id: &str) -> BTreeMap<String, u64> {
        let inner = self.inner.lock().unwrap();
        inner
            .actors
            .iter()
            .filter(|(k, a)| k.0 == host_id && a.shared.has_screen.load(Ordering::SeqCst))
            .map(|(k, a)| (k.1.clone(), a.shared.seq.load(Ordering::SeqCst)))
            .collect()
    }

    fn detach(&self, host_id: &str, terminal_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner.actors.remove(&(host_id.to_string(), terminal_id.to_string())).is_some() {
            self.notices.detach(host_id, terminal_id);
            if let Some(h) = inner.handles.get(host_id) {
                h.call(Call::Detach { terminal_id: terminal_id.to_string() });
            }
        }
    }

    /// Unpair or forget: drop everything held for the Host.
    pub(crate) fn forget(&self, host_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.handles.remove(host_id);
        inner.actors.retain(|k, _| k.0 != host_id);
        inner.pending.retain(|k, _| k.0 != host_id);
        self.notices.forget(host_id);
    }

    /// The `Live` consumer. Runs inline on the connection task: no blocking.
    pub(crate) fn on_live(&self, host_id: &str, ev: LiveEvent) {
        let mut inner = self.inner.lock().unwrap();
        match ev {
            LiveEvent::Up(handle) => {
                inner.handles.insert(host_id.to_string(), handle);
                inner.pending.retain(|k, _| k.0 != host_id);
                let ids: Vec<String> = inner.actors.keys().filter(|k| k.0 == host_id).map(|k| k.1.clone()).collect();
                for t in ids {
                    let Some(a) = inner.actors.get(&(host_id.to_string(), t.clone())).cloned() else { continue };
                    if a.shared.has_screen.load(Ordering::SeqCst) {
                        a.owner.post(|m| m.resuming());
                        let seq = a.shared.seq.load(Ordering::SeqCst);
                        Self::send_resume(&mut inner, host_id, &t, seq);
                    } else {
                        a.owner.post(|m| m.restart());
                        Self::send_attach(&mut inner, host_id, &t);
                    }
                }
            }
            LiveEvent::Down => {
                inner.handles.remove(host_id);
                inner.pending.retain(|k, _| k.0 != host_id);
                for (_, a) in inner.actors.iter().filter(|(k, _)| k.0 == host_id) {
                    a.owner.post(|m| m.mark_stale());
                }
            }
            LiveEvent::Event(Event::Binary(frames)) => {
                for bytes in frames {
                    let Ok(frame) = Frame::decode(&bytes) else { continue };
                    if let Some(a) = inner.actors.get(&(host_id.to_string(), frame.terminal_id.clone())) {
                        a.owner.post(move |m| m.frame(frame));
                    }
                }
            }
            LiveEvent::Event(Event::Response(r)) => {
                let Some((terminal, resume)) = inner.pending.remove(&(host_id.to_string(), r.id)) else { return };
                let Some(a) = inner.actors.get(&(host_id.to_string(), terminal.clone())).cloned() else { return };
                if resume {
                    match &r.outcome {
                        Outcome::Ok(_) => {
                            if let Some(res) = r.result_as::<ResumeResult>() {
                                self.notices.set(host_id, &terminal, res.reemit);
                            }
                            a.owner.post(|m| m.resumed());
                        }
                        // Not Open on the Host any more: start it again with a fresh attach.
                        Outcome::Err(_) => {
                            a.owner.post(|m| m.restart());
                            Self::send_attach(&mut inner, host_id, &terminal);
                        }
                    }
                    return;
                }
                match &r.outcome {
                    Outcome::Ok(_) => {
                        // C13: the Host fell back to a VT re-emit (its snapshot format is newer).
                        if let Some(res) = r.result_as::<AttachResult>() {
                            self.notices.set(host_id, &terminal, res.reemit);
                        }
                    }
                    Outcome::Err(e) => {
                        let msg = e.message.clone();
                        a.owner.post(move |m| m.fail(msg));
                    }
                }
            }
            LiveEvent::Event(Event::Host(HostEvent::Git { terminal_id, repo })) => {
                let Some(a) = inner.actors.get(&(host_id.to_string(), terminal_id)) else { return };
                let bar = repo.map(TermGitBar::from);
                let mut git = a.shared.git.lock().unwrap();
                if *git != bar {
                    *git = bar;
                    a.owner.post(|m| m.changed());
                }
            }
            LiveEvent::Event(_) => {}
        }
    }

    /// Remember the name `host_id` gave this phone on its latest connection.
    pub(crate) fn set_host_name(&self, host_id: &str, name: Option<String>) {
        let mut m = self.host_names.lock().unwrap();
        match name {
            Some(n) => m.insert(host_id.to_string(), n),
            None => m.remove(host_id),
        };
    }

    /// The name that marks this phone in `host_id`'s Input holder: the
    /// `set_device_name` override, else what that Host called it.
    pub(crate) fn own_name(&self, host_id: &str) -> Option<String> {
        self.device_name.lock().unwrap().clone().or_else(|| self.host_names.lock().unwrap().get(host_id).cloned())
    }

    pub(crate) fn actor(&self, host_id: &str, terminal_id: &str) -> Option<Arc<Actor>> {
        self.inner.lock().unwrap().actors.get(&(host_id.to_string(), terminal_id.to_string())).cloned()
    }
}

pub(crate) fn holder_of(h: Option<InputHolder>, own: Option<&str>) -> GridHolder {
    let Some(h) = h else { return GridHolder { kind: GridHolderKind::Nobody, device_name: None, badge: None } };
    match h.kind {
        ClientKind::Desktop => GridHolder { kind: GridHolderKind::Desktop, device_name: None, badge: None },
        ClientKind::Device => {
            let mine = own.is_some() && h.device_name.as_deref().map(str::trim) == own.map(str::trim);
            let badge = if mine { None } else { Some(match h.device_name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                Some(name) => format!("On {name}"),
                None => "On another device".to_string(),
            }) };
            GridHolder {
                kind: if mine { GridHolderKind::ThisPhone } else { GridHolderKind::OtherDevice },
                device_name: h.device_name,
                badge,
            }
        }
    }
}

#[uniffi::export]
impl TermCore {
    /// Draw every Terminal in a Theme's Terminal palette (ADR 0027). An unknown
    /// key is the default Theme. Terminals attached or re-snapshotted later start
    /// in it too. Fires `TermChange::Screen` for each attached Terminal so the
    /// app re-reads `grid()`.
    pub fn set_theme(&self, key: String) {
        self.screen.set_theme(&key);
    }

    /// Show a Terminal: ask the Host to stream it (this starts a Stopped
    /// Terminal) and keep a screen for it. Returns at once. If the Host is not
    /// connected yet the attach is sent when it is; after a reconnect it is sent
    /// again. Safe to call twice. Watch `TermChange::Screen` and `attach_status`,
    /// then read `grid`.
    pub fn attach(&self, host_id: String, terminal_id: String) -> Result<(), TermError> {
        self.live()?;
        self.screen.attach(&host_id, &terminal_id)
    }

    /// Stop showing a Terminal: the Host stops streaming it (it keeps running)
    /// and its screen is dropped. Safe on one that is not attached.
    pub fn detach(&self, host_id: String, terminal_id: String) {
        self.screen.detach(&host_id, &terminal_id);
        self.view.drop_terminal(&host_id, &terminal_id);
    }

    /// Where an attach stands: waiting, ready, or failed with the Host's words.
    pub fn attach_status(&self, host_id: String, terminal_id: String) -> AttachStatus {
        match self.screen.actor(&host_id, &terminal_id) {
            Some(a) => a.shared.status.lock().unwrap().clone(),
            None => AttachStatus::NotAttached,
        }
    }

    /// The Terminal's screen now, at the Input holder's size, with who holds
    /// input. `None` until the snapshot's READY part has arrived (or when not
    /// attached). Blocks only while the Terminal's thread catches up on queued
    /// output, so call it off the main thread. Reading it re-arms the next
    /// `TermChange::Screen`.
    pub fn grid(&self, host_id: String, terminal_id: String) -> Option<TermGrid> {
        let a = self.screen.actor(&host_id, &terminal_id)?;
        let own = self.screen.own_name(&host_id);
        let holder = holder_of(self.roster.input_holder(&host_id, &terminal_id), own.as_deref());
        a.owner.with(move |m| m.grid(holder)).flatten()
    }

    /// Override the name that marks this phone in a Terminal's Input holder.
    /// Not needed: each Host tells the phone its own name on connect (K9), and
    /// a grid whose holder is this phone says `ThisPhone`. `None` goes back to
    /// the Host's name.
    pub fn set_device_name(&self, name: Option<String>) {
        *self.screen.device_name.lock().unwrap() = name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::start_dispatcher;
    use jait_proto::envelope::split_snapshot;

    const ID: &str = "0b0c2a4e-6f3a-4a52-9d44-2f6f0a1d7c10";

    fn machine() -> Machine {
        let shared = Arc::new(Shared {
            dirty: AtomicBool::new(false),
            status: Mutex::new(AttachStatus::Waiting),
            stale: AtomicBool::new(false),
            has_screen: AtomicBool::new(false),
            seq: AtomicU64::new(0),
            git: Mutex::new(None),
        });
        let emitter = start_dispatcher(Default::default()).unwrap();
        Machine::new("h".into(), ID.into(), shared, emitter, Arc::new(Mutex::new(default_theme())))
    }

    fn snapshot_frames(text: &str, seq: u64) -> Vec<Frame> {
        let mut e = Emulator::new(40, 5, 100, &default_theme(), |_| {}, |_| {});
        e.feed(text.as_bytes());
        let s = e.snapshot().unwrap();
        split_snapshot(ID, seq, &s.bytes, s.ready_offset).unwrap()
    }

    fn first_line(m: &mut Machine) -> String {
        let holder = GridHolder { kind: GridHolderKind::Nobody, device_name: None, badge: None };
        let g = m.grid(holder).unwrap();
        g.rows.iter().map(|r| r.cells.iter().map(|c| c.text.as_str()).collect::<String>().trim_end().to_string()).find(|l| !l.is_empty()).unwrap_or_default()
    }

    #[test]
    fn a_resume_snapshot_from_a_host_whose_seqs_restarted_replaces_the_screen() {
        let mut m = machine();
        for f in snapshot_frames("old screen", 500) {
            m.frame(f);
        }
        assert_eq!((first_line(&mut m), m.last_seq), ("old screen".to_string(), 500));
        m.resuming();
        for f in snapshot_frames("fresh screen", 7) {
            m.frame(f);
        }
        assert_eq!((first_line(&mut m), m.last_seq), ("fresh screen".to_string(), 7));
        m.resumed();
        // A copy of the same snapshot (hello resume plus Call::Resume) changes nothing.
        for f in snapshot_frames("fresh screen", 7) {
            m.frame(f);
        }
        assert_eq!(first_line(&mut m), "fresh screen");
    }

    #[test]
    fn a_snapshot_after_set_theme_builds_its_emulator_in_the_theme() {
        let mut m = machine();
        for f in snapshot_frames("themed", 5) {
            m.frame(f);
        }
        let g = |m: &mut Machine| m.grid(GridHolder { kind: GridHolderKind::Nobody, device_name: None, badge: None }).unwrap();
        let p = theme_for_key("nervosa");
        assert_ne!(g(&mut m).bg, rgb(p.bg));
        *m.theme.lock().unwrap() = p.clone();
        m.apply_theme();
        assert_eq!((g(&mut m).fg, g(&mut m).bg), (rgb(p.fg), rgb(p.bg)));
        // A newer snapshot (catch-up / reconnect) builds a fresh Emulator: still in the theme.
        m.restart();
        for f in snapshot_frames("again", 9) {
            m.frame(f);
        }
        assert_eq!((first_line(&mut m), g(&mut m).bg), ("again".to_string(), rgb(p.bg)));
    }

    #[test]
    fn a_stale_lower_snapshot_outside_a_resume_is_ignored() {
        let mut m = machine();
        for f in snapshot_frames("current", 500) {
            m.frame(f);
        }
        for f in snapshot_frames("stale", 7) {
            m.frame(f);
        }
        assert_eq!((first_line(&mut m), m.last_seq), ("current".to_string(), 500));
    }
}
