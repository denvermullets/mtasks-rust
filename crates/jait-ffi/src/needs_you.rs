//! Needs you over the Live connection (JRAN-158, ADR 0015).
//!
//! Pure decisions: which `needs_you` System notifications to raise and clear.
//! The `needs_you` channel is grouped per Host and tagged per Terminal
//! (`host_id` + `terminal_id`), so a Needs you that arrives from both the Host
//! and Rails replaces itself.
//!
//! Events (ids only): `{"type": "needs_you" | "needs_you_cleared", "host_id": .., "terminal_id": ..}`.
//! `.`/`:`/`-` count as `_` in the type (so `needs_you.cleared` works), the kind
//! is also read from an `event` key, and ids may be strings or numbers.

use std::collections::{BTreeSet, HashMap};

use serde_json::Value;

use crate::hosts::{RailsHost, RailsTerminalState};

/// The fixed notice text. A Terminal's name is added only when already known.
pub const NEEDS_YOU_HEADLINE: &str = "A Terminal needs you";

/// A System notification to raise on the `needs_you` channel.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NeedsYouNotice {
    /// Android notification tag: `needs-you-{host_id}-{terminal_id}`. Posting the
    /// same tag again replaces the notice.
    pub tag: String,
    /// Android notification group, one per Host: `needs-you-host-{host_id}`.
    pub group: String,
    pub host_id: String,
    pub terminal_id: String,
    /// "A Terminal needs you", or "{name} needs you" if the phone knows the name.
    pub headline: String,
}

/// A `needs_you` notification to take down.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NeedsYouRef {
    pub tag: String,
    pub group: String,
    pub host_id: String,
    pub terminal_id: String,
}

/// What to do to the `needs_you` channel, from one event or one reconnect catch-up.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NeedsYouDecision {
    pub raise: Vec<NeedsYouNotice>,
    pub clear: Vec<NeedsYouRef>,
}

type Key = (String, String);

/// What this phone has raised, and the Terminal names it already knows.
#[derive(Default)]
pub(crate) struct NeedsYouState {
    raised: BTreeSet<Key>,
    names: HashMap<Key, String>,
    /// The Terminal on screen on the phone: its raises are suppressed.
    focused: Option<Key>,
}

impl NeedsYouDecision {
    pub(crate) fn is_empty(&self) -> bool {
        self.raise.is_empty() && self.clear.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Raise(Key),
    Clear(Key),
}

pub(crate) fn tag_for(host_id: &str, terminal_id: &str) -> String {
    format!("needs-you-{host_id}-{terminal_id}")
}

fn id_string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `None` for anything that is not a well-formed Needs you event.
pub(crate) fn parse(message: &Value) -> Option<Event> {
    let raw = message.get("type").or_else(|| message.get("event"))?.as_str()?;
    let norm = raw.to_ascii_lowercase().replace(['.', ':', '-'], "_");
    let key = (id_string(message.get("host_id"))?, id_string(message.get("terminal_id"))?);
    match norm.as_str() {
        "needs_you" => Some(Event::Raise(key)),
        "needs_you_cleared" => Some(Event::Clear(key)),
        _ => None,
    }
}

impl NeedsYouState {
    pub(crate) fn set_name(&mut self, host_id: String, terminal_id: String, name: Option<String>) {
        match name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            Some(n) => self.names.insert((host_id, terminal_id), n),
            None => self.names.remove(&(host_id, terminal_id)),
        };
    }

    /// Set (or clear, with `None`) the Terminal on screen. Raises for it are
    /// suppressed but still counted as raised, so clearing focus never
    /// retro-raises an alert the user already saw.
    pub(crate) fn set_focused(&mut self, focused: Option<(String, String)>) {
        self.focused = focused;
    }

    fn is_focused(&self, key: &Key) -> bool {
        self.focused.as_ref() == Some(key)
    }

