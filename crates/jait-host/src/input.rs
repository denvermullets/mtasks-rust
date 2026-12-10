//! Input holder bookkeeping (ADR 0011): who typed last, and the size each
//! attached client reports per Terminal. Plain data, no I/O: the caller
//! applies the returned effects (roster delta, PTY resize).
//!
//! JRST-801 (focus) reads [`Holders::size_of`] / [`Holders::holder_of`] to
//! decide whether an unheld Terminal may take the focusing client's size.

use std::collections::HashMap;

use jait_proto::control::{ClientKind, InputHolder};
use jait_proto::envelope::Size;

/// A client, as the holder logic needs to know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    /// `Session::id`.
    pub session: u64,
    pub kind: ClientKind,
    pub device_name: Option<String>,
}

impl Who {
    pub fn holder(&self) -> InputHolder {
        InputHolder { kind: self.kind, device_name: self.device_name.clone() }
    }
}

/// What the caller must do after a change.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Effect {
    /// `Some` when the roster's `input_holder` changed (inner `None` = nobody).
    pub holder: Option<Option<InputHolder>>,
    /// Resize the PTY to this.
    pub resize: Option<Size>,
}

#[derive(Debug, Default)]
struct PerTerminal {
    sizes: HashMap<u64, Size>,
    holder: Option<Who>,
}

#[derive(Debug, Default)]
pub struct Holders {
    terminals: HashMap<String, PerTerminal>,
    /// The one Terminal each client is looking at (session -> Terminal).
    focus: HashMap<u64, String>,
}

/// What a focus call changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Focused {
    /// The Terminal this client was focused on before, if a different one.
    pub left: Option<String>,
    /// Holder / resize changes (only when nobody held input).
    pub effect: Effect,
}

impl Holders {
    /// A client reports the size it shows `terminal` at. The PTY follows only
    /// when that client is the holder.
    pub fn report(&mut self, terminal: &str, who: &Who, size: Size) -> Effect {
        let t = self.terminals.entry(terminal.to_string()).or_default();
        let old = t.sizes.insert(who.session, size);
        let holds = t.holder.as_ref().is_some_and(|h| h.session == who.session);
        Effect { holder: None, resize: (holds && old != Some(size)).then_some(size) }
    }

    /// Typing (key, paste, mouse): `who` becomes the holder. A holder change
    /// resizes the PTY to the new holder's reported size, if it has one.
    /// Already the holder: no effect.
    pub fn take(&mut self, terminal: &str, who: &Who) -> Effect {
        let t = self.terminals.entry(terminal.to_string()).or_default();
        if t.holder.as_ref().is_some_and(|h| h.session == who.session) {
            return Effect::default();
        }
        t.holder = Some(who.clone());
        Effect { holder: Some(Some(who.holder())), resize: t.sizes.get(&who.session).copied() }
    }

    /// `who` focuses `terminal`, replacing its previous focus. When nobody
    /// holds input and `open`, `who` becomes the holder (the PTY then takes
    /// its reported size); an attached holder is left alone.
    pub fn focus(&mut self, terminal: &str, who: &Who, open: bool) -> Focused {
        let prev = self.focus.insert(who.session, terminal.to_string());
        let left = prev.filter(|p| p != terminal);
        let unheld = self.holder_of(terminal).is_none();
        let effect = if open && unheld { self.take(terminal, who) } else { Effect::default() };
        Focused { left, effect }
    }

    /// Does any client have `terminal` focused?
    pub fn is_focused(&self, terminal: &str) -> bool {
        self.focus.values().any(|t| t == terminal)
    }

    /// A client went away: drop its focus. Returns the Terminal it had focused.
    pub fn release_focus(&mut self, session: u64) -> Option<String> {
        self.focus.remove(&session)
    }

    pub fn holder_of(&self, terminal: &str) -> Option<&Who> {
        self.terminals.get(terminal)?.holder.as_ref()
    }

    /// The size `session` last reported for `terminal`.
    pub fn size_of(&self, terminal: &str, session: u64) -> Option<Size> {
        self.terminals.get(terminal)?.sizes.get(&session).copied()
    }

    /// A client went away: drop its sizes; Terminals it held become unheld
    /// (the PTY keeps its size). Returns those Terminals.
    pub fn release_session(&mut self, session: u64) -> Vec<String> {
        let mut freed = Vec::new();
        for (id, t) in self.terminals.iter_mut() {
            t.sizes.remove(&session);
            if t.holder.as_ref().is_some_and(|h| h.session == session) {
                t.holder = None;
                freed.push(id.clone());
            }
        }
        self.terminals.retain(|_, t| !t.sizes.is_empty() || t.holder.is_some());
        freed
    }

