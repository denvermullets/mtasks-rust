//! Mirrors of Host Terminals (ADR 0009, JRST-820). A mirror is an `Emulator`
//! built from the Host's snapshot and fed the Host's seq'd stream (output and
//! resizes); it is drawn through the same `Frame` path as an in-app Terminal.
//!
//! [`Follower`] is the plain seq bookkeeping (assemble a snapshot, then follow
//! seq+1, ignore stale and duplicate seqs, flag a gap). [`Mirror`] adds the
//! `Emulator`; [`Mirrors`] is the set the app holds, keyed by Host Terminal id.
//! Everything runs on the UI thread (`Emulator` is `!Send`); the connection
//! task only hands over raw binary messages.
//!
//! The mirror never answers the program: the reply closure is a no-op (input
//! goes to the Host, JRST-823).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use jait_proto::envelope::{Assembler, Body, Frame as Envelope, Progress, Size};
use jait_term::engine::emulator::{Emulator, SCROLLBACK_ROWS};
use jait_term::pointer::PointerTarget;
use jait_term::{Frame, MouseInput, TermTheme};

use crate::host_client::attach::{plan, Have, Op, Want};

/// What one envelope frame asks of the Emulator.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do (stale, duplicate, or before the snapshot).
    Skip,
    /// Replace the Emulator with one built from this whole snapshot.
    Snapshot(Vec<u8>),
    /// The Host could not send its snapshot format (JRST-814): draw this VT
    /// re-emit on a blank screen of `size` (the Resize that came with it).
    Reemit { size: Option<Size>, bytes: Vec<u8> },
    Output(Vec<u8>),
    Resize(Size),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Broken {
    /// A snapshot part did not fit the one being assembled.
    Snapshot,
}

/// Seq bookkeeping for one Terminal's stream. Plain; no Emulator.
#[derive(Debug, Default)]
pub struct Follower {
    asm: Assembler,
    /// The seq the next Output/Resize must carry; `None` before any snapshot.
    next: Option<u64>,
    /// The Resize the Host sends ahead of a re-emit, at the re-emit's seq.
    reemit_size: Option<(u64, Size)>,
}

impl Follower {
    pub fn accept(&mut self, frame: &Envelope) -> Result<Step, Broken> {
        match &frame.body {
            Body::SnapshotPart { .. } => match self.asm.push(frame) {
                Ok(Progress::Done(bytes)) => {
                    self.asm = Assembler::new();
                    self.next = Some(frame.seq + 1);
                    Ok(Step::Snapshot(bytes))
                }
                Ok(_) => Ok(Step::Skip),
                Err(_) => {
                    self.asm = Assembler::new();
                    Err(Broken::Snapshot)
                }
            },
            Body::VtReemit { .. } => match self.asm.push(frame) {
                Ok(Progress::Done(bytes)) => {
                    self.asm = Assembler::new();
                    self.next = Some(frame.seq + 1);
                    let size = self.reemit_size.take().filter(|(seq, _)| *seq == frame.seq).map(|(_, s)| s);
                    Ok(Step::Reemit { size, bytes })
                }
                Ok(_) => Ok(Step::Skip),
                Err(_) => {
                    self.asm = Assembler::new();
                    Err(Broken::Snapshot)
                }
            },
            Body::Output(_) | Body::Resize(_) => {
                let Some(next) = self.next else {
                    if let Body::Resize(s) = &frame.body {
                        self.reemit_size = Some((frame.seq, *s));
                    }
                    return Ok(Step::Skip);
                };
                if frame.seq < next {
                    return Ok(Step::Skip);
                }
                if frame.seq > next {
                    // A seq was skipped (the Host dropped frames this client
                    // could not keep up with, JRST-803). Its catch-up snapshot
                    // follows: ignore the stream until it lands.
                    self.next = None;
                    self.asm = Assembler::new();
                    return Ok(Step::Skip);
                }
                self.next = Some(next + 1);
                Ok(match &frame.body {
                    Body::Output(b) => Step::Output(b.clone()),
                    Body::Resize(s) => Step::Resize(*s),
                    _ => unreachable!(),
                })
            }
        }
    }

