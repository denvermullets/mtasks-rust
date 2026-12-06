//! The Tab's Claude panel (project 348, Revision 1): open or closed, which
//! session it shows, and how wide. Pure data. It is not part of the Pane
//! tree (ADR 0005): a Tab has one, whatever its Terminals do.
//!
//! The panel lives on `PanelState::claude` and is saved with the Tab's
//! arrangement (`StoredPanel::claude`).
use crate::db::panel_states::StoredClaude;

/// Narrowest the panel gets.
pub const MIN_WIDTH: f32 = 280.0;
/// Width when none was chosen.
pub const DEFAULT_WIDTH: f32 = 420.0;

/// What the panel shows: the Tab's focused Claude session (`Following`) or
/// one session by id (`Pinned`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ClaudeMode {
    #[default]
    Following,
    Pinned(String),
}

/// One Tab's Claude panel.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClaudePanel {
    pub open: bool,
    pub mode: ClaudeMode,
    /// `None` means the default width.
    pub width: Option<f32>,
}

impl ClaudePanel {
    /// Open the panel as it was (mode and width kept).
    pub fn open(&mut self) {
        self.open = true;
    }

    /// Close the panel. The session is untouched, and the mode and width
    /// are remembered for the next open.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Open it, or close it when it is open.
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    /// Show `session_id`, pinned, and open the panel.
    pub fn open_pinned(&mut self, session_id: &str) {
        self.mode = ClaudeMode::Pinned(session_id.to_string());
        self.open = true;
    }

    /// Follow the Tab's focused session again, and open the panel.
    pub fn open_following(&mut self) {
        self.mode = ClaudeMode::Following;
        self.open = true;
    }

    /// Pin to `session_id`; whether the panel is open is unchanged.
    pub fn pin(&mut self, session_id: &str) {
        self.mode = ClaudeMode::Pinned(session_id.to_string());
    }

    /// Back to following; whether the panel is open is unchanged.
    pub fn follow(&mut self) {
        self.mode = ClaudeMode::Following;
    }

    /// Set the width asked for (a drag). A non-finite size is ignored;
    /// anything else is kept at `MIN_WIDTH` or more. The window's limits
    /// apply when drawing.
    pub fn set_width(&mut self, width: f32) {
        if width.is_finite() {
            self.width = Some(width.max(MIN_WIDTH));
        }
    }

    /// Back to the default width.
    pub fn reset_width(&mut self) {
        self.width = None;
    }

    /// The pinned session, if the mode is `Pinned`.
    pub fn pinned(&self) -> Option<&str> {
        match &self.mode {
            ClaudeMode::Pinned(id) => Some(id),
            ClaudeMode::Following => None,
        }
    }

    /// The panel as stored: `mode` is `null` for following, else the
    /// session id.
    pub fn to_stored(&self) -> StoredClaude {
        StoredClaude { open: self.open, mode: self.pinned().map(str::to_string), width: self.width }
    }

    pub fn from_stored(s: &StoredClaude) -> Self {
        let mut p = ClaudePanel {
            open: s.open,
            mode: s.mode.clone().map_or(ClaudeMode::Following, ClaudeMode::Pinned),
            width: None,
        };
        if let Some(w) = s.width {
            p.set_width(w);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_panel_is_closed_and_following_at_the_default_width() {
        let p = ClaudePanel::default();
        assert_eq!((p.open, p.mode, p.width), (false, ClaudeMode::Following, None));
    }

    #[test]
    fn closing_keeps_the_mode_and_width_for_the_next_open() {
        let mut p = ClaudePanel::default();
        p.open_pinned("s1");
        p.set_width(400.0);
        p.close();
        assert!(!p.open);
        p.open();
        assert_eq!((p.pinned(), p.width), (Some("s1"), Some(400.0)));
    }

    #[test]
    fn pin_and_follow_leave_open_alone() {
        let mut p = ClaudePanel::default();
        p.pin("s");
        assert!(!p.open);
        p.open();
        p.follow();
        assert!(p.open);
        assert_eq!(p.mode, ClaudeMode::Following);
    }

    #[test]
    fn width_is_kept_sane() {
        let mut p = ClaudePanel::default();
        p.set_width(10.0);
        assert_eq!(p.width, Some(MIN_WIDTH));
        p.set_width(f32::NAN);
        assert_eq!(p.width, Some(MIN_WIDTH), "junk is ignored");
        p.reset_width();
        assert_eq!(p.width, None);
    }

    #[test]
    fn it_round_trips_through_its_stored_form() {
        for p in [
            ClaudePanel::default(),
            ClaudePanel { open: true, mode: ClaudeMode::Pinned("abc".into()), width: Some(512.0) },
            ClaudePanel { open: false, mode: ClaudeMode::Following, width: Some(300.0) },
        ] {
            assert_eq!(ClaudePanel::from_stored(&p.to_stored()), p);
        }
    }
}
