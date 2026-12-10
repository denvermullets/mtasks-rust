//! C9 (JRAN-178): scrollback, selection text, screen text and links (ADR 0009).
//!
//! The phone runs its own emulator, so all of this is local: no round trips.
//! Rows are addressed in ABSOLUTE rows: row 0 is the oldest history row the
//! phone holds, and the live screen starts at `history_len`. A scrolled grid
//! reports `top_row` (the absolute row of its first row), so Kotlin turns a
//! tap at (row, col) of the grid into `top_row + row`.
//!
//! Every read moves the emulator's viewport and puts it back on the live
//! screen before returning, on the Terminal's own thread, so it cannot be seen
//! half way. None of them clears the "screen changed" flag (only `grid` does).

use std::sync::Arc;

use jait_term::engine::emulator::Emulator;
use jait_term::links;
use jait_term::RowData;

use crate::screen::{holder_of, Machine, TermGrid};
use crate::TermCore;

/// How many rows either side of a cell a link search reads (a wrapped address
/// is at most 2,048 characters).
const LINK_WINDOW: usize = 64;

/// A grid at a scroll offset into history.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScrolledGrid {
    pub grid: TermGrid,
    /// Rows scrolled back from the live screen, as applied (0 = live; clamped to `history_len`).
    pub scroll_offset: u32,
    /// Rows of history above the live screen.
    pub history_len: u32,
    /// The absolute row of `grid.rows[0]` (`history_len - scroll_offset`).
    pub top_row: u32,
}

/// One row/col span of a link (absolute row).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkSpan {
    pub row: u32,
    pub col: u16,
    pub len: u16,
}

/// A link under a cell.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TermLink {
    pub url: String,
    /// The program marked it itself (OSC 8) rather than it being found in text.
    pub explicit: bool,
    /// Safe to open (http/https; mailto only when explicit), as on the desktop.
    pub openable: bool,
    /// The cells to underline, one span per row the link covers.
    pub spans: Vec<LinkSpan>,
}

/// The cell text of one row: one string per column (empty for the second half of a wide character).
fn row_cells(row: &RowData, cols: usize) -> Vec<String> {
    let mut cells = vec![" ".to_string(); cols];
    for run in &row.runs {
        let col = run.col as usize;
        if run.ascii {
            for (i, ch) in run.text.chars().enumerate() {
                if let Some(c) = cells.get_mut(col + i) {
                    *c = ch.to_string();
                }
            }
        } else {
            if let Some(c) = cells.get_mut(col) {
                *c = run.text.clone();
            }
            if run.cells == 2 {
                if let Some(c) = cells.get_mut(col + 1) {
                    c.clear();
                }
            }
        }
    }
    cells
}

/// Plain text of the inclusive cell range (rows are indexes into `rows`).
fn text_of(rows: &[Arc<RowData>], cols: usize, from: (usize, usize), to: (usize, usize)) -> String {
    let mut out = String::new();
    for r in from.0..=to.0.min(rows.len().saturating_sub(1)) {
        let Some(row) = rows.get(r) else { break };
        let c0 = if r == from.0 { from.1 } else { 0 };
        let c1 = if r == to.0 { to.1.min(cols.saturating_sub(1)) } else { cols.saturating_sub(1) };
        let cells = row_cells(row, cols);
        let mut line: String = if c0 <= c1 { cells[c0..=c1].concat() } else { String::new() };
        let last = r == to.0;
        if row.wrapped && !last {
            // A soft wrap: the line continues on the next row, spaces and all.
            out.push_str(&line);
        } else {
            line.truncate(line.trim_end().len());
            out.push_str(&line);
            if !last {
                out.push('\n');
            }
        }
    }
    out
}

/// Read absolute rows `[from, to)` (clamped to what exists), a page at a time.
/// Returns the grid width, the rows, and the first absolute row returned.
fn read_rows(emu: &mut Emulator, from: usize, to: usize) -> (usize, Vec<Arc<RowData>>, usize) {
    let history = emu.history_rows();
    let screen = emu.size().1 as usize;
    let total = history + screen;
    let (from, to) = (from.min(total), to.min(total));
    let mut cols = emu.size().0 as usize;
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        // A page starts at `at`, but the last one may have to start earlier to stay full.
        let top = at.min(history);
        let Some(f) = emu.frame_at(top) else { break };
        cols = f.cols as usize;
        let skip = at - top;
        for row in f.rows.iter().skip(skip).take(to - at) {
            out.push(row.clone());
        }
        let got = f.rows.len().saturating_sub(skip).min(to - at);
        if got == 0 {
            break;
        }
        at += got;
    }
    emu.follow_bottom();
    (cols, out, from)
}