    /// The seq of the last frame taken in (resume point); `None` before a snapshot.
    pub fn last_seq(&self) -> Option<u64> {
        self.next.map(|n| n - 1)
    }
}

/// One Host Terminal's mirror.
struct Mirror {
    follower: Follower,
    emu: Option<Emulator>,
    /// Bytes arrived since the cached frame was built.
    dirty: bool,
    frame: Option<Arc<Frame>>,
    broken: bool,
    /// The Host is sending this stream to us. A detached mirror keeps its
    /// picture and `last_seq` for a later resume (JRST-821).
    attached: bool,
    /// Attached by `Hello.resume`; settled once the full roster says whether
    /// the Host could resume it.
    via_hello: bool,
    /// Drawn from a VT re-emit: this client could not read the Host's
    /// snapshot format and should be updated (JRST-814, story 53).
    reemit: bool,
}

impl Mirror {
    fn new() -> Mirror {
        Mirror { follower: Follower::default(), emu: None, dirty: false, frame: None, broken: false, attached: true, via_hello: false, reemit: false }
    }

    /// Fold in one envelope frame. True when the picture changed.
    fn push(&mut self, frame: &Envelope, theme: &TermTheme) -> bool {
        match self.follower.accept(frame) {
            Ok(Step::Skip) => false,
            Ok(Step::Snapshot(bytes)) => {
                match Emulator::from_snapshot(&bytes, SCROLLBACK_ROWS, theme, |_| {}, |_| {}) {
                    Ok(e) => {
                        self.emu = Some(e);
                        self.reemit = false;
                        self.dirty = true;
                        true
                    }
                    Err(_) => {
                        self.broken = true;
                        false
                    }
                }
            }
            Ok(Step::Reemit { size, bytes }) => {
                let (cols, rows) = size.map_or((80, 24), |s| (s.cols, s.rows));
                let mut e = Emulator::new(cols, rows, SCROLLBACK_ROWS, theme, |_| {}, |_| {});
                if let Some(s) = size {
                    e.resize(s.cols, s.rows, f32::from(s.cell_w), f32::from(s.cell_h));
                }
                e.feed(&bytes);
                self.emu = Some(e);
                self.reemit = true;
                self.dirty = true;
                true
            }
            Ok(Step::Output(bytes)) => {
                let Some(e) = self.emu.as_mut() else { return false };
                e.feed(&bytes);
                self.dirty = true;
                true
            }
            Ok(Step::Resize(s)) => {
                let Some(e) = self.emu.as_mut() else { return false };
                e.resize(s.cols, s.rows, f32::from(s.cell_w), f32::from(s.cell_h));
                self.dirty = true;
                true
            }
            Err(_) => {
                self.broken = true;
                false
            }
        }
    }

    fn frame(&mut self) -> Option<Arc<Frame>> {
        let e = self.emu.as_mut()?;
        if self.dirty || self.frame.is_none() {
            // No `invalidate()` here: the Emulator rebuilds only dirty rows and
            // reuses the rest (by `Arc`), so the Pane re-tessellates just the
            // rows that changed. Forcing a full frame on every echo rebuilt and
            // redrew every row per keystroke. Resize, theme, selection and
            // viewport moves already force a full frame inside the Emulator.
            if let Some(f) = e.frame(false) {
                self.frame = Some(Arc::new(f));
            }
            self.dirty = false;
        }
        self.frame.clone()
    }
}

/// The mirrors the app holds, by Host Terminal id.
#[derive(Default)]
pub struct Mirrors {
    by_id: HashMap<String, Mirror>,
}

