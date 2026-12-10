//! The libghostty-vt work of one Terminal, with no PTY and no threads.
//!
//! An `Emulator` is fed the bytes a program wrote, and turns key, mouse, paste
//! and theme input into the bytes to send back. Everything it wants to say to
//! the program goes to the `reply` sink given at creation; every attention
//! signal (status report, notification, bell) to the `signal` sink. It holds
//! `!Send` libghostty state, so it lives on whichever one thread made it.
use crate::contrast::{min_contrast, CONTRAST_FLOOR};
use crate::pointer;
use super::snapshot::{self, Snapshot, SnapshotError};
use crate::types::*;
use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::render::{CellIterator, CursorVisualStyle, Dirty, RowIterator};
use libghostty_vt::screen::CellWide;
use libghostty_vt::selection::gesture::{
    Autoscroll, AutoscrollTickEvent, DragEvent, Geometry as SelectionGeometry, Gesture,
    PressEvent, ReleaseEvent,
};
use libghostty_vt::selection::FormatOptions;
use libghostty_vt::style::{PaletteIndex, RgbColor};
use libghostty_vt::terminal::{ColorScheme, Mode, ScrollViewport};
use libghostty_vt::terminal::{Point, PointCoordinate};
use libghostty_vt::{key, mouse, paste, RenderState, Terminal};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn rgb(c: RgbColor) -> Rgb {
    [c.r, c.g, c.b]
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn program_status(s: libghostty_vt::terminal::ProgramStatus<'_>) -> Option<Signal> {
    use libghostty_vt::terminal::{ProgramStatusKind as K, ProgramStatusState as S};
    let state = match s.state().ok()? {
        S::Idle => ProgramState::Idle,
        S::Working => ProgramState::Working,
        S::Done => ProgramState::Done,
        S::Error => ProgramState::Error,
        S::Clear => ProgramState::Clear,
        S::Blocked => ProgramState::Blocked(match s.kind() {
            Ok(K::Permission) => BlockKind::Permission,
            Ok(K::Question) => BlockKind::Question,
            Ok(K::Auth) => BlockKind::Auth,
            _ => BlockKind::Unspecified,
        }),
        _ => return None,
    };
    Some(Signal::Status { state, app: lossy(s.app()), title: lossy(s.title()), message: lossy(s.message()) })
}

fn map_key(k: TermKey) -> (key::Key, char) {
    use key::Key as K;
    let ch = |c: char| -> (K, char) {
        let lower = c.to_ascii_lowercase();
        let k = match lower {
            'a'..='z' => [
                K::A, K::B, K::C, K::D, K::E, K::F, K::G, K::H, K::I, K::J, K::K, K::L, K::M,
                K::N, K::O, K::P, K::Q, K::R, K::S, K::T, K::U, K::V, K::W, K::X, K::Y, K::Z,
            ][(lower as u8 - b'a') as usize],
            '0'..='9' => [
                K::Digit0, K::Digit1, K::Digit2, K::Digit3, K::Digit4, K::Digit5, K::Digit6,
                K::Digit7, K::Digit8, K::Digit9,
            ][(lower as u8 - b'0') as usize],
            '`' => K::Backquote,
            '\\' => K::Backslash,
            '[' => K::BracketLeft,
            ']' => K::BracketRight,
            ',' => K::Comma,
            '=' => K::Equal,
            '-' => K::Minus,
            '.' => K::Period,
            '\'' => K::Quote,
            ';' => K::Semicolon,
            '/' => K::Slash,
            _ => K::Unidentified,
        };
        (k, lower)
    };
    match k {
        TermKey::Char(c) => ch(c),
        TermKey::Space => (K::Space, ' '),
        TermKey::Enter => (K::Enter, '\0'),
        TermKey::Escape => (K::Escape, '\0'),
        TermKey::Backspace => (K::Backspace, '\0'),
        TermKey::Tab => (K::Tab, '\0'),
        TermKey::Delete => (K::Delete, '\0'),
        TermKey::Insert => (K::Insert, '\0'),
        TermKey::Home => (K::Home, '\0'),
        TermKey::End => (K::End, '\0'),
        TermKey::PageUp => (K::PageUp, '\0'),
        TermKey::PageDown => (K::PageDown, '\0'),
        TermKey::ArrowUp => (K::ArrowUp, '\0'),
        TermKey::ArrowDown => (K::ArrowDown, '\0'),
        TermKey::ArrowLeft => (K::ArrowLeft, '\0'),
        TermKey::ArrowRight => (K::ArrowRight, '\0'),
        TermKey::F(n) => (
            [K::F1, K::F2, K::F3, K::F4, K::F5, K::F6, K::F7, K::F8, K::F9, K::F10, K::F11, K::F12]
                .get((n as usize).wrapping_sub(1))
                .copied()
                .unwrap_or(K::Unidentified),
            '\0',
        ),
    }
}
/// How often a drag held outside the pane scrolls it by a row.
const AUTOSCROLL: Duration = Duration::from_millis(50);
/// Two presses this close in time (and space) count as a double click.
const REPEAT_CLICK: Duration = Duration::from_millis(500);

/// Mouse-driven selection, using the engine's selection gestures: a click clears,
/// a drag selects, a double click selects a word and a triple click a line. The
/// engine owns the selection; it follows the text as output scrolls.
struct Selector {
    gesture: Gesture<'static>,
    press: PressEvent<'static>,
    drag: DragEvent<'static>,
    release: ReleaseEvent<'static>,
    tick: AutoscrollTickEvent<'static>,
    start: Instant,
    active: bool,
    scroll: Autoscroll,
    /// Where the pointer last was, for the timed scroll.
    pos: (i32, i32),
    /// Cell the drag began on.
    anchor: (i32, i32),
    last_tick: Instant,
}

impl Selector {
    fn new() -> Self {
        Selector {
            gesture: Gesture::new().unwrap(),
            press: PressEvent::new().unwrap(),
            drag: DragEvent::new().unwrap(),
            release: ReleaseEvent::new().unwrap(),
            tick: AutoscrollTickEvent::new().unwrap(),
            start: Instant::now(),
            active: false,
            scroll: Autoscroll::None,
            pos: (0, 0),
            anchor: (0, 0),
            last_tick: Instant::now(),
        }
    }

    /// A drag is being held outside the pane, so the viewport needs timed scrolling.
    fn autoscrolling(&self) -> bool {
        self.active && self.scroll != Autoscroll::None
    }

    fn geometry(sz: (u16, u16, u32, u32)) -> SelectionGeometry {
        SelectionGeometry {
            columns: sz.0 as u32,
            cell_width: sz.2,
            padding_left: 0,
            screen_height: sz.1 as u32 * sz.3,
        }
    }

    fn coord(sz: (u16, u16, u32, u32), col: i32, row: i32) -> PointCoordinate {
        PointCoordinate {
            x: col.clamp(0, sz.0 as i32 - 1) as u16,
            y: row.clamp(0, sz.1 as i32 - 1) as u32,
        }
    }

    /// Surface position inside a cell, `frac` of the way across it; outside the
    /// pane for a drag that left it. The engine includes a cell in a selection only
    /// when the pointer is on the near side of its edge, so the start of a drag sits
    /// at the cell's left (frac 0.25) and an end past the start at its right (0.75).
    fn pixel(sz: (u16, u16, u32, u32), col: i32, row: i32, frac: f64) -> (f64, f64) {
        ((col as f64 + frac) * sz.2 as f64, (row as f64 + 0.5) * sz.3 as f64)
    }

    /// Which side of its cell the pointer should count as, given where the drag began.
    /// Still on the anchor cell it is where the press was, so a click whose pointer
    /// jitters within the cell selects nothing rather than that one cell.
    fn end_frac(&self, col: i32, row: i32) -> f64 {
        if (row, col) == (self.anchor.1, self.anchor.0) {
            0.25
        } else if (row, col) > (self.anchor.1, self.anchor.0) {
            0.75
        } else {
            0.25
        }
    }

    fn handle(&mut self, term: &Terminal<'static, 'static>, m: MouseInput, sz: (u16, u16, u32, u32)) {
        let frac = match m.action {
            MouseAction::Press(_) => 0.25,
            _ => self.end_frac(m.col, m.row),
        };
        let (px, py) = Self::pixel(sz, m.col, m.row, frac);
        let at = Point::Viewport(Self::coord(sz, m.col, m.row));
        match m.action {
            MouseAction::Press(MouseButton::Left) => {
                let Ok(r) = term.grid_ref(at) else { return };
                let _ = self.press.set_position(px, py);
                let _ = self.press.set_repeat_distance(sz.2 as f64);
                let _ = self.press.set_time(self.start.elapsed());
                let _ = self.press.set_repeat_interval(REPEAT_CLICK);
                // A plain click yields no selection, which also clears the old one.
                let sel = self.press.apply(&mut self.gesture, term, r).ok().flatten();
                let _ = term.set_selection(sel.as_ref());
                self.active = true;
                self.anchor = (m.col, m.row);
                self.scroll = Autoscroll::None;
            }
            MouseAction::Move if self.active => {
                self.pos = (m.col, m.row);
                let Ok(r) = term.grid_ref(at) else { return };
                let _ = self.drag.set_position(px, py);
                let sel = self.drag.apply(&mut self.gesture, term, r, Self::geometry(sz)).ok().flatten();
                if sel.is_some() {
                    let _ = term.set_selection(sel.as_ref());
                }
                self.scroll = self.gesture.autoscroll(term).unwrap_or(Autoscroll::None);
                self.last_tick = Instant::now();
            }
            MouseAction::Release(MouseButton::Left) if self.active => {
                let r = term.grid_ref(at).ok();
                let _ = self.release.apply(&mut self.gesture, term, r);
                self.active = false;
                self.scroll = Autoscroll::None;
            }
            _ => {}
        }
    }

    /// Scroll a row toward where the held drag is and extend the selection.
    fn autoscroll(&mut self, term: &mut Terminal<'static, 'static>, sz: (u16, u16, u32, u32)) {
        let pos = self.pos;
        let delta = match self.scroll {
            Autoscroll::Up => -1,
            Autoscroll::Down => 1,
            Autoscroll::None => return,
            _ => return,
        };
        term.scroll_viewport(ScrollViewport::Delta(delta));
        let (px, py) = Self::pixel(sz, pos.0, pos.1, self.end_frac(pos.0, pos.1));
        let _ = self.tick.set_position(px, py);
        let sel = self
            .tick
            .apply(&mut self.gesture, term, Self::coord(sz, pos.0, pos.1), Self::geometry(sz))
            .ok()
            .flatten();
        if sel.is_some() {
            let _ = term.set_selection(sel.as_ref());
        }
        self.last_tick = Instant::now();
    }
}

/// Encoder options from the terminal's current mouse modes and cell size.
fn sync_mouse(
    e: &mut mouse::Encoder<'_>,
    term: &Terminal<'_, '_>,
    size: (u16, u16, u32, u32),
    any_pressed: bool,
) {
    let (cols, rows, cw, ch) = size;
    e.set_options_from_terminal(term)
        .set_size(mouse::EncoderSize {
            screen_width: cols as u32 * cw,
            screen_height: rows as u32 * ch,
            cell_width: cw,
            cell_height: ch,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        })
        .set_any_button_pressed(any_pressed)
        .set_track_last_cell(true);
}

fn map_button(b: MouseButton) -> mouse::Button {
    match b {
        MouseButton::Left => mouse::Button::Left,
        MouseButton::Middle => mouse::Button::Middle,
        MouseButton::Right => mouse::Button::Right,
    }
}

fn map_mods(m: KeyMods) -> key::Mods {
    let mut out = key::Mods::empty();
    if m.shift {
        out |= key::Mods::SHIFT;
    }
    if m.alt {
        out |= key::Mods::ALT;
    }
    if m.ctrl {
        out |= key::Mods::CTRL;
    }
    if m.logo {
        out |= key::Mods::SUPER;
    }
    out
}

/// Always on; tests switch it off to time what the floor costs.
fn floor_enabled() -> bool {
    #[cfg(test)]
    {
        !FLOOR_OFF.load(Relaxed)
    }
    #[cfg(not(test))]
    {
        true
    }
}

#[cfg(test)]
static FLOOR_OFF: AtomicBool = AtomicBool::new(false);

fn apply_theme(term: &mut Terminal<'_, '_>, t: &TermTheme) {
    let c = |c: Rgb| RgbColor { r: c[0], g: c[1], b: c[2] };
    term.set_default_fg_color(Some(c(t.fg))).unwrap();
    term.set_default_bg_color(Some(c(t.bg))).unwrap();
    term.set_default_cursor_color(Some(c(t.cursor))).unwrap();
    let mut p = term.default_color_palette().unwrap();
    for (i, col) in t.ansi.iter().enumerate() {
        p.set(PaletteIndex(i as u8), c(*col));
    }
    term.set_default_color_palette(Some(p)).unwrap();
}

#[allow(clippy::too_many_arguments)]
/// The program is on the alternate screen, however it asked (modes 47, 1047, 1049).
fn alt_active(term: &Terminal<'static, 'static>) -> bool {
    term.mode(Mode::ALT_SCREEN_SAVE).unwrap_or(false)
        || term.mode(Mode::ALT_SCREEN).unwrap_or(false)
        || term.mode(Mode::ALT_SCREEN_LEGACY).unwrap_or(false)
}

fn build_frame(
    term: &Terminal<'static, 'static>,
    rs: &mut RenderState<'static>,
    row_it: &mut RowIterator<'static>,
    cell_it: &mut CellIterator<'static>,
    prev: &mut Vec<Arc<RowData>>,
    prev_cursor: &mut Option<CursorData>,
    force_full: bool,
    exited: bool,
    had_selection: &mut bool,
    selection_bg: Rgb,
) -> Option<Frame> {
    let snap = rs.update(term).ok()?;
    let dirty = snap.dirty().ok()?;
    // Rows are cached by pointer, so while a selection exists (and on the frame
    // after it goes) every row is rebuilt: the selection can change without the
    // rows underneath it being marked dirty.
    let has_selection = term.selection().ok().flatten().is_some();
    let selection_in_play = has_selection || std::mem::replace(had_selection, has_selection);
    let colors = snap.colors().ok()?;
    let cursor = if snap.cursor_visible().unwrap_or(false) {
        snap.cursor_viewport().ok().flatten().map(|c| CursorData {
            x: c.x,
            y: c.y,
            shape: match snap.cursor_visual_style() {
                Ok(CursorVisualStyle::Bar) => CursorShape::Bar,
                Ok(CursorVisualStyle::Underline) => CursorShape::Underline,
                _ => CursorShape::Block,
            },
            color: colors.cursor.map(rgb).unwrap_or(rgb(colors.foreground)),
        })
    } else {
        None
    };
    // A cursor that moved without changing any cell (Option+Left in a line
    // editor) leaves the render state clean; it still needs a frame.
    if dirty == Dirty::Clean && !force_full && !selection_in_play && cursor == *prev_cursor {
        return None;
    }
    *prev_cursor = cursor;
    let full = force_full || selection_in_play || dirty == Dirty::Full;
    let (cols, nrows) = (snap.cols().ok()?, snap.rows().ok()? as usize);

    let mut rows = Vec::with_capacity(nrows);
    let mut iter = row_it.update(&snap).ok()?;
    let mut y = 0usize;
    let mut floored: Option<(Rgb, Rgb, Rgb)> = None;
    let mut text = String::new();
    while let Some(row) = iter.next() {
        let clean = !full && !row.dirty().unwrap_or(true) && y < prev.len();
        if clean {
            rows.push(prev[y].clone());
        } else {
            let mut data = RowData {
                selected: row.selection().ok().flatten().map(|s| (s.start_x, s.end_x)),
                ..Default::default()
            };
            let raw_row = row.raw_row().ok();
            data.wrapped = raw_row.and_then(|r| r.is_wrapped().ok()).unwrap_or(false);
            // Only a row that says it has links is worth a lookup per cell.
            let row_has_links = raw_row.and_then(|r| r.has_hyperlink().ok()).unwrap_or(false);
            let mut cells = cell_it.update(row).ok()?;
            let mut col = 0u16;
            while let Some(cell) = cells.next() {
                let this = col;
                col += 1;
                let raw = cell.raw_cell().ok()?;
                let wide = raw.wide().unwrap_or(CellWide::Narrow);
                if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                    continue;
                }
                let width = if wide == CellWide::Wide { 2 } else { 1 };
                if row_has_links && raw.has_hyperlink().unwrap_or(false) {
                    let at = Point::Viewport(PointCoordinate { x: this, y: y as u32 });
                    let mut buf = [0u8; 2048];
                    let uri = term
                        .grid_ref(at)
                        .and_then(|g| g.hyperlink_uri(&mut buf))
                        .ok()
                        .and_then(|n| std::str::from_utf8(&buf[..n]).ok());
                    if let Some(uri) = uri.filter(|u| !u.is_empty()) {
                        match data.links.last_mut() {
                            Some(l) if l.uri == uri && l.col + l.len == this => l.len += width,
                            _ => data.links.push(LinkSpan { col: this, len: width, uri: uri.to_string() }),
                        }
                    }
                }
                let style = if raw.has_styling().unwrap_or(false) { cell.style().ok() } else { None };
                let mut fg = cell.fg_color().ok().flatten().map(rgb);
                let mut bg = cell.bg_color().ok().flatten().map(rgb);
                let (mut bold, mut italic, mut faint, mut underline, mut strike, mut invisible) =
                    (false, false, false, false, false, false);
                if let Some(s) = style {
                    bold = s.bold;
                    italic = s.italic;
                    faint = s.faint;
                    strike = s.strikethrough;
                    invisible = s.invisible;
                    underline = s.underline != libghostty_vt::style::Underline::None;
                    if s.inverse {
                        let (f, b) = (fg.unwrap_or(rgb(colors.foreground)), bg.unwrap_or(rgb(colors.background)));
                        fg = Some(b);
                        bg = Some(f);
                    }
                }
                if let Some(b) = bg {
                    match data.bgs.last_mut() {
                        Some(l) if l.color == b && l.col + l.len == this => l.len += width,
                        _ => data.bgs.push(BgRun { col: this, len: width, color: b }),
                    }
                }
                text.clear();
                let _ = cell.graphemes_utf8(&mut text);
                let mut fg = fg.unwrap_or(rgb(colors.foreground));
                let blank = text.is_empty() || invisible;
                if !blank && floor_enabled() {
                    // The contrast floor (JRST-393). Invisible text is blanked above and never floored.
                    let cell_bg = bg.unwrap_or(rgb(colors.background));
                    fg = match floored {
                        Some((f, b, out)) if f == fg && b == cell_bg => out,
                        _ => {
                            let out = min_contrast(fg, cell_bg, CONTRAST_FLOOR);
                            floored = Some((fg, cell_bg, out));
                            out
                        }
                    };
                }
                if blank && !underline && !strike {
                    // Plain blank: extends a same-style ASCII run only if more text follows; trimmed below.
                    if let Some(r) = data.runs.last_mut() {
                        if r.ascii && r.col + r.cells == this {
                            r.text.push(' ');
                            r.cells += 1;
                        }
                    }
                    continue;
                }
                let ascii = !text.is_empty() && text.is_ascii() || blank;
                let piece: &str = if blank { " " } else { &text };
                let same = |r: &Run| {
                    r.ascii
                        && ascii
                        && r.col + r.cells == this
                        && r.fg == fg
                        && r.bold == bold
                        && r.italic == italic
                        && r.faint == faint
                        && r.underline == underline
                        && r.strike == strike
                };
                match data.runs.last_mut() {
                    Some(r) if same(r) => {
                        r.text.push_str(piece);
                        r.cells += 1;
                    }
                    last => {
                        if let Some(r) = last {
                            let t = r.text.trim_end_matches(' ').len();
                            if !(r.underline || r.strike) {
                                r.cells -= (r.text.len() - t) as u16;
                                r.text.truncate(t);
                            }
                        }
                        data.runs.push(Run {
                            col: this,
                            text: piece.to_string(),
                            cells: width,
                            fg,
                            bold,
                            italic,
                            faint,
                            underline,
                            strike,
                            ascii,
                        });
                    }
                }
            }
            if let Some(r) = data.runs.last_mut() {
                let t = r.text.trim_end_matches(' ').len();
                if !(r.underline || r.strike) && r.ascii {
                    r.cells -= (r.text.len() - t) as u16;
                    r.text.truncate(t);
                }
            }
            rows.push(Arc::new(data));
        }
        let _ = row.set_dirty(false);
        y += 1;
    }
    let _ = snap.set_dirty(Dirty::Clean);
    *prev = rows.clone();
    Some(Frame {
        cols,
        rows,
        bg: rgb(colors.background),
        fg: rgb(colors.foreground),
        selection_bg,
        cursor,
        title: String::from_utf8_lossy(term.title().unwrap_or(b"")).into_owned(),
        scrollback: term.scrollback_rows().unwrap_or(0),
        exited,
        dead: false,
        tracking: term.is_mouse_tracking().unwrap_or(false),
        alt: alt_active(term),
    })
}

