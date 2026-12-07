//! JRST-871: the app's terminal colours for the Host (`Call::SetTheme`). Plain:
//! the app asks after each message, and a call comes back only on connect or
//! when the theme key changed, so an idle app sends nothing.

use jait_proto::control::{Call, ThemeInfo};
use jait_term::TermTheme;

/// The Host-side form of a palette.
pub fn info(t: &TermTheme) -> ThemeInfo {
    ThemeInfo {
        fg: t.fg,
        bg: t.bg,
        cursor: t.cursor,
        selection: t.selection,
        light: t.light,
        ansi: t.ansi.to_vec(),
    }
}

/// Which theme the Host was last told on this connection.
#[derive(Debug, Default)]
pub struct ThemeSync {
    sent: Option<String>,
}

impl ThemeSync {
    /// The call to send now. `key` names the active theme; `theme` is only
    /// built when something is to be sent. Link down forgets (the next
    /// connect sends again).
    pub fn next(&mut self, up: bool, key: &str, theme: impl FnOnce() -> TermTheme) -> Option<Call> {
        if !up {
            self.sent = None;
            return None;
        }
        if self.sent.as_deref() == Some(key) {
            return None;
        }
        self.sent = Some(key.to_string());
        Some(Call::SetTheme { theme: info(&theme()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(light: bool) -> TermTheme {
        TermTheme { fg: [1; 3], bg: [2; 3], cursor: [3; 3], selection: [4; 3], light, ansi: [[5; 3]; 16] }
    }

    #[test]
    fn sends_on_connect_then_only_on_change() {
        let mut s = ThemeSync::default();
        assert!(s.next(false, "a", || theme(false)).is_none());
        let Some(Call::SetTheme { theme: t }) = s.next(true, "a", || theme(true)) else { panic!() };
        assert!(t.light);
        assert_eq!(t.ansi.len(), 16);
        assert!(s.next(true, "a", || unreachable!()).is_none());
        assert!(s.next(true, "b", || theme(false)).is_some());
    }

    #[test]
    fn a_dropped_link_sends_again_on_reconnect() {
        let mut s = ThemeSync::default();
        assert!(s.next(true, "a", || theme(false)).is_some());
        assert!(s.next(false, "a", || unreachable!()).is_none());
        assert!(s.next(true, "a", || theme(false)).is_some());
    }
}