impl Mirrors {
    /// The calls that make the attachments exactly `wanted` (id, whether the
    /// Host runs it), applied to the mirrors as they are returned: `Attach`
    /// gets a fresh mirror, `Resume` keeps its picture, `Detach` keeps the
    /// mirror but ignores the stream. Returns nothing once settled.
    pub fn plan(&mut self, wanted: &[(String, bool)]) -> Vec<Op> {
        let want: Vec<Want> = wanted
            .iter()
            .map(|(id, open)| Want {
                id,
                open: *open,
                have: self.by_id.get(id).map(|m| Have {
                    attached: m.attached,
                    broken: m.broken,
                    last_seq: m.follower.last_seq(),
                }),
            })
            .collect();
        let attached: Vec<&str> = self.by_id.iter().filter(|(_, m)| m.attached).map(|(k, _)| k.as_str()).collect();
        let ops = plan(&want, &attached);
        for op in &ops {
            match op {
                Op::Attach(id) => {
                    self.by_id.insert(id.clone(), Mirror::new());
                }
                Op::Resume { id, .. } => {
                    if let Some(m) = self.by_id.get_mut(id) {
                        m.attached = true;
                    }
                }
                Op::Detach(id) => {
                    if let Some(m) = self.by_id.get_mut(id) {
                        m.attached = false;
                    }
                }
            }
        }
        ops
    }

    /// A Resume came back NotFound (not Open): start over with a snapshot.
    /// True when the id has a mirror to replace.
    pub fn restart(&mut self, id: &str) -> bool {
        if !self.by_id.contains_key(id) {
            return false;
        }
        self.by_id.insert(id.to_string(), Mirror::new());
        true
    }

    /// The connection dropped: every mirror is detached and keeps its
    /// picture. Returns the resume points of `wanted` ones for the next hello.
    pub fn link_lost(&mut self, wanted: &[String]) -> BTreeMap<String, u64> {
        let mut points = BTreeMap::new();
        for (id, m) in &mut self.by_id {
            m.attached = false;
            m.via_hello = false;
            if let Some(seq) = m.follower.last_seq() {
                if !m.broken && wanted.contains(id) {
                    points.insert(id.clone(), seq);
                }
            }
        }
        points
    }

    /// The hello that carried `points` was accepted: those mirrors are
    /// attached again (until the roster shows the Host skipped one).
    pub fn link_up(&mut self, points: &BTreeMap<String, u64>) {
        for (id, seq) in points {
            if let Some(m) = self.by_id.get_mut(id) {
                if m.follower.last_seq() == Some(*seq) && !m.broken {
                    m.attached = true;
                    m.via_hello = true;
                }
            }
        }
    }

    /// With the full roster in: a hello-resumed mirror whose Terminal is not
    /// Open was skipped by the Host, so it is detached and plans again.
    pub fn settle_hello(&mut self, is_open: impl Fn(&str) -> bool) {
        for (id, m) in &mut self.by_id {
            if m.via_hello {
                m.via_hello = false;
                if !is_open(id) {
                    m.attached = false;
                }
            }
        }
    }

