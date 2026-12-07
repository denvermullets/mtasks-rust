//! Which Host Terminals the app streams (ADR 0011, JRST-821): only those in
//! the active Tab's visible Panes. Plain; the app turns each [`Op`] into a
//! call and applies it to the mirrors.

/// What the app holds for one Terminal's mirror.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Have {
    /// The Host is sending this Terminal's stream to us.
    pub attached: bool,
    /// The mirror failed (bad snapshot) and must start over.
    pub broken: bool,
    /// Resume point; `None` before a snapshot (or while waiting for one).
    pub last_seq: Option<u64>,
}

/// A Terminal in a visible Pane that the Host knows.
#[derive(Debug, Clone, Copy)]
pub struct Want<'a> {
    pub id: &'a str,
    /// The Host runs it now (not Stopped). Resume only works on those.
    pub open: bool,
    pub have: Option<Have>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Fresh mirror, full snapshot (starts a Stopped Terminal).
    Attach(String),
    /// Keep the mirror, replay what it missed after `last_seq`.
    Resume { id: String, last_seq: u64 },
    /// Hidden now: stop the stream, keep the mirror for a later resume.
    Detach(String),
}

/// The calls that bring the attachments to exactly `wanted`. `attached` is
/// every id currently attached. Idempotent: applying the ops and planning
/// again gives nothing.
pub fn plan(wanted: &[Want], attached: &[&str]) -> Vec<Op> {
    let mut ops = Vec::new();
    for id in attached {
        if !wanted.iter().any(|w| w.id == *id) {
            ops.push(Op::Detach((*id).to_string()));
        }
    }
    for w in wanted {
        let id = w.id.to_string();
        match w.have {
            None => ops.push(Op::Attach(id)),
            Some(h) if h.broken => ops.push(Op::Attach(id)),
            Some(h) if h.attached => {}
            Some(h) => match h.last_seq {
                Some(last_seq) if w.open => ops.push(Op::Resume { id, last_seq }),
                _ => ops.push(Op::Attach(id)),
            },
        }
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have(attached: bool, last_seq: Option<u64>) -> Option<Have> {
        Some(Have { attached, broken: false, last_seq })
    }

    fn want(id: &str, open: bool, have: Option<Have>) -> Want<'_> {
        Want { id, open, have }
    }

    #[test]
    fn a_new_visible_terminal_is_attached() {
        assert_eq!(plan(&[want("a", true, None)], &[]), vec![Op::Attach("a".into())]);
    }

    #[test]
    fn an_attached_visible_terminal_is_left_alone() {
        assert!(plan(&[want("a", true, have(true, Some(4)))], &["a"]).is_empty());
    }

    #[test]
    fn hidden_terminals_are_detached_once() {
        assert_eq!(plan(&[], &["a", "b"]), vec![Op::Detach("a".into()), Op::Detach("b".into())]);
        assert!(plan(&[], &[]).is_empty(), "already detached costs nothing");
    }

    #[test]
    fn coming_back_resumes_from_the_mirror() {
        let w = want("a", true, have(false, Some(9)));
        assert_eq!(plan(&[w], &[]), vec![Op::Resume { id: "a".into(), last_seq: 9 }]);
    }

    #[test]
    fn a_mirror_without_a_snapshot_or_a_stopped_terminal_attaches() {
        assert_eq!(plan(&[want("a", true, have(false, None))], &[]), vec![Op::Attach("a".into())]);
        assert_eq!(plan(&[want("a", false, have(false, Some(3)))], &[]), vec![Op::Attach("a".into())]);
    }

    #[test]
    fn a_broken_mirror_starts_over_even_when_attached() {
        let h = Some(Have { attached: true, broken: true, last_seq: Some(2) });
        assert_eq!(plan(&[want("a", true, h)], &["a"]), vec![Op::Attach("a".into())]);
    }

    #[test]
    fn a_tab_switch_detaches_the_old_and_resumes_the_new() {
        let wanted = [want("new", true, have(false, Some(7)))];
        assert_eq!(
            plan(&wanted, &["old"]),
            vec![Op::Detach("old".into()), Op::Resume { id: "new".into(), last_seq: 7 }]
        );
    }
}