    fn notice(&self, key: &Key) -> NeedsYouNotice {
        let headline = match self.names.get(key) {
            Some(name) => format!("{name} needs you"),
            None => NEEDS_YOU_HEADLINE.to_string(),
        };
        NeedsYouNotice {
            tag: tag_for(&key.0, &key.1),
            group: format!("needs-you-host-{}", key.0),
            host_id: key.0.clone(),
            terminal_id: key.1.clone(),
            headline,
        }
    }

    fn reference(key: &Key) -> NeedsYouRef {
        NeedsYouRef {
            tag: tag_for(&key.0, &key.1),
            group: format!("needs-you-host-{}", key.0),
            host_id: key.0.clone(),
            terminal_id: key.1.clone(),
        }
    }

    /// An event always decides: a raise re-posts under its tag (replacing), and
    /// a clear is passed on even if this process never raised it (the notice may
    /// predate a restart).
    pub(crate) fn apply_event(&mut self, event: Event) -> NeedsYouDecision {
        match event {
            Event::Raise(key) => {
                let raise = if self.is_focused(&key) { vec![] } else { vec![self.notice(&key)] };
                self.raised.insert(key);
                NeedsYouDecision { raise, clear: vec![] }
            }
            Event::Clear(key) => {
                self.raised.remove(&key);
                NeedsYouDecision { raise: vec![], clear: vec![Self::reference(&key)] }
            }
        }
    }