impl Machine {
    fn scrolled(&mut self, holder: crate::screen::GridHolder, offset: usize) -> Option<ScrolledGrid> {
        let emu = self.emu.as_mut()?;
        let history = emu.history_rows();
        let offset = offset.min(history);
        let frame = emu.frame_at(history - offset);
        let (_, _, cw, ch) = emu.size();
        emu.follow_bottom();
        let frame = frame?;
        Some(ScrolledGrid {
            grid: self.make_grid(&frame, cw, ch, holder),
            scroll_offset: offset as u32,
            history_len: history as u32,
            top_row: (history - offset) as u32,
        })
    }

    fn text_in(&mut self, from: (usize, usize), to: (usize, usize)) -> String {
        let Some(emu) = self.emu.as_mut() else { return String::new() };
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        let (cols, rows, first) = read_rows(emu, from.0, to.0 + 1);
        if rows.is_empty() || from.0 < first {
            return String::new();
        }
        let last = first + rows.len() - 1;
        // A range running past the end ends at the end of the last row.
        let to = if to.0 > last { (last, usize::MAX) } else { to };
        text_of(&rows, cols, (from.0 - first, from.1), (to.0 - first, to.1))
    }

    fn screen_text(&mut self) -> String {
        let Some(emu) = self.emu.as_mut() else { return String::new() };
        let history = emu.history_rows();
        let total = history + emu.size().1 as usize;
        let (cols, rows, _) = read_rows(emu, history, total);
        if rows.is_empty() {
            return String::new();
        }
        let mut s = text_of(&rows, cols, (0, 0), (rows.len() - 1, usize::MAX));
        s.truncate(s.trim_end().len());
        s
    }

    fn link_at(&mut self, row: usize, col: u16) -> Option<TermLink> {
        let emu = self.emu.as_mut()?;
        let lo = row.saturating_sub(LINK_WINDOW);
        let (cols, rows, first) = read_rows(emu, lo, row + LINK_WINDOW + 1);
        let at = row.checked_sub(first)?;
        let link = links::link_at(&rows, cols as u16, at, col)?;
        Some(TermLink {
            openable: links::openable(&link.url, link.explicit),
            spans: link.spans.iter().map(|&(r, c, l)| LinkSpan { row: (r + first) as u32, col: c, len: l }).collect(),
            url: link.url,
            explicit: link.explicit,
        })
    }
}

#[uniffi::export]
impl TermCore {
    /// The Terminal's screen scrolled `scroll_offset` rows back into history
    /// (0 = the live screen; clamped to the history held), with the history
    /// length. `None` until the screen is ready. Blocks while the Terminal's
    /// thread catches up, so call it off the main thread. Unlike `grid` it does
    /// not re-arm `TermChange::Screen`.
    pub fn grid_scrolled(&self, host_id: String, terminal_id: String, scroll_offset: u32) -> Option<ScrolledGrid> {
        let a = self.screen.actor(&host_id, &terminal_id)?;
        let own = self.screen.device_name.lock().unwrap().clone();
        let holder = holder_of(self.roster.input_holder(&host_id, &terminal_id), own.as_deref());
        a.owner.with(move |m| m.scrolled(holder, scroll_offset as usize)).flatten()
    }

    /// The plain text of the cells from (`start_row`, `start_col`) to
    /// (`end_row`, `end_col`), both inclusive, in absolute rows (see
    /// `ScrolledGrid.top_row`). Soft-wrapped rows are joined, other rows end
    /// in a newline, trailing blanks are trimmed. Either end may come first.
    /// Empty when nothing is attached or the range is gone.
    pub fn text_in(&self, host_id: String, terminal_id: String, start_row: u32, start_col: u16, end_row: u32, end_col: u16) -> String {
        let Some(a) = self.screen.actor(&host_id, &terminal_id) else { return String::new() };
        let (from, to) = ((start_row as usize, start_col as usize), (end_row as usize, end_col as usize));
        a.owner.with(move |m| m.text_in(from, to)).unwrap_or_default()
    }