/// How much scrollback a Terminal keeps, in rows. The byte limit is raised so
/// the default (about 1,100 rows) doesn't cap it first.
pub const SCROLLBACK_ROWS: usize = 10_000;
const SCROLLBACK_BYTES: usize = 64 * 1024 * 1024;

/// One Terminal's screen: libghostty-vt state plus everything derived from it
/// (the frame cache, the selection gesture, key and mouse encoders).
pub struct Emulator {
    term: Terminal<'static, 'static>,
    reply: Rc<dyn Fn(Vec<u8>)>,
    /// (cols, rows, cell width, cell height), shared with the size-report callback.
    size: Arc<Mutex<(u16, u16, u32, u32)>>,
    /// Shared with the colour-scheme report callback.
    light: Arc<AtomicBool>,
    rs: RenderState<'static>,
    row_it: RowIterator<'static>,
    cell_it: CellIterator<'static>,
    key_enc: key::Encoder<'static>,
    key_ev: key::Event<'static>,
    mouse_enc: mouse::Encoder<'static>,
    mouse_ev: mouse::Event<'static>,
    held: Option<MouseButton>,
    grab: Option<pointer::PointerTarget>,
    wheel_acc: pointer::WheelAccum,
    selector: Selector,
    published_modes: (bool, bool),
    had_selection: bool,
    sel_bg: Rgb,
    prev: Vec<Arc<RowData>>,
    prev_cursor: Option<CursorData>,
    force_full: bool,
}

