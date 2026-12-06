//! The app's copy of the Claude panel gauges (project 348): the last figures
//! the watcher sent per session, and which gauge detail is open. Both are
//! keyed by session id, so a `/clear` (new session id) starts clean.

use std::collections::HashMap;

use crate::claude::watcher::Gauges;

/// The three gauges of the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaugeKind {
    Context,
    Cache,
    Cost,
}

#[derive(Debug, Clone, Default)]
pub struct GaugeStore {
    figures: HashMap<String, Gauges>,
    open: HashMap<String, GaugeKind>,
}

impl GaugeStore {
    /// Keeps the latest figures of a session (they are only sent on change).
    pub fn set(&mut self, gauges: Gauges) {
        self.figures.insert(gauges.session_id.clone(), gauges);
    }

    /// Click on a gauge: opens its detail, or closes it when already open.
    pub fn toggle(&mut self, session_id: &str, kind: GaugeKind) {
        if self.open.get(session_id) == Some(&kind) {
            self.open.remove(session_id);
        } else {
            self.open.insert(session_id.to_string(), kind);
        }
    }

    /// What a pane showing `session_id` draws in its gauge strip.
    pub fn panel(&self, session_id: &str) -> GaugePanel {
        GaugePanel { figures: self.figures.get(session_id).cloned(), open: self.open.get(session_id).copied() }
    }
}

/// Everything the gauge strip and its open detail draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GaugePanel {
    /// `None` until the watcher has sent figures for the session.
    pub figures: Option<Gauges>,
    pub open: Option<GaugeKind>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gauge_click_toggles_its_detail() {
        let mut s = GaugeStore::default();
        assert_eq!(s.panel("a").open, None);
        s.toggle("a", GaugeKind::Context);
        assert_eq!(s.panel("a").open, Some(GaugeKind::Context));
        s.toggle("a", GaugeKind::Cache);
        assert_eq!(s.panel("a").open, Some(GaugeKind::Cache));
        s.toggle("a", GaugeKind::Cache);
        assert_eq!(s.panel("a").open, None);
        assert_eq!(s.panel("b").open, None);
    }
}