    /// Drop mirrors of Terminals the Host no longer lists.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.by_id.retain(|id, _| keep(id));
    }

    /// Whether any mirror still awaits `settle_hello`.
    pub fn has_hello_pending(&self) -> bool {
        self.by_id.values().any(|m| m.via_hello)
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Fold in binary WebSocket messages. True when any mirror got new bytes,
    /// which is the only reason to redraw.
    pub fn on_binary(&mut self, messages: &[Vec<u8>], theme: &TermTheme) -> bool {
        let mut changed = false;
        for bytes in messages {
            let Ok(frame) = Envelope::decode(bytes) else { continue };
            if let Some(m) = self.by_id.get_mut(&frame.terminal_id).filter(|m| m.attached) {
                changed |= m.push(&frame, theme);
            }
        }
        changed
    }

    /// Recolour every mirror with the app's theme (JRST-871). Each redraws on
    /// its next `frame`. A mirror's reply closure is a no-op, so a mode-2031
    /// subscriber is told by the Host (`Call::SetTheme`), not from here.
    pub fn set_theme(&mut self, theme: &TermTheme) {
        for m in self.by_id.values_mut() {
            if let Some(e) = m.emu.as_mut() {
                e.set_theme(theme);
                m.dirty = true;
            }
        }
    }

    /// The latest picture of `id`; `None` until its snapshot has arrived.
    pub fn frame(&mut self, id: &str) -> Option<Arc<Frame>> {
        self.by_id.get_mut(id)?.frame()
    }

    /// `id` is drawn from a VT re-emit: this client is too old to read the
    /// Host's snapshot, so the Pane says "update JAIT" (JRST-814).
    pub fn needs_update(&self, id: &str) -> bool {
        self.by_id.get(id).is_some_and(|m| m.reemit)
    }

    /// Whether `id` has a snapshot-built Emulator to draw.
    #[cfg(test)]
    pub fn is_drawn(&self, id: &str) -> bool {
        self.by_id.get(id).is_some_and(|m| m.emu.is_some())
    }

    /// The wheel belongs to the program in `id`: it tracks the mouse, or is a
    /// full-screen program that takes arrow keys. Otherwise the wheel scrolls
    /// the mirror's own history ([`Mirrors::scroll_local`]).
    pub fn wheel_to_host(&self, id: &str) -> bool {
        self.by_id.get(id).and_then(|m| m.emu.as_ref()).is_some_and(|e| e.mouse_tracking() || e.alt_screen())
    }

    /// Scroll the mirror's history (the Host's own view is not moved). True
    /// when the picture changed.
    pub fn scroll_local(&mut self, id: &str, w: jait_term::WheelInput) -> bool {
        let Some(m) = self.by_id.get_mut(id) else { return false };
        let Some(e) = m.emu.as_mut() else { return false };
        e.wheel(w);
        m.dirty = true;
        true
    }

    /// The resume point for `id` (JRST-821).
    #[cfg(test)]
    pub fn last_seq(&self, id: &str) -> Option<u64> {
        self.by_id.get(id)?.follower.last_seq()
    }

    /// A pointer event over the mirror of `id` (JRST-822). Selection is local
    /// (ADR 0007): the mirror Emulator keeps it and it never goes to the Host.
    /// Returns who the event is for; `Program` means the caller sends it to the
    /// Host (JRST-823), `Selection` means it is handled and the picture may have
    /// changed. `None` while `id` has no drawn mirror.
    pub fn mouse(&mut self, id: &str, m: MouseInput) -> Option<PointerTarget> {
        let mirror = self.by_id.get_mut(id)?;
        let emu = mirror.emu.as_mut()?;
        let target = emu.mouse_target(&m);
        // The Emulator keeps its own gesture state; its reply goes nowhere here.
        emu.mouse(m);
        if target == PointerTarget::Selection {
            mirror.dirty = true;
        }
        Some(target)
    }

    /// The selected text of `id`'s mirror: soft-wraps joined, trailing blanks
    /// trimmed, `None` when nothing is selected.
    pub fn selection_text(&self, id: &str) -> Option<String> {
        self.by_id.get(id)?.emu.as_ref()?.selection_text()
    }

    /// How long until a held drag past a mirror's edge should scroll a row;
    /// `None` when no mirror is autoscrolling (so nothing needs a timer).
    pub fn autoscroll_wait(&self) -> Option<std::time::Duration> {
        self.by_id.values().filter_map(|m| m.emu.as_ref()?.autoscroll_wait()).min()
    }

    /// Scroll every autoscrolling mirror that is due. True when any moved.
    pub fn tick_autoscroll(&mut self) -> bool {
        let mut moved = false;
        for m in self.by_id.values_mut() {
            if let Some(e) = m.emu.as_mut() {
                if e.tick_autoscroll() {
                    m.dirty = true;
                    moved = true;
                }
            }
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::envelope::{split_output, split_reemit, split_snapshot};

    const ID: &str = "0b0c2a4e-6f3a-4a52-9d44-2f6f0a1d7c10";

    fn theme() -> TermTheme {
        crate::terminal::active_term_theme()
    }

    fn want() -> Vec<(String, bool)> {
        vec![(ID.to_string(), true)]
    }

    fn host() -> Emulator {
        Emulator::new(40, 5, SCROLLBACK_ROWS, &theme(), |_| {}, |_| {})
    }

    fn text(f: &Frame) -> String {
        f.rows
            .iter()
            .map(|r| r.runs.iter().map(|run| run.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn encode(frames: Vec<Envelope>) -> Vec<Vec<u8>> {
        frames.iter().map(|f| f.encode().unwrap()).collect()
    }

    fn snapshot_msgs(e: &mut Emulator, seq: u64) -> Vec<Vec<u8>> {
        let s = e.snapshot().unwrap();
        encode(split_snapshot(ID, seq, &s.bytes, s.ready_offset).unwrap())
    }

    #[test]
    fn a_theme_change_recolours_a_drawn_mirror_at_once() {
        let mut h = host();
        h.feed(b"hello\r\n");
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 3), &theme());
        let before = m.frame(ID).unwrap();
        let mut next = theme();
        next.bg = [1, 2, 3];
        next.light = !next.light;
        m.set_theme(&next);
        let after = m.frame(ID).unwrap();
        assert_ne!(before.bg, [1, 2, 3]);
        assert_eq!(after.bg, [1, 2, 3]);
        assert!(text(&after).contains("hello"));
    }

    #[test]
    fn snapshot_then_output_draws_what_the_host_has() {
        let mut h = host();
        h.feed(b"hello\r\n");
        let mut m = Mirrors::default();
        assert_eq!(m.plan(&want()), vec![Op::Attach(ID.to_string())]);
        assert!(m.plan(&want()).is_empty(), "attached once");
        assert!(m.on_binary(&snapshot_msgs(&mut h, 3), &theme()));
        assert!(m.is_drawn(ID));
        assert!(text(&m.frame(ID).unwrap()).contains("hello"));
        assert!(m.on_binary(&encode(split_output(ID, 4, b"world").unwrap()), &theme()));
        assert!(text(&m.frame(ID).unwrap()).contains("world"));
        assert_eq!(m.last_seq(ID), Some(4));
    }

    fn reemit_msgs(e: &mut Emulator, seq: u64) -> Vec<Vec<u8>> {
        let size = Size { cols: 40, rows: 5, cell_w: 8, cell_h: 16 };
        let mut frames = vec![Envelope::new(ID, seq, Body::Resize(size))];
        frames.extend(split_reemit(ID, seq, &jait_term::reemit::encode(e)).unwrap());
        encode(frames)
    }

    #[test]
    fn an_echo_rebuilds_only_the_rows_it_touched() {
        let mut h = host();
        h.feed(b"one\r\ntwo\r\nthree\r\n$ ");
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 3), &theme());
        let before = m.frame(ID).unwrap();
        assert!(m.on_binary(&encode(split_output(ID, 4, b"x").unwrap()), &theme()));
        let after = m.frame(ID).unwrap();
        let changed = crate::views::terminal_panel::changed_rows(&before.rows, &after.rows);
        assert_eq!(changed, vec![3], "only the prompt row is rebuilt, so only its Pane cache clears");
    }

    #[test]
    fn a_vt_reemit_draws_the_screen_and_asks_for_an_update() {
        let mut h = host();
        h.feed(b"hello\r\n");
        let mut m = Mirrors::default();
        m.plan(&want());
        assert!(!m.needs_update(ID));
        assert!(m.on_binary(&reemit_msgs(&mut h, 7), &theme()));
        assert!(m.is_drawn(ID));
        assert!(text(&m.frame(ID).unwrap()).contains("hello"));
        assert!(m.needs_update(ID));
        assert_eq!(m.last_seq(ID), Some(7));
        assert!(m.on_binary(&encode(split_output(ID, 8, b"world").unwrap()), &theme()));
        assert!(text(&m.frame(ID).unwrap()).contains("world"));
    }

    #[test]
    fn a_snapshot_mirror_needs_no_update() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 3), &theme());
        assert!(!m.needs_update(ID));
    }

    #[test]
    fn stale_and_duplicate_frames_change_nothing() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 10), &theme());
        let old = encode(split_output(ID, 10, b"old").unwrap());
        assert!(!m.on_binary(&old, &theme()), "seq <= snapshot seq is stale");
        let fresh = encode(split_output(ID, 11, b"new").unwrap());
        assert!(m.on_binary(&fresh, &theme()));
        assert!(!m.on_binary(&fresh, &theme()), "duplicate");
        let t = text(&m.frame(ID).unwrap());
        assert!(t.contains("new") && !t.contains("old"));
    }

    #[test]
    fn output_before_the_snapshot_is_ignored() {
        let mut m = Mirrors::default();
        m.plan(&want());
        assert!(!m.on_binary(&encode(split_output(ID, 1, b"x").unwrap()), &theme()));
        assert!(!m.is_drawn(ID));
    }

    #[test]
    fn a_gap_waits_for_the_catch_up_snapshot() {
        let mut h = host();
        h.feed(b"one\r\n");
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 1), &theme());
        assert!(!m.on_binary(&encode(split_output(ID, 5, b"x").unwrap()), &theme()));
        assert!(m.plan(&want()).is_empty(), "no re-attach on a gap");
        assert!(m.is_drawn(ID), "the old picture stays while waiting");
        assert_eq!(m.last_seq(ID), None);
        assert!(!m.on_binary(&encode(split_output(ID, 6, b"y").unwrap()), &theme()), "stream ignored until the snapshot");
        h.feed(b"two\r\n");
        assert!(m.on_binary(&snapshot_msgs(&mut h, 9), &theme()));
        assert!(text(&m.frame(ID).unwrap()).contains("two"));
        assert!(m.on_binary(&encode(split_output(ID, 10, b"z").unwrap()), &theme()));
        assert_eq!(m.last_seq(ID), Some(10));
    }

    #[test]
    fn detached_mirrors_ignore_the_stream_and_resume_from_their_seq() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 3), &theme());
        assert_eq!(m.plan(&[]), vec![Op::Detach(ID.to_string())]);
        assert!(m.plan(&[]).is_empty());
        let straggler = encode(split_output(ID, 4, b"late").unwrap());
        assert!(!m.on_binary(&straggler, &theme()));
        assert_eq!(m.plan(&want()), vec![Op::Resume { id: ID.to_string(), last_seq: 3 }]);
        assert!(m.on_binary(&straggler, &theme()), "replay starts at last_seq + 1");
        assert!(text(&m.frame(ID).unwrap()).contains("late"));
    }

    #[test]
    fn a_dropped_link_keeps_the_pictures_and_hands_out_resume_points() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 3), &theme());
        let points = m.link_lost(&[ID.to_string()]);
        assert_eq!(points.get(ID), Some(&3));
        assert!(m.is_drawn(ID));
        m.link_up(&points);
        assert!(m.plan(&want()).is_empty(), "the hello resumed it");
        m.settle_hello(|_| false);
        assert_eq!(m.plan(&[(ID.to_string(), false)]), vec![Op::Attach(ID.to_string())], "Stopped: the Host skipped it");
    }

    #[test]
    fn a_resize_in_the_stream_reflows_the_mirror() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 1), &theme());
        let size = Size { cols: 60, rows: 8, cell_w: 8, cell_h: 16 };
        let msg = Envelope::new(ID, 2, Body::Resize(size)).encode().unwrap();
        assert!(m.on_binary(&[msg], &theme()));
        let f = m.frame(ID).unwrap();
        assert_eq!((f.cols, f.rows.len()), (60, 8));
    }

    #[test]
    fn frames_for_other_terminals_and_junk_are_ignored() {
        let mut m = Mirrors::default();
        m.plan(&want());
        let other = encode(split_output("someone-else", 1, b"x").unwrap());
        assert!(!m.on_binary(&other, &theme()));
        assert!(!m.on_binary(&[vec![0xff, 0, 1]], &theme()));
    }

    #[test]
    fn a_flood_of_output_matches_the_host() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.plan(&want());
        m.on_binary(&snapshot_msgs(&mut h, 1), &theme());
        let flood: Vec<u8> = (1..=20_000).flat_map(|i| format!("{i}\r\n").into_bytes()).collect();
        let msgs = encode(split_output(ID, 2, &flood).unwrap());
        assert!(m.on_binary(&msgs, &theme()));
        h.feed(&flood);
        h.invalidate();
        let want = text(&h.frame(false).unwrap());
        assert_eq!(text(&m.frame(ID).unwrap()), want);
    }

    fn mouse(action: jait_term::MouseAction, col: i32, row: i32) -> MouseInput {
        MouseInput { action, col, row, mods: jait_term::KeyMods::default() }
    }

    fn drag(m: &mut Mirrors, from: (i32, i32), to: (i32, i32)) -> Option<PointerTarget> {
        use jait_term::{MouseAction as A, MouseButton as B};
        let t = m.mouse(ID, mouse(A::Press(B::Left), from.0, from.1));
        m.mouse(ID, mouse(A::Move, to.0, to.1));
        m.mouse(ID, mouse(A::Release(B::Left), to.0, to.1));
        t
    }

    fn mirrored(h: &mut Emulator) -> Mirrors {
        let mut m = Mirrors::default();
        m.plan(&[(ID.to_string(), true)]);
        m.on_binary(&snapshot_msgs(h, 1), &theme());
        m.frame(ID);
        m
    }

    #[test]
    fn dragging_selects_on_the_mirror_and_copies_the_text() {
        let mut h = host();
        h.feed(b"one\r\ntwo\r\nthree\r\n");
        let mut m = mirrored(&mut h);
        assert_eq!(drag(&mut m, (1, 0), (3, 2)), Some(PointerTarget::Selection));
        assert_eq!(m.selection_text(ID).as_deref(), Some("ne\ntwo\nthre"));
        let f = m.frame(ID).unwrap();
        assert_eq!(f.rows[1].selected, Some((0, 39)), "the picture shows it");
        assert_eq!(m.autoscroll_wait(), None, "an idle mirror needs no timer");
        assert!(!m.tick_autoscroll());
    }

    #[test]
    fn a_selection_joins_soft_wraps_and_trims_blanks() {
        let mut h = host();
        // 50 characters in a 40-column grid wrap onto a second row.
        h.feed(format!("{}\r\n", "x".repeat(50)).as_bytes());
        let mut m = mirrored(&mut h);
        drag(&mut m, (0, 0), (39, 1));
        assert_eq!(m.selection_text(ID), Some("x".repeat(50)));
    }

    #[test]
    fn a_click_clears_the_mirror_selection() {
        use jait_term::{MouseAction as A, MouseButton as B};
        let mut h = host();
        h.feed(b"one\r\ntwo\r\n");
        let mut m = mirrored(&mut h);
        drag(&mut m, (0, 0), (2, 1));
        assert!(m.selection_text(ID).is_some());
        m.mouse(ID, mouse(A::Press(B::Left), 10, 0));
        m.mouse(ID, mouse(A::Release(B::Left), 10, 0));
        assert_eq!(m.selection_text(ID), None);
    }

    #[test]
    fn a_program_that_tracks_the_mouse_gets_it_not_the_selection() {
        let mut h = host();
        h.feed(b"hi\x1b[?1000h\x1b[?1006h");
        let mut m = mirrored(&mut h);
        assert_eq!(drag(&mut m, (0, 0), (2, 0)), Some(PointerTarget::Program));
        assert_eq!(m.selection_text(ID), None);
        // Shift takes it back for the selection.
        let mut shifted = mouse(jait_term::MouseAction::Press(jait_term::MouseButton::Left), 0, 0);
        shifted.mods.shift = true;
        assert_eq!(m.mouse(ID, shifted), Some(PointerTarget::Selection));
    }

    #[test]
    fn pointer_events_for_an_undrawn_mirror_are_not_taken() {
        let mut m = Mirrors::default();
        m.plan(&[(ID.to_string(), true)]);
        assert_eq!(m.mouse(ID, mouse(jait_term::MouseAction::Move, 0, 0)), None);
        assert_eq!(m.selection_text(ID), None);
    }

    #[test]
    fn links_are_found_on_the_mirror_frame() {
        let mut h = host();
        h.feed(b"see https://example.com/a now\r\n");
        h.feed(b"\x1b]8;;https://example.org/b\x1b\\click\x1b]8;;\x1b\\\r\n");
        let mut m = mirrored(&mut h);
        let f = m.frame(ID).unwrap();
        let plain = f.link_at(0, 8).expect("a web address in the text");
        assert_eq!((plain.url.as_str(), plain.explicit), ("https://example.com/a", false));
        let osc = f.link_at(1, 1).expect("an OSC 8 link survives the snapshot");
        assert_eq!((osc.url.as_str(), osc.explicit), ("https://example.org/b", true));
        assert!(f.link_at(0, 0).is_none());
    }
}