impl Emulator {
    /// A blank screen of `cols` x `rows` with `scrollback_rows` of history.
    /// `reply` gets every byte string the program should receive (answers to its
    /// queries, encoded keys, mouse and paste); `signal` gets each attention
    /// signal it raises. Both are called on the thread that drives the Emulator.
    pub fn new(
        cols: u16,
        rows: u16,
        scrollback_rows: usize,
        theme: &TermTheme,
        reply: impl Fn(Vec<u8>) + 'static,
        signal: impl Fn(Signal) + 'static,
    ) -> Emulator {
        let mut term: Terminal<'static, 'static> = Terminal::new(cols, rows).unwrap();
        term.set_scrollback_max_lines(Some(scrollback_rows)).unwrap();
        term.set_scrollback_max_bytes(Some(SCROLLBACK_BYTES)).unwrap();
        // Continuation tracking on, so a snapshot can be taken mid escape sequence (ADR 0009).
        term.set_continuation_max_bytes(snapshot::CONTINUATION_MAX_BYTES).unwrap();
        Self::wrap(term, theme, reply, signal)
    }

    /// An Emulator rebuilt from a snapshot (`Emulator::snapshot` on the Host). It has the
    /// source's size, both screens, cursor, modes, history and any unfinished escape
    /// sequence, so it can keep taking the same bytes and resizes. `scrollback_rows` is
    /// this side's own limit (history is trimmed by whole pages, ADR 0009). `snapshot` is
    /// the whole stream, ready prefix plus history; a truncated or corrupt one is an error.
    pub fn from_snapshot(
        snapshot: &[u8],
        scrollback_rows: usize,
        theme: &TermTheme,
        reply: impl Fn(Vec<u8>) + 'static,
        signal: impl Fn(Signal) + 'static,
    ) -> Result<Emulator, SnapshotError> {
        let mut term = snapshot::decode(snapshot)?;
        term.set_scrollback_max_lines(Some(scrollback_rows)).map_err(|e| SnapshotError::Malformed(e.to_string()))?;
        term.set_scrollback_max_bytes(Some(SCROLLBACK_BYTES)).map_err(|e| SnapshotError::Malformed(e.to_string()))?;
        Ok(Self::wrap(term, theme, reply, signal))
    }