    /// The Terminal stopped or was closed: nobody holds it any more.
    pub fn forget_terminal(&mut self, terminal: &str) {
        self.terminals.remove(terminal);
        self.focus.retain(|_, t| t != terminal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(session: u64, kind: ClientKind, name: Option<&str>) -> Who {
        Who { session, kind, device_name: name.map(String::from) }
    }
    fn size(cols: u16) -> Size {
        Size { cols, rows: 24, cell_w: 8, cell_h: 16 }
    }

    #[test]
    fn report_without_holding_only_records() {
        let mut h = Holders::default();
        let a = who(1, ClientKind::Desktop, None);
        assert_eq!(h.report("t", &a, size(100)), Effect::default());
        assert_eq!(h.size_of("t", 1), Some(size(100)));
    }

    #[test]
    fn taking_moves_holder_and_resizes_to_its_size() {
        let mut h = Holders::default();
        let (a, b) = (who(1, ClientKind::Desktop, None), who(2, ClientKind::Device, Some("iPhone")));
        h.report("t", &a, size(100));
        h.report("t", &b, size(40));
        let e = h.take("t", &a);
        assert_eq!(e.resize, Some(size(100)));
        let e = h.take("t", &b);
        assert_eq!(e.resize, Some(size(40)));
        assert_eq!(e.holder, Some(Some(b.holder())));
        assert_eq!(h.take("t", &b), Effect::default());
    }

    #[test]
    fn holder_resize_follows_but_non_holder_does_not() {
        let mut h = Holders::default();
        let (a, b) = (who(1, ClientKind::Desktop, None), who(2, ClientKind::Device, Some("p")));
        h.take("t", &a);
        assert_eq!(h.report("t", &b, size(40)).resize, None);
        assert_eq!(h.report("t", &a, size(90)).resize, Some(size(90)));
        assert_eq!(h.report("t", &a, size(90)).resize, None);
    }

    #[test]
    fn focus_replaces_the_previous_focus() {
        let mut h = Holders::default();
        let a = who(1, ClientKind::Desktop, None);
        assert_eq!(h.focus("t1", &a, true).left, None);
        assert_eq!(h.focus("t1", &a, true).left, None);
        assert_eq!(h.focus("t2", &a, true).left.as_deref(), Some("t1"));
        assert!(!h.is_focused("t1") && h.is_focused("t2"));
        assert_eq!(h.release_focus(1).as_deref(), Some("t2"));
        assert!(!h.is_focused("t2"));
    }

    #[test]
    fn focus_takes_an_unheld_terminal_but_never_steals() {
        let mut h = Holders::default();
        let (a, b) = (who(1, ClientKind::Desktop, None), who(2, ClientKind::Device, Some("p")));
        h.report("t", &b, size(40));
        let f = h.focus("t", &b, true);
        assert_eq!(f.effect.resize, Some(size(40)));
        assert_eq!(f.effect.holder, Some(Some(b.holder())));
        assert_eq!(h.focus("t", &a, true).effect, Effect::default());
        assert_eq!(h.holder_of("t").unwrap().session, 2);
        // Not open: focus is recorded, nobody becomes holder.
        assert_eq!(h.focus("u", &a, false).effect, Effect::default());
        assert!(h.holder_of("u").is_none());
    }

    #[test]
    fn take_without_a_reported_size_changes_only_the_holder() {
        let mut h = Holders::default();
        let e = h.take("t", &who(1, ClientKind::Desktop, None));
        assert!(e.holder.is_some());
        assert_eq!(e.resize, None);
    }

    #[test]
    fn session_end_frees_its_terminals() {
        let mut h = Holders::default();
        let (a, b) = (who(1, ClientKind::Desktop, None), who(2, ClientKind::Device, None));
        h.take("t", &a);
        h.report("t", &b, size(40));
        h.take("u", &b);
        assert_eq!(h.release_session(1), vec!["t".to_string()]);
        assert!(h.holder_of("t").is_none());
        assert_eq!(h.size_of("t", 1), None);
        assert_eq!(h.size_of("t", 2), Some(size(40)));
        h.forget_terminal("u");
        assert!(h.holder_of("u").is_none());
    }
}
