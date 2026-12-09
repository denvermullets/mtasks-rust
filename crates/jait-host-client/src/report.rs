//! JRST-824: what the app tells the Host about its Panes (ADR 0011). Plain: no
//! Iced types, no clock, no timers. The app works out what it wants the Host
//! to know after each message; `Reporter::next` turns that into the calls that
//! differ from what the Host was last told, so an idle app sends nothing and a
//! Pane drag (which holds sizes back) sends one size at its end.

use std::collections::HashMap;

use jait_proto::control::Call;

/// A Pane's grid: cols, rows, cell width, cell height (pixels, rounded).
pub type Dims = (u16, u16, u16, u16);

/// What the app wants the Host to know right now.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Wanted {
    /// Each shown Host Terminal's Pane grid.
    pub sizes: Vec<(String, Dims)>,
    /// A Pane drag is on: report no sizes yet (and forget nothing).
    pub holding: bool,
    /// The Host Terminal the person is looking at: its Pane is focused, the
    /// window is focused, the panel is on screen. `None` = looking at none.
    pub focus: Option<String>,
}

/// What the Host was last told on this connection.
#[derive(Debug, Default)]
pub struct Reporter {
    sizes: HashMap<String, Dims>,
    /// `Some(id)` = last said Focus(id); `None` = last said Blur or nothing.
    focus: Option<String>,
}

impl Reporter {
    /// The calls to send, in order: sizes first (Focus takes the size the
    /// Host already has), then Focus or Blur. Only what changed.
    pub fn next(&mut self, want: &Wanted) -> Vec<Call> {
        let mut calls = Vec::new();
        if !want.holding {
            self.sizes.retain(|k, _| want.sizes.iter().any(|(w, _)| w == k));
            for (id, dims) in &want.sizes {
                if self.sizes.get(id) != Some(dims) {
                    self.sizes.insert(id.clone(), *dims);
                    calls.push(Call::ReportSize {
                        terminal_id: id.clone(),
                        cols: dims.0,
                        rows: dims.1,
                        cell_w: dims.2,
                        cell_h: dims.3,
                    });
                }
            }
        }
        if self.focus != want.focus {
            match &want.focus {
                Some(id) => calls.push(Call::Focus { terminal_id: id.clone() }),
                None => calls.push(Call::Blur {}),
            }
            self.focus = want.focus.clone();
        }
        calls
    }

    /// The connection ended: the Host knows nothing about us any more.
    pub fn reset(&mut self) {
        self.sizes.clear();
        self.focus = None;
    }

    /// These Terminals were (re)attached: the Host may have started them
    /// afresh, so tell it their sizes and focus again.
    pub fn forget(&mut self, ids: &[String]) {
        for id in ids {
            self.sizes.remove(id);
        }
        if self.focus.as_ref().is_some_and(|f| ids.contains(f)) {
            self.focus = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(sizes: &[(&str, u16)], focus: Option<&str>) -> Wanted {
        Wanted {
            sizes: sizes.iter().map(|(k, c)| (k.to_string(), (*c, 24, 8, 16))).collect(),
            holding: false,
            focus: focus.map(str::to_string),
        }
    }

    fn size_call(id: &str, cols: u16) -> Call {
        Call::ReportSize { terminal_id: id.into(), cols, rows: 24, cell_w: 8, cell_h: 16 }
    }

    #[test]
    fn sends_only_on_change() {
        let mut r = Reporter::default();
        let w = want(&[("a", 80)], Some("a"));
        assert_eq!(r.next(&w), vec![size_call("a", 80), Call::Focus { terminal_id: "a".into() }]);
        assert!(r.next(&w).is_empty());
        assert_eq!(r.next(&want(&[("a", 100)], Some("a"))), vec![size_call("a", 100)]);
    }

    #[test]
    fn focus_moves_and_blurs() {
        let mut r = Reporter::default();
        r.next(&want(&[("a", 80), ("b", 80)], Some("a")));
        assert_eq!(r.next(&want(&[("a", 80), ("b", 80)], Some("b"))), vec![Call::Focus { terminal_id: "b".into() }]);
        assert_eq!(r.next(&want(&[("a", 80), ("b", 80)], None)), vec![Call::Blur {}]);
        assert!(r.next(&want(&[("a", 80), ("b", 80)], None)).is_empty());
    }

    #[test]
    fn never_blurs_before_anything_was_focused() {
        let mut r = Reporter::default();
        assert!(r.next(&want(&[], None)).is_empty());
    }

    #[test]
    fn a_drag_sends_one_size_at_its_end() {
        let mut r = Reporter::default();
        r.next(&want(&[("a", 80)], None));
        for cols in [81, 90, 95] {
            let mut w = want(&[("a", cols)], None);
            w.holding = true;
            assert!(r.next(&w).is_empty());
        }
        assert_eq!(r.next(&want(&[("a", 95)], None)), vec![size_call("a", 95)]);
    }

    #[test]
    fn a_drag_that_ends_where_it_started_sends_nothing() {
        let mut r = Reporter::default();
        r.next(&want(&[("a", 80)], None));
        let mut w = want(&[("a", 90)], None);
        w.holding = true;
        r.next(&w);
        assert!(r.next(&want(&[("a", 80)], None)).is_empty());
    }

    #[test]
    fn a_pane_that_goes_away_and_returns_reports_again() {
        let mut r = Reporter::default();
        r.next(&want(&[("a", 80)], None));
        r.next(&want(&[], None));
        assert_eq!(r.next(&want(&[("a", 80)], None)), vec![size_call("a", 80)]);
    }

    #[test]
    fn reset_and_forget_resend() {
        let mut r = Reporter::default();
        let w = want(&[("a", 80), ("b", 80)], Some("a"));
        r.next(&w);
        r.forget(&["a".to_string()]);
        assert_eq!(r.next(&w), vec![size_call("a", 80), Call::Focus { terminal_id: "a".into() }]);
        r.reset();
        assert_eq!(r.next(&w).len(), 3);
    }
}