    /// Like [`Emulator::from_snapshot`] but from the prefix through READY only: the
    /// screens, cursor and modes, without the older history, so a client can draw
    /// before the history pages arrive. Build the full one with `from_snapshot` later.
    pub fn from_snapshot_ready(
        prefix: &[u8],
        scrollback_rows: usize,
        theme: &TermTheme,
        reply: impl Fn(Vec<u8>) + 'static,
        signal: impl Fn(Signal) + 'static,
    ) -> Result<Emulator, SnapshotError> {
        let mut term = snapshot::decode_ready(prefix)?;
        term.set_scrollback_max_lines(Some(scrollback_rows)).map_err(|e| SnapshotError::Malformed(e.to_string()))?;
        term.set_scrollback_max_bytes(Some(SCROLLBACK_BYTES)).map_err(|e| SnapshotError::Malformed(e.to_string()))?;
        Ok(Self::wrap(term, theme, reply, signal))
    }

    fn wrap(
        mut term: Terminal<'static, 'static>,
        theme: &TermTheme,
        reply: impl Fn(Vec<u8>) + 'static,
        signal: impl Fn(Signal) + 'static,
    ) -> Emulator {
        let reply: Rc<dyn Fn(Vec<u8>)> = Rc::new(reply);
        let signal: Rc<dyn Fn(Signal)> = Rc::new(signal);
        let (cols, rows) = (term.cols().unwrap_or(80), term.rows().unwrap_or(24));
        let size = Arc::new(Mutex::new((cols, rows, 8u32, 16u32)));
        let light = Arc::new(AtomicBool::new(theme.light));
        term.set_terminfo_name("xterm-256color").unwrap();
        let w = reply.clone();
        term.on_pty_write(move |_t, d| w(d.to_vec())).unwrap();
        let s = size.clone();
        term.on_size(move |_t| {
            let (columns, rows, cell_width, cell_height) = *s.lock().unwrap();
            Some(libghostty_vt::terminal::SizeReportSize { rows, columns, cell_width, cell_height })
        })
        .unwrap();
        term.on_device_attributes(|_t| {
            use libghostty_vt::terminal::*;
            Some(DeviceAttributes {
                primary: PrimaryDeviceAttributes::new(
                    ConformanceLevel::VT220,
                    &[
                        DeviceAttributeFeature::COLUMNS_132,
                        DeviceAttributeFeature::SELECTIVE_ERASE,
                        DeviceAttributeFeature::ANSI_COLOR,
                    ],
                ),
                secondary: SecondaryDeviceAttributes {
                    device_type: DeviceType::VT220,
                    firmware_version: 1,
                    rom_cartridge: 0,
                },
                tertiary: Default::default(),
            })
        })
        .unwrap();
        term.on_xtversion(|_t| Some("jait")).unwrap();
        // `CSI ?996n`: answered from the current theme, which `set_theme` updates.
        let l = light.clone();
        term.on_color_scheme(move |_t| {
            Some(if l.load(Relaxed) { ColorScheme::Light } else { ColorScheme::Dark })
        })
        .unwrap();
        // Attention. Setting the OSC 7501 handler also answers a program's
        // `OSC 7501 ; ?` probe (through `on_pty_write`), which is how Claude
        // Code learns it can report "blocked on a permission prompt".
        let sg = signal.clone();
        term.on_program_status(move |_t, s| {
            if let Some(sig) = program_status(s) {
                sg(sig);
            }
        })
        .unwrap();
        let sg = signal.clone();
        term.on_desktop_notification(move |_t, n| {
            sg(Signal::Notification { title: lossy(n.title()), body: lossy(n.body()) });
        })
        .unwrap();
        let sg = signal;
        term.on_bell(move |_t| sg(Signal::Bell)).unwrap();
        apply_theme(&mut term, theme);

        Emulator {
            term,
            reply,
            size,
            light,
            rs: RenderState::new().unwrap(),
            row_it: RowIterator::new().unwrap(),
            cell_it: CellIterator::new().unwrap(),
            key_enc: key::Encoder::new().unwrap(),
            key_ev: key::Event::new().unwrap(),
            mouse_enc: mouse::Encoder::new().unwrap(),
            mouse_ev: mouse::Event::new().unwrap(),
            held: None,
            grab: None,
            wheel_acc: pointer::WheelAccum::default(),
            selector: Selector::new(),
            published_modes: (false, false),
            had_selection: false,
            sel_bg: theme.selection,
            prev: vec![],
            prev_cursor: None,
            force_full: true,
        }
    }