    /// The live screen as text (for "Copy screen text"): one line per row,
    /// soft-wraps joined, trailing blanks and blank lines at the end dropped.
    pub fn screen_text(&self, host_id: String, terminal_id: String) -> String {
        let Some(a) = self.screen.actor(&host_id, &terminal_id) else { return String::new() };
        a.owner.with(|m| m.screen_text()).unwrap_or_default()
    }

    /// The link under a cell (absolute row, see `ScrolledGrid.top_row`), if
    /// any: an OSC 8 link or a web address in the text, as on the desktop.
    pub fn link_at(&self, host_id: String, terminal_id: String, row: u32, col: u16) -> Option<TermLink> {
        let a = self.screen.actor(&host_id, &terminal_id)?;
        a.owner.with(move |m| m.link_at(row as usize, col)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_term::TermTheme;

    fn emu(cols: u16, rows: u16) -> Emulator {
        let theme = TermTheme { fg: [200; 3], bg: [0; 3], cursor: [200; 3], selection: [50; 3], light: false, ansi: [[0; 3]; 16] };
        Emulator::new(cols, rows, 1000, &theme, |_| {}, |_| {})
    }

    fn text(e: &mut Emulator, from: (usize, usize), to: (usize, usize)) -> String {
        let (cols, rows, first) = read_rows(e, from.0, to.0 + 1);
        text_of(&rows, cols, (from.0 - first, from.1), (to.0 - first, to.1))
    }

    fn numbered(e: &mut Emulator, n: usize) {
        for i in 0..n {
            e.feed(format!("line {i}\r\n").as_bytes());
        }
    }

    #[test]
    fn history_rows_are_readable_and_the_viewport_goes_back() {
        let mut e = emu(20, 5);
        numbered(&mut e, 30);
        let h = e.history_rows();
        assert!(h >= 26, "history {h}");
        // The oldest row is line 0, at absolute row 0.
        assert_eq!(text(&mut e, (0, 0), (2, 19)), "line 0\nline 1\nline 2");
        // The live screen is unchanged afterwards.
        let lines = e.frame(false).unwrap().lines();
        assert_eq!(lines[0], "line 26");
        assert_eq!(e.frame_at(h - 3).unwrap().lines()[0], format!("line {}", 26 - 3));
        e.follow_bottom();
    }

    #[test]
    fn a_soft_wrapped_line_is_joined_and_hard_lines_are_not() {
        let mut e = emu(10, 4);
        e.feed(b"abcdefghijklmnopqrst\r\nnext\r\n");
        // 20 chars on 10 columns: two rows, wrapped. Then "next".
        let h = e.history_rows();
        assert_eq!(text(&mut e, (h, 0), (h + 2, 9)), "abcdefghijklmnopqrst\nnext");
        assert_eq!(text(&mut e, (h, 3), (h + 1, 2)), "defghijklm");
    }

    #[test]
    fn screen_text_is_the_visible_screen_without_trailing_blank_lines() {
        let mut e = emu(10, 4);
        e.feed(b"one\r\n  two   \r\nthree");
        let (cols, rows, _) = read_rows(&mut e, 0, 4);
        let mut s = text_of(&rows, cols, (0, 0), (3, usize::MAX));
        s.truncate(s.trim_end().len());
        assert_eq!(s, "one\n  two\nthree");
    }

    #[test]
    fn wide_characters_come_out_once() {
        let mut e = emu(10, 3);
        e.feed("a日b".as_bytes());
        assert_eq!(text(&mut e, (0, 0), (0, 9)), "a日b");
    }

    #[test]
    fn links_are_found_in_history_and_on_screen() {
        let mut e = emu(40, 4);
        e.feed(b"see https://example.com/a now\r\n\x1b]8;;https://osc8.example/\x1b\\click\x1b]8;;\x1b\\ here\r\n");
        numbered(&mut e, 10);
        let h = e.history_rows();
        assert!(h >= 8);
        let (cols, rows, first) = read_rows(&mut e, 0, 4);
        let l = links::link_at(&rows, cols as u16, 0 - first, 6).unwrap();
        assert_eq!(l.url, "https://example.com/a");
        let l = links::link_at(&rows, cols as u16, 1 - first, 2).unwrap();
        assert!(l.explicit);
        assert_eq!(l.url, "https://osc8.example/");
    }
}