    /// Reconcile with Rails' last-known Hosts after a (re)connect: raise each
    /// Terminal that Needs you now and isn't already raised, clear those raised
    /// that no longer do. `None` when nothing changes.
    pub(crate) fn catch_up(&mut self, hosts: &[RailsHost]) -> Option<NeedsYouDecision> {
        let now: BTreeSet<Key> = hosts
            .iter()
            .flat_map(|h| {
                h.terminals
                    .iter()
                    .filter(|t| t.state == RailsTerminalState::NeedsYou)
                    .map(|t| (h.host_id.clone(), t.id.clone()))
            })
            .collect();
        let raise: Vec<_> =
            now.difference(&self.raised).filter(|k| !self.is_focused(k)).map(|k| self.notice(k)).collect();
        let clear: Vec<_> = self.raised.difference(&now).map(Self::reference).collect();
        self.raised = now;
        (!raise.is_empty() || !clear.is_empty()).then_some(NeedsYouDecision { raise, clear })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::{RailsHostStatus, RailsTerminal};
    use serde_json::json;

    fn k(h: &str, t: &str) -> Key {
        (h.into(), t.into())
    }

    fn host(id: &str, terms: &[(&str, RailsTerminalState)]) -> RailsHost {
        RailsHost {
            host_id: id.into(),
            status: RailsHostStatus::Online,
            reported_at: None,
            protocol_version: None,
            terminals: terms.iter().map(|(t, s)| RailsTerminal { id: (*t).into(), state: *s }).collect(),
        }
    }

    #[test]
    fn parses_ids_only_events() {
        assert_eq!(parse(&json!({"type": "needs_you", "host_id": 12, "terminal_id": "t1"})), Some(Event::Raise(k("12", "t1"))));
        assert_eq!(parse(&json!({"type": "needs_you.cleared", "host_id": "12", "terminal_id": "t1"})), Some(Event::Clear(k("12", "t1"))));
        assert_eq!(parse(&json!({"event": "needs-you:cleared", "host_id": "12", "terminal_id": "t1"})), Some(Event::Clear(k("12", "t1"))));
        assert_eq!(parse(&json!({"type": "needs_you", "host_id": 12})), None);
        assert_eq!(parse(&json!({"type": "needs_you", "terminal_id": "t1", "host_id": ""})), None);
        assert_eq!(parse(&json!({"type": "notification_created", "id": 1, "host_id": 1, "terminal_id": "t"})), None);
    }

    #[test]
    fn notice_text_is_fixed_unless_the_name_is_known() {
        let mut s = NeedsYouState::default();
        let d = s.apply_event(Event::Raise(k("12", "t1")));
        assert_eq!(d.raise[0].headline, "A Terminal needs you");
        assert_eq!((d.raise[0].tag.as_str(), d.raise[0].group.as_str()), ("needs-you-12-t1", "needs-you-host-12"));
        s.set_name("12".into(), "t1".into(), Some(" claude ".into()));
        assert_eq!(s.apply_event(Event::Raise(k("12", "t1"))).raise[0].headline, "claude needs you");
        s.set_name("12".into(), "t1".into(), None);
        assert_eq!(s.apply_event(Event::Raise(k("12", "t1"))).raise[0].headline, "A Terminal needs you");
    }

    #[test]
    fn catch_up_raises_new_clears_gone_and_skips_already_raised() {
        let mut s = NeedsYouState::default();
        let ny = RailsTerminalState::NeedsYou;
        let hosts = vec![host("1", &[("a", ny), ("b", RailsTerminalState::Working)]), host("2", &[("c", ny)])];
        let d = s.catch_up(&hosts).unwrap();
        assert_eq!(d.raise.iter().map(|n| n.tag.as_str()).collect::<Vec<_>>(), ["needs-you-1-a", "needs-you-2-c"]);
        assert!(d.clear.is_empty());
        assert_eq!(s.catch_up(&hosts), None);
        let hosts = vec![host("1", &[("a", RailsTerminalState::Idle)]), host("2", &[("c", ny), ("d", ny)])];
        let d = s.catch_up(&hosts).unwrap();
        assert_eq!(d.raise.iter().map(|n| n.tag.as_str()).collect::<Vec<_>>(), ["needs-you-2-d"]);
        assert_eq!(d.clear.iter().map(|n| n.tag.as_str()).collect::<Vec<_>>(), ["needs-you-1-a"]);
    }

    #[test]
    fn the_focused_terminal_raises_nothing_live_or_on_catch_up() {
        let mut s = NeedsYouState::default();
        let ny = RailsTerminalState::NeedsYou;
        s.set_focused(Some(("1".into(), "a".into())));
        // Live: suppressed; other Terminals and other Hosts' same id still raise.
        assert!(s.apply_event(Event::Raise(k("1", "a"))).is_empty());
        assert_eq!(s.apply_event(Event::Raise(k("1", "b"))).raise.len(), 1);
        assert_eq!(s.apply_event(Event::Raise(k("2", "a"))).raise.len(), 1);
        // Catch-up skips it too.
        let mut s2 = NeedsYouState::default();
        s2.set_focused(Some(("1".into(), "a".into())));
        let d = s2.catch_up(&[host("1", &[("a", ny), ("b", ny)])]).unwrap();
        assert_eq!(d.raise.iter().map(|n| n.tag.as_str()).collect::<Vec<_>>(), ["needs-you-1-b"]);
        // A clear still goes out for the focused Terminal.
        assert_eq!(s.apply_event(Event::Clear(k("1", "a"))).clear.len(), 1);
    }

    #[test]
    fn clearing_focus_does_not_retro_raise_but_a_new_event_does() {
        let mut s = NeedsYouState::default();
        let ny = RailsTerminalState::NeedsYou;
        s.set_focused(Some(("1".into(), "a".into())));
        assert!(s.apply_event(Event::Raise(k("1", "a"))).is_empty());
        s.set_focused(None);
        assert_eq!(s.catch_up(&[host("1", &[("a", ny)])]), None);
        assert_eq!(s.apply_event(Event::Raise(k("1", "a"))).raise.len(), 1);
        // Catch-up while focused also counts as seen.
        let mut s = NeedsYouState::default();
        s.set_focused(Some(("1".into(), "a".into())));
        assert_eq!(s.catch_up(&[host("1", &[("a", ny)])]), None);
        s.set_focused(None);
        assert_eq!(s.catch_up(&[host("1", &[("a", ny)])]), None);
    }

    #[test]
    fn moving_focus_suppresses_only_the_new_terminal() {
        let mut s = NeedsYouState::default();
        s.set_focused(Some(("1".into(), "a".into())));
        s.set_focused(Some(("1".into(), "b".into())));
        assert_eq!(s.apply_event(Event::Raise(k("1", "a"))).raise.len(), 1);
        assert!(s.apply_event(Event::Raise(k("1", "b"))).is_empty());
    }
}