    /// Parse bytes the program wrote.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.term.vt_write(bytes);
    }

    /// The grid size and cell size in pixels: (cols, rows, cell_w, cell_h).
    pub fn size(&self) -> (u16, u16, u32, u32) {
        *self.size.lock().unwrap()
    }

    /// Encode this Terminal as a snapshot: screens first, READY, then history (ADR 0009).
    pub fn snapshot(&mut self) -> Result<Snapshot, SnapshotError> {
        snapshot::encode(&mut self.term)
    }

    /// Resize the grid; the cell size is in pixels (rounded). Returns the
    /// rounded cell size, for a PTY that wants pixel dimensions. The next frame
    /// is a full one.
    pub fn resize(&mut self, cols: u16, rows: u16, cell_w: f32, cell_h: f32) -> (u32, u32) {
        let (pw, ph) = (cell_w.round() as u32, cell_h.round() as u32);
        let _ = self.term.resize(cols, rows, pw, ph);
        *self.size.lock().unwrap() = (cols, rows, pw, ph);
        self.force_full = true;
        (pw, ph)
    }

    /// Change the theme. A program that asked for scheme reports (mode 2031) is told.
    pub fn set_theme(&mut self, t: &TermTheme) {
        apply_theme(&mut self.term, t);
        self.sel_bg = t.selection;
        self.light.store(t.light, Relaxed);
        if self.term.mode(Mode::COLOR_SCHEME_REPORT).unwrap_or(false) {
            let scheme = if t.light { ColorScheme::Light } else { ColorScheme::Dark };
            let mut buf = [0u8; 16];
            if let Ok(n) = scheme.encode_report(&mut buf) {
                (self.reply)(buf[..n].to_vec());
            }
        }
        self.force_full = true;
    }

    /// Make the next frame a full rebuild (the screen changed in a way the
    /// render state can't see, such as the program exiting).
    pub fn invalidate(&mut self) {
        self.force_full = true;
    }

    /// The next frame, or `None` if nothing visible changed since the last one.
    /// `exited` is stamped on it. A program turning mouse tracking or the
    /// alternate screen on or off changes no cell, so that is checked here too.
    pub fn frame(&mut self, exited: bool) -> Option<Frame> {
        let modes = (self.mouse_tracking(), self.alt_screen());
        if modes != self.published_modes {
            self.published_modes = modes;
            self.force_full = true;
        }
        let frame = build_frame(
            &self.term,
            &mut self.rs,
            &mut self.row_it,
            &mut self.cell_it,
            &mut self.prev,
            &mut self.prev_cursor,
            self.force_full,
            exited,
            &mut self.had_selection,
            self.sel_bg,
        );
        self.force_full = false;
        frame
    }

    /// Rows of history above the active screen.
    pub fn history_rows(&self) -> usize {
        self.term.scrollback_rows().unwrap_or(0)
    }

    /// A full frame with the viewport's first row at absolute row `top` (0 is the
    /// oldest history row; clamped so the viewport stays full). The viewport stays
    /// there: call `follow_bottom` when done.
    pub fn frame_at(&mut self, top: usize) -> Option<Frame> {
        let top = top.min(self.history_rows());
        self.term.scroll_viewport(ScrollViewport::Row(top));
        self.force_full = true;
        self.frame(false)
    }

    /// Put the viewport back on the active screen; the next frame is a full one.
    pub fn follow_bottom(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
        self.force_full = true;
    }

    /// The window title the program set.
    #[allow(dead_code)]
    pub fn title(&self) -> String {
        String::from_utf8_lossy(self.term.title().unwrap_or(b"")).into_owned()
    }

    /// The program asked to receive mouse events.
    pub fn mouse_tracking(&self) -> bool {
        self.term.is_mouse_tracking().unwrap_or(false)
    }

    /// The program is on the alternate screen.
    pub fn alt_screen(&self) -> bool {
        alt_active(&self.term)
    }

    /// The selected text, trimmed and unwrapped; `None` when nothing is selected.
    pub fn selection_text(&self) -> Option<String> {
        let options = FormatOptions::new().with_emit_format(Format::Plain).with_unwrap(true).with_trim(true);
        self.term
            .format_selection_alloc(None, options)
            .ok()
            .flatten()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .filter(|s| !s.is_empty())
    }

    /// The active screen as VT bytes (libghostty's Formatter in VT mode): text, styles,
    /// colours, links, cursor, modes, tab stops and scrolling region. Feeding them to a
    /// fresh Emulator of the same size reproduces the active screen. Loses the inactive
    /// screen and soft-wraps (ADR 0009). Empty on a formatter error.
    pub fn vt_reemit(&self) -> Vec<u8> {
        let opts = FormatterOptions::new()
            .with_format(Format::Vt)
            .with_unwrap(false)
            .with_trim(false)
            .with_palette(true)
            .with_modes(true)
            .with_scrolling_region(true)
            .with_tabstops(true)
            .with_pwd(true)
            .with_keyboard(true)
            .with_cursor(true)
            .with_style(true)
            .with_hyperlink(true)
            .with_protection(true)
            .with_kitty_keyboard(true)
            .with_charsets(true);
        let Ok(mut f) = Formatter::new(&self.term, opts) else { return Vec::new() };
        f.format_alloc(None).map(|b| b.to_vec()).unwrap_or_default()
    }

    /// A key press. Scrolls to the bottom and sends the encoded key to `reply`.
    pub fn key(&mut self, k: &KeyInput) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
        let (code, unshifted) = map_key(k.key);
        let mods = map_mods(k.mods);
        self.key_ev
            .set_action(key::Action::Press)
            .set_key(code)
            .set_mods(mods)
            .set_consumed_mods(if unshifted != '\0' && mods.contains(key::Mods::SHIFT) {
                key::Mods::SHIFT
            } else {
                key::Mods::empty()
            })
            .set_unshifted_codepoint(unshifted)
            .set_utf8(k.text.clone());
        self.key_enc.set_options_from_terminal(&self.term);
        self.key_enc.set_macos_option_as_alt(if k.option_as_alt {
            key::OptionAsAlt::True
        } else {
            key::OptionAsAlt::False
        });
        let mut out = Vec::with_capacity(32);
        if self.key_enc.encode_to_vec(&self.key_ev, &mut out).is_ok() && !out.is_empty() {
            (self.reply)(out);
        }
    }

    /// Pasted text, bracketed if the program asked. Scrolls to the bottom.
    pub fn paste(&mut self, s: String) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
        let bracketed = self.term.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
        if s.is_empty() && !bracketed {
            return;
        }
        let mut data = s.into_bytes();
        let mut buf = vec![0u8; data.len() * 2 + 32];
        if let Ok(n) = paste::encode(&mut data, bracketed, &mut buf) {
            buf.truncate(n);
            (self.reply)(buf);
        }
    }

    /// A mouse event: reported to the program if it tracks the mouse (and Shift
    /// isn't held), otherwise it drives the selection.
    /// Who a pointer event is for: the program (it tracks the mouse) or the
    /// local selection. A gesture belongs to whoever it started with, even if
    /// Shift changes.
    pub fn mouse_target(&self, m: &MouseInput) -> pointer::PointerTarget {
        match (m.action, self.grab) {
            (MouseAction::Press(_), _) | (_, None) => pointer::route(self.mouse_tracking(), m.mods.shift),
            (_, Some(t)) => t,
        }
    }

    pub fn mouse(&mut self, m: MouseInput) {
        let target = self.mouse_target(&m);
        self.grab = match m.action {
            MouseAction::Press(_) => Some(target),
            MouseAction::Release(_) => None,
            MouseAction::Move => self.grab,
        };
        let sz = *self.size.lock().unwrap();
        if target == pointer::PointerTarget::Program {
            let (action, button) = match m.action {
                MouseAction::Press(b) => {
                    self.held = Some(b);
                    (mouse::Action::Press, Some(b))
                }
                MouseAction::Release(b) => {
                    self.held = None;
                    (mouse::Action::Release, Some(b))
                }
                MouseAction::Move => (mouse::Action::Motion, self.held),
            };
            // Report the middle of the cell, clamped to the grid.
            let col = m.col.clamp(0, sz.0 as i32 - 1) as f32;
            let row = m.row.clamp(0, sz.1 as i32 - 1) as f32;
            self.mouse_ev
                .set_action(action)
                .set_button(button.map(map_button))
                .set_mods(map_mods(m.mods))
                .set_position(mouse::Position { x: (col + 0.5) * sz.2 as f32, y: (row + 0.5) * sz.3 as f32 });
            sync_mouse(&mut self.mouse_enc, &self.term, sz, self.held.is_some());
            let mut out = Vec::new();
            if self.mouse_enc.encode_to_vec(&self.mouse_ev, &mut out).is_ok() && !out.is_empty() {
                (self.reply)(out);
            }
        } else {
            self.selector.handle(&self.term, m, sz);
        }
    }

    /// A scroll-wheel event: to the program's mouse reporting, to arrow keys on
    /// an alternate screen, or to the scrollback.
    pub fn wheel(&mut self, w: WheelInput) {
        let n = self.wheel_acc.push(w.rows);
        if n == 0 {
            return;
        }
        let tracking = self.mouse_tracking();
        let alt = self.alt_screen();
        match pointer::wheel_target(tracking, alt) {
            pointer::WheelTarget::Program => {
                let sz = *self.size.lock().unwrap();
                sync_mouse(&mut self.mouse_enc, &self.term, sz, false);
                let col = w.col.clamp(0, sz.0 as i32 - 1) as f32;
                let row = w.row.clamp(0, sz.1 as i32 - 1) as f32;
                let button = if n > 0 { mouse::Button::Four } else { mouse::Button::Five };
                self.mouse_ev.set_button(Some(button)).set_mods(map_mods(w.mods)).set_position(
                    mouse::Position { x: (col + 0.5) * sz.2 as f32, y: (row + 0.5) * sz.3 as f32 },
                );
                let mut out = Vec::new();
                for _ in 0..n.unsigned_abs() {
                    self.mouse_ev.set_action(mouse::Action::Press);
                    let _ = self.mouse_enc.encode_to_vec(&self.mouse_ev, &mut out);
                    self.mouse_ev.set_action(mouse::Action::Release);
                    let _ = self.mouse_enc.encode_to_vec(&self.mouse_ev, &mut out);
                }
                if !out.is_empty() {
                    (self.reply)(out);
                }
            }
            pointer::WheelTarget::Arrows => {
                let app = self.term.mode(Mode::DECCKM).unwrap_or(false);
                let seq: &[u8] = match (n > 0, app) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1b[A",
                    (false, true) => b"\x1bOB",
                    (false, false) => b"\x1b[B",
                };
                (self.reply)(seq.repeat(n.unsigned_abs() as usize));
            }
            pointer::WheelTarget::Scrollback => {
                self.term.scroll_viewport(ScrollViewport::Delta(-(n as isize)));
            }
        }
    }

    /// How long until a drag held outside the pane next needs to scroll it;
    /// `None` when no drag is held there.
    pub fn autoscroll_wait(&self) -> Option<Duration> {
        self.selector.autoscrolling().then(|| AUTOSCROLL.saturating_sub(self.selector.last_tick.elapsed()))
    }

    /// Scroll a held drag by a row if one is due. Returns whether it did.
    pub fn tick_autoscroll(&mut self) -> bool {
        if self.selector.autoscrolling() && self.selector.last_tick.elapsed() >= AUTOSCROLL {
            let sz = *self.size.lock().unwrap();
            self.selector.autoscroll(&mut self.term, sz);
            true
        } else {
            false
        }
    }

    /// Test hook: show the top of the scrollback.
    #[doc(hidden)]
    pub fn scroll_top(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Top);
    }
}

