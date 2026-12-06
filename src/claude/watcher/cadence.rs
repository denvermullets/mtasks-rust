//! How often the watcher looks, decided by what is on screen (project 348,
//! *Watcher behaviour → Cadence*). Pure: `Duration`s since the watcher's
//! start stand in for the clock, so tests inject their own.

use std::collections::BTreeSet;
use std::time::Duration;

/// The sessions folder while any Claude panel is open.
pub const PANE_OPEN: Duration = Duration::from_secs(2);
/// The sessions folder with no Claude panel open.
pub const NO_PANE: Duration = Duration::from_secs(10);
/// Everything, while the window is unfocused; also live sessions nobody is
/// looking at (read for the archive only).
pub const HIDDEN: Duration = Duration::from_secs(60);
/// A session shown in a visible pane (its transcript is tailed this often).
pub const VISIBLE_SESSION: Duration = Duration::from_secs(1);

/// What the app has told the watcher about the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub window_focused: bool,
    pub any_claude_panel: bool,
    /// Session ids shown in a Claude panel right now.
    pub sessions_on_screen: BTreeSet<String>,
}

impl Default for Screen {
    fn default() -> Self {
        // A freshly launched app has focus and no Claude panel.
        Screen { window_focused: true, any_claude_panel: false, sessions_on_screen: BTreeSet::new() }
    }
}

impl Screen {
    /// How often to list `sessions/` (and check the Usage file).
    pub fn sessions_interval(&self) -> Duration {
        match (self.window_focused, self.any_claude_panel) {
            (false, _) => HIDDEN,
            (true, true) => PANE_OPEN,
            (true, false) => NO_PANE,
        }
    }

    /// How often to read one live session's transcript: 1s in a visible pane,
    /// otherwise every 60s (archive only); unfocused is always the hidden rate.
    pub fn transcript_interval(&self, session_id: &str) -> Duration {
        if self.window_focused && self.sessions_on_screen.contains(session_id) {
            VISIBLE_SESSION
        } else {
            HIDDEN
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(focused: bool, pane: bool) -> Screen {
        Screen { window_focused: focused, any_claude_panel: pane, ..Screen::default() }
    }

    #[test]
    fn sessions_folder_rates() {
        assert_eq!(screen(true, true).sessions_interval(), Duration::from_secs(2));
        assert_eq!(screen(true, false).sessions_interval(), Duration::from_secs(10));
        assert_eq!(screen(false, true).sessions_interval(), Duration::from_secs(60));
        assert_eq!(screen(false, false).sessions_interval(), Duration::from_secs(60));
    }

    #[test]
    fn transcript_rates() {
        let mut s = screen(true, true);
        s.sessions_on_screen.insert("a".into());
        assert_eq!(s.transcript_interval("a"), Duration::from_secs(1));
        assert_eq!(s.transcript_interval("b"), Duration::from_secs(60));
        s.window_focused = false;
        assert_eq!(s.transcript_interval("a"), Duration::from_secs(60));
    }
}
