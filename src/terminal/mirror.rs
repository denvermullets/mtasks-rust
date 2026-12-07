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

use std::collections::HashMap;
use std::sync::Arc;

use jait_proto::envelope::{Assembler, Body, Frame as Envelope, Progress, Size};
use jait_term::engine::emulator::{Emulator, SCROLLBACK_ROWS};
use jait_term::pointer::PointerTarget;
use jait_term::{Frame, MouseInput, TermTheme};

/// What one envelope frame asks of the Emulator.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do (stale, duplicate, or before the snapshot).
    Skip,
    /// Replace the Emulator with one built from this whole snapshot.
    Snapshot(Vec<u8>),
    Output(Vec<u8>),
    Resize(Size),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Broken {
    /// A seq was skipped: the picture can no longer be trusted. Re-attach.
    Gap { expected: u64, got: u64 },
    /// A snapshot part did not fit the one being assembled.
    Snapshot,
}

/// Seq bookkeeping for one Terminal's stream. Plain; no Emulator.
#[derive(Debug, Default)]
pub struct Follower {
    asm: Assembler,
    /// The seq the next Output/Resize must carry; `None` before any snapshot.
    next: Option<u64>,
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
            // The re-emit fallback (JRST-814) is not negotiated yet.
            Body::VtReemit { .. } => Ok(Step::Skip),
            Body::Output(_) | Body::Resize(_) => {
                let Some(next) = self.next else { return Ok(Step::Skip) };
                if frame.seq < next {
                    return Ok(Step::Skip);
                }
                if frame.seq > next {
                    return Err(Broken::Gap { expected: next, got: frame.seq });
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
}

impl Mirror {
    fn new() -> Mirror {
        Mirror { follower: Follower::default(), emu: None, dirty: false, frame: None, broken: false }
    }

    /// Fold in one envelope frame. True when the picture changed.
    fn push(&mut self, frame: &Envelope, theme: &TermTheme) -> bool {
        match self.follower.accept(frame) {
            Ok(Step::Skip) => false,
            Ok(Step::Snapshot(bytes)) => {
                match Emulator::from_snapshot(&bytes, SCROLLBACK_ROWS, theme, |_| {}, |_| {}) {
                    Ok(e) => {
                        self.emu = Some(e);
                        self.dirty = true;
                        true
                    }
                    Err(_) => {
                        self.broken = true;
                        false
                    }
                }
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
            e.invalidate();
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

// The reads below are the API later Host tickets (821-826, 832, 845) build on.
#[allow(dead_code)]
impl Mirrors {
    /// Which of `wanted` need an `Attach` call now: no mirror yet, or a broken
    /// one (dropped and started over). Each returned id gets a fresh mirror,
    /// so it is returned once until it breaks again.
    pub fn to_attach(&mut self, wanted: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for id in wanted {
            let stale = self.by_id.get(id).is_none_or(|m| m.broken);
            if stale {
                self.by_id.insert(id.clone(), Mirror::new());
                out.push(id.clone());
            }
        }
        out
    }

    /// Forget one mirror (JRST-821: the Terminal left the visible Panes).
    pub fn forget(&mut self, id: &str) {
        self.by_id.remove(id);
    }

    /// Forget every mirror (the connection is gone; attach again on reconnect).
    pub fn reset(&mut self) {
        self.by_id.clear();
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
            if let Some(m) = self.by_id.get_mut(&frame.terminal_id) {
                changed |= m.push(&frame, theme);
            }
        }
        changed
    }

    /// The latest picture of `id`; `None` until its snapshot has arrived.
    pub fn frame(&mut self, id: &str) -> Option<Arc<Frame>> {
        self.by_id.get_mut(id)?.frame()
    }

    /// Whether `id` has a snapshot-built Emulator to draw.
    pub fn is_drawn(&self, id: &str) -> bool {
        self.by_id.get(id).is_some_and(|m| m.emu.is_some())
    }

    /// The program in `id` asked for mouse reports (JRST-823). Pointer events
    /// go to the Host only then; otherwise they are the app's (selection).
    pub fn tracks_mouse(&self, id: &str) -> bool {
        self.by_id.get(id).and_then(|m| m.emu.as_ref()).is_some_and(|e| e.mouse_tracking())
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
    use jait_proto::envelope::{split_output, split_snapshot};

    const ID: &str = "0b0c2a4e-6f3a-4a52-9d44-2f6f0a1d7c10";

    fn theme() -> TermTheme {
        crate::terminal::active_term_theme()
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
    fn snapshot_then_output_draws_what_the_host_has() {
        let mut h = host();
        h.feed(b"hello\r\n");
        let mut m = Mirrors::default();
        assert_eq!(m.to_attach(&[ID.to_string()]), vec![ID.to_string()]);
        assert!(m.to_attach(&[ID.to_string()]).is_empty(), "attached once");
        assert!(m.on_binary(&snapshot_msgs(&mut h, 3), &theme()));
        assert!(m.is_drawn(ID));
        assert!(text(&m.frame(ID).unwrap()).contains("hello"));
        assert!(m.on_binary(&encode(split_output(ID, 4, b"world").unwrap()), &theme()));
        assert!(text(&m.frame(ID).unwrap()).contains("world"));
        assert_eq!(m.last_seq(ID), Some(4));
    }

    #[test]
    fn stale_and_duplicate_frames_change_nothing() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.to_attach(&[ID.to_string()]);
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
        m.to_attach(&[ID.to_string()]);
        assert!(!m.on_binary(&encode(split_output(ID, 1, b"x").unwrap()), &theme()));
        assert!(!m.is_drawn(ID));
    }

    #[test]
    fn a_gap_breaks_the_mirror_and_it_is_attached_again() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.to_attach(&[ID.to_string()]);
        m.on_binary(&snapshot_msgs(&mut h, 1), &theme());
        assert!(!m.on_binary(&encode(split_output(ID, 5, b"x").unwrap()), &theme()));
        assert_eq!(m.to_attach(&[ID.to_string()]), vec![ID.to_string()]);
        assert!(!m.is_drawn(ID), "fresh mirror waits for its snapshot");
    }

    #[test]
    fn a_resize_in_the_stream_reflows_the_mirror() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.to_attach(&[ID.to_string()]);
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
        m.to_attach(&[ID.to_string()]);
        let other = encode(split_output("someone-else", 1, b"x").unwrap());
        assert!(!m.on_binary(&other, &theme()));
        assert!(!m.on_binary(&[vec![0xff, 0, 1]], &theme()));
    }

    #[test]
    fn a_flood_of_output_matches_the_host() {
        let mut h = host();
        let mut m = Mirrors::default();
        m.to_attach(&[ID.to_string()]);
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
        m.to_attach(&[ID.to_string()]);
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
        m.to_attach(&[ID.to_string()]);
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