#[cfg(test)]
mod cost {
    use super::*;

    /// Time a full frame build of a 200x40 screen, floor off then on. Run with
    /// `cargo test --release floor_cost -- --ignored --nocapture`.
    fn timed(label: &str, fill: &dyn Fn(usize, usize) -> String) {
        let mut term: Terminal<'static, 'static> = Terminal::new(200, 40).unwrap();
        let mut out = String::new();
        for y in 0..40 {
            for x in 0..200 {
                out.push_str(&fill(x, y));
            }
            out.push_str("\x1b[0m\r\n");
        }
        term.vt_write(out.as_bytes());
        let mut rs = RenderState::new().unwrap();
        let mut row_it = RowIterator::new().unwrap();
        let mut cell_it = CellIterator::new().unwrap();
        for off in [true, false, true, false] {
            FLOOR_OFF.store(off, Relaxed);
            let mut prev = vec![];
            let n = 200;
            let t0 = Instant::now();
            for _ in 0..n {
                build_frame(&term, &mut rs, &mut row_it, &mut cell_it, &mut prev, &mut None, true, false, &mut false, [0; 3])
                    .unwrap();
            }
            let per = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            println!("{label:28} floor {:3}: {per:8.1} us per full frame", if off { "off" } else { "on" });
        }
        FLOOR_OFF.store(false, Relaxed);
    }

    #[test]
    #[ignore]
    fn floor_cost() {
        timed("plain text (default colours)", &|x, _| format!("{}", (b'a' + (x % 26) as u8) as char));
        timed("ansi colour every 8 cells", &|x, y| {
            let c = 31 + ((x / 8 + y) % 7);
            format!("\x1b[{c}m{}", (b'a' + (x % 26) as u8) as char)
        });
        timed("truecolor, every cell differs", &|x, y| {
            format!("\x1b[38;2;{};{};{}m{}", (x * 7) % 256, (y * 11) % 256, (x * y) % 256, 'x')
        });
        timed("truecolor fg+bg, all differ", &|x, y| {
            format!("\x1b[38;2;{};{};{};48;2;{};{};{}mx", (x * 7) % 256, (y * 11) % 256, (x * y) % 256, (x * 3) % 256, (y * 5) % 256, (x + y) % 256)
        });
    }
}

/// An Emulator needs no PTY: these tests feed it recorded bytes directly.
#[cfg(test)]
mod bytes_only {
    use super::*;
    use std::cell::RefCell;

    fn theme() -> TermTheme {
        TermTheme { fg: [200; 3], bg: [20; 3], cursor: [200; 3], selection: [60; 3], light: false, ansi: [[128; 3]; 16] }
    }

    fn emulator(replies: Rc<RefCell<Vec<Vec<u8>>>>) -> Emulator {
        Emulator::new(40, 6, 100, &theme(), move |b| replies.borrow_mut().push(b), |_| {})
    }

    #[test]
    fn fed_bytes_show_in_the_frame() {
        let mut emu = emulator(Rc::default());
        emu.feed(b"$ echo hi\r\nhi\r\n$ ");
        let frame = emu.frame(false).expect("a first frame");
        let lines = frame.lines();
        assert_eq!(&lines[..3], ["$ echo hi", "hi", "$"]);
        assert!(!frame.alt && !frame.exited);
    }

    #[test]
    fn recorded_prompt_then_vim_style_alt_screen_switch() {
        let mut emu = emulator(Rc::default());
        emu.feed(b"$ vim notes\r\n");
        // Enter the alt screen, clear it, draw a status line, like vim does.
        emu.feed(b"\x1b[?1049h\x1b[2J\x1b[H~\r\n~\x1b[6;1H-- INSERT --");
        let f = emu.frame(false).unwrap();
        assert!(f.alt, "alt screen is reported");
        let lines = f.lines();
        assert_eq!(lines[0], "~");
        assert_eq!(lines[5], "-- INSERT --");
        assert!(!lines.iter().any(|l| l.contains("$ vim")), "primary screen is hidden");
        // Leaving restores the prompt.
        emu.feed(b"\x1b[?1049l");
        let f = emu.frame(false).unwrap();
        assert!(!f.alt);
        assert_eq!(f.lines()[0], "$ vim notes");
    }

    fn history_emulator() -> Emulator {
        let mut emu = Emulator::new(80, 24, 10_000, &theme(), |_| {}, |_| {});
        for i in 0..10_000 {
            emu.feed(format!("line {i}\r\n").as_bytes());
        }
        emu
    }

    #[test]
    fn snapshot_with_10k_lines_is_in_range_and_screen_part_is_small() {
        let mut emu = history_emulator();
        let s = emu.snapshot().unwrap();
        assert_eq!(s.format, 1);
        assert_eq!(&s.bytes[..8], b"GHOSTSNP");
        println!("total {} ready {}", s.bytes.len(), s.ready_offset);
        assert!(s.ready_offset < 10 * 1024, "screen part {} B", s.ready_offset);
        assert!(s.bytes.len() > s.ready_offset);
        assert!((80 * 1024..=180 * 1024).contains(&s.bytes.len()), "total {} B", s.bytes.len());
    }

    #[test]
    fn snapshot_can_be_taken_in_the_middle_of_an_escape_sequence() {
        let mut emu = emulator(Rc::default());
        emu.feed(b"abc\x1b[31");
        let s = emu.snapshot().expect("continuation tracking is on");
        assert!(s.ready_offset <= s.bytes.len());
    }

    #[test]
    fn alt_screen_covers_modes_47_1047_and_1049() {
        for (on, off) in [("47", "47"), ("1047", "1047"), ("1049", "1049")] {
            let mut emu = emulator(Rc::default());
            assert!(!emu.alt_screen());
            emu.feed(format!("\x1b[?{on}h").as_bytes());
            assert!(emu.alt_screen(), "mode {on}");
            emu.feed(format!("\x1b[?{off}l").as_bytes());
            assert!(!emu.alt_screen(), "mode {off} off");
        }
    }

    #[test]
    fn alt_screen_state_is_in_the_part_before_ready() {
        let mut emu = emulator(Rc::default());
        emu.feed(b"$ vim\r\n\x1b[?1049h\x1b[2J\x1b[H~");
        let s = emu.snapshot().unwrap();
        let t = &s.bytes[..s.ready_offset];
        let c = libghostty_vt::snapshot::Decoder::new_buf(t).unwrap().ready().unwrap();
        assert!(c.terminal().mode(Mode::ALT_SCREEN_SAVE).unwrap());
    }

    #[test]
    fn a_program_query_is_answered_through_the_reply_sink() {
        let replies = Rc::new(RefCell::new(Vec::new()));
        let mut emu = emulator(replies.clone());
        emu.feed(b"\x1b[5n"); // device status report: "are you ok?"
        assert_eq!(replies.borrow().concat(), b"\x1b[0n");
    }
}


/// Snapshot decode (JRST-780): a decoded Emulator must match its source, then keep matching
/// as both are fed the same bytes and resizes.
#[cfg(test)]
mod snapshot_equality {
    use super::*;

    fn theme() -> TermTheme {
        TermTheme { fg: [200; 3], bg: [20; 3], cursor: [200; 3], selection: [60; 3], light: false, ansi: [[128; 3]; 16] }
    }

    fn source(cols: u16, rows: u16, scrollback: usize) -> Emulator {
        Emulator::new(cols, rows, scrollback, &theme(), |_| {}, |_| {})
    }

    fn mirror(src: &mut Emulator, scrollback: usize) -> Emulator {
        let s = src.snapshot().expect("encode");
        assert_eq!(s.format, 1);
        Emulator::from_snapshot(&s.bytes, scrollback, &theme(), |_| {}, |_| {}).expect("decode")
    }

    /// Everything public that describes the visible screen: cells and styles, cursor, modes.
    fn view(e: &mut Emulator) -> String {
        e.invalidate();
        let f = e.frame(false).expect("frame");
        format!("{:?}|{:?}|{}|{}|{}", f.rows, f.cursor, f.cols, f.alt, f.tracking)
    }

    fn text(e: &mut Emulator) -> Vec<String> {
        e.invalidate();
        e.frame(false).unwrap().lines()
    }

    /// The screen, then each page of history going up from the bottom, `pages` pages.
    fn history(e: &mut Emulator, pages: usize) -> Vec<Vec<String>> {
        let rows = e.term.rows().unwrap() as isize;
        e.term.scroll_viewport(ScrollViewport::Bottom);
        let mut out = vec![text(e)];
        for _ in 0..pages {
            e.term.scroll_viewport(ScrollViewport::Delta(-rows));
            out.push(text(e));
        }
        e.term.scroll_viewport(ScrollViewport::Bottom);
        out
    }

    fn same(a: &mut Emulator, b: &mut Emulator, what: &str) {
        assert_eq!(view(a), view(b), "{what}: screen, cursor or modes differ");
    }

    fn feed_both(a: &mut Emulator, b: &mut Emulator, bytes: &[u8], what: &str) {
        a.feed(bytes);
        b.feed(bytes);
        same(a, b, what);
    }

    #[test]
    fn a_plain_screen_matches_including_cursor_and_style() {
        let mut a = source(40, 8, 100);
        a.feed(b"$ ls\r\n\x1b[1;31mred bold\x1b[0m plain\r\n\x1b[4munder\x1b[0m\r\n$ \x1b[5 q");
        let mut b = mirror(&mut a, 100);
        same(&mut a, &mut b, "after decode");
        assert!(text(&mut b).iter().any(|l| l.contains("red bold")));
    }

    #[test]
    fn modes_match_and_keep_matching() {
        let mut a = source(40, 8, 100);
        a.feed(b"x\x1b[?1000h\x1b[?1006h\x1b[?25l\x1b[?2004h\x1b[?1h");
        let mut b = mirror(&mut a, 100);
        assert_eq!(a.mouse_tracking(), b.mouse_tracking());
        assert!(b.mouse_tracking());
        same(&mut a, &mut b, "after decode");
        for m in [Mode::BRACKETED_PASTE, Mode::DECCKM] {
            assert_eq!(a.term.mode(m).unwrap(), b.term.mode(m).unwrap());
            assert!(b.term.mode(m).unwrap());
        }
        feed_both(&mut a, &mut b, b"\x1b[?25h\x1b[?1000l\x1b[?2004l\x1b[?1l more", "modes off");
        assert!(!b.mouse_tracking());
    }

    #[test]
    fn mid_vim_alt_screen_with_the_inactive_primary_screen() {
        let mut a = source(40, 8, 100);
        a.feed(b"$ vim notes\r\nprimary line\r\n");
        a.feed(b"\x1b[?1049h\x1b[2J\x1b[H~\r\n~\x1b[8;1H-- INSERT --\x1b[2;3H");
        let mut b = mirror(&mut a, 100);
        assert!(b.alt_screen());
        same(&mut a, &mut b, "alt screen");
        feed_both(&mut a, &mut b, b"\x1b[3;1Hhello", "edit on alt");
        // Leave: the primary screen the snapshot carried must come back intact.
        feed_both(&mut a, &mut b, b"\x1b[?1049l", "leave alt");
        assert!(!b.alt_screen());
        assert_eq!(text(&mut b)[0], "$ vim notes");
        assert_eq!(text(&mut b)[1], "primary line");
    }

    #[test]
    fn mid_escape_sequence_then_the_rest_arrives() {
        let cases: [(&[u8], &[u8]); 4] = [
            (b"abc\x1b[3", b"1mred\x1b[0m"),
            (b"abc\x1b[38;2;10;20", b";30mrgb\x1b[0m"),
            (b"abc\x1b]0;my ti", b"tle\x07done"),
            (b"abc\xe2\x82", b"\xacdone"),
        ];
        for (cut, rest) in cases {
            let mut a = source(40, 6, 100);
            a.feed(cut);
            let mut b = mirror(&mut a, 100);
            same(&mut a, &mut b, "after decode");
            feed_both(&mut a, &mut b, rest, "rest of the sequence");
            assert_eq!(a.title(), b.title());
            assert!(text(&mut b)[0].starts_with("abc"));
        }
    }

    #[test]
    fn after_a_phone_width_resize_both_keep_matching() {
        let mut a = source(80, 24, 1000);
        for i in 0..60 {
            a.feed(format!("line {i} with some text to wrap around when narrow\r\n").as_bytes());
        }
        a.resize(34, 20, 8.0, 16.0);
        a.feed(b"after the phone resize\r\n");
        let mut b = mirror(&mut a, 1000);
        same(&mut a, &mut b, "after decode at phone width");
        assert_eq!(text(&mut b).len(), 20);
        feed_both(&mut a, &mut b, b"more\r\nbytes here and a rather long one that wraps\r\n", "more bytes");
        for (c, r) in [(100, 30), (34, 20), (60, 10)] {
            a.resize(c, r, 8.0, 16.0);
            b.resize(c, r, 8.0, 16.0);
            same(&mut a, &mut b, "same resize on both");
            feed_both(&mut a, &mut b, b"x\r\n", "bytes after resize");
        }
    }

    #[test]
    fn recent_history_matches() {
        let mut a = source(40, 10, 1000);
        for i in 0..300 {
            a.feed(format!("line {i}\r\n").as_bytes());
        }
        let mut b = mirror(&mut a, 1000);
        let pages = 300 / 10 + 1;
        assert_eq!(history(&mut a, pages), history(&mut b, pages));
        feed_both(&mut a, &mut b, b"tail\r\n", "after history");
    }

    #[test]
    fn at_the_scrollback_cap_only_the_oldest_lines_may_differ() {
        let cap = 200;
        let mut a = source(40, 10, cap);
        for i in 0..3000 {
            a.feed(format!("line {i}\r\n").as_bytes());
        }
        let mut b = mirror(&mut a, cap);
        // The screen and the most recent 10 pages of history are identical.
        assert_eq!(history(&mut a, 10), history(&mut b, 10), "recent history");
        // Trimming is by whole pages, so both may sit above `cap`; the mirror has no more
        // history than the source.
        assert!(b.term.scrollback_rows().unwrap() <= a.term.scrollback_rows().unwrap());
        feed_both(&mut a, &mut b, b"newer\r\n", "after history");
    }
}
