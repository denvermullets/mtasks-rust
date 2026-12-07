//! The roster the app holds for the Host's Terminals: a full copy on connect,
//! then deltas applied by revision. Plain data, no I/O, so it is unit-tested.
//!
//! Revisions are contiguous: a delta is `current + 1`. A delta at or below the
//! current revision is already in (ignored); one past `current + 1` means a
//! delta was missed, and the owner re-fetches the whole roster (`Call::List`).

use jait_proto::control::{Revision, RosterEntry, RosterResult};

/// What applying an update did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// The roster changed: redraw.
    Changed,
    /// Nothing differs (stale revision, or an identical state): no redraw.
    Unchanged,
    /// A delta was skipped; the roster is untouched and must be re-fetched.
    Gap,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostRoster {
    /// 0 until the first full roster arrives.
    revision: Revision,
    loaded: bool,
    /// Kept from a connection that ended (JRST-876): shown until the next full
    /// roster, which replaces it whatever its revision (a restarted Host counts
    /// from the start again).
    stale: bool,
    entries: Vec<RosterEntry>,
}

impl HostRoster {
    /// Whether a full roster has been received yet.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Terminals in the Host's order.
    pub fn entries(&self) -> &[RosterEntry] {
        &self.entries
    }

    pub fn get(&self, terminal_id: &str) -> Option<&RosterEntry> {
        self.entries.iter().find(|e| e.terminal_id == terminal_id)
    }

    /// Terminals on one Tab, in the Tab's order (`position`; ties keep the Host's order).
    #[cfg(test)]
    pub fn for_tab<'a>(&'a self, tab_id: &'a str) -> impl Iterator<Item = &'a RosterEntry> {
        let mut v: Vec<&RosterEntry> = self.entries.iter().filter(|e| e.tab_id.as_deref() == Some(tab_id)).collect();
        v.sort_by_key(|e| e.position);
        v.into_iter()
    }

    /// Replace everything with a full roster. A full roster older than what is
    /// held is ignored.
    pub fn apply_full(&mut self, revision: Revision, terminals: Vec<RosterEntry>) -> Applied {
        if self.loaded && !self.stale && revision < self.revision {
            return Applied::Unchanged;
        }
        self.stale = false;
        let same = self.loaded && terminals == self.entries;
        self.loaded = true;
        self.revision = revision;
        if same {
            return Applied::Unchanged;
        }
        self.entries = terminals;
        Applied::Changed
    }

    /// The connection ended: keep showing these entries, but their revisions
    /// say nothing about the next connection's.
    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    pub fn apply_result(&mut self, r: RosterResult) -> Applied {
        self.apply_full(r.revision, r.terminals)
    }

    /// Apply the changes at `revision`: removals first, then upserts (replace
    /// in place, or append). Before the first full roster there is nothing to
    /// apply a delta to, which counts as a gap.
    pub fn apply_delta(&mut self, revision: Revision, upserted: Vec<RosterEntry>, removed: &[String]) -> Applied {
        if !self.loaded || self.stale {
            return Applied::Gap;
        }
        if revision <= self.revision {
            return Applied::Unchanged;
        }
        if revision > self.revision + 1 {
            return Applied::Gap;
        }
        self.revision = revision;
        let before = self.entries.len();
        self.entries.retain(|e| !removed.contains(&e.terminal_id));
        let mut changed = self.entries.len() != before;
        for entry in upserted {
            match self.entries.iter_mut().find(|e| e.terminal_id == entry.terminal_id) {
                Some(slot) if *slot == entry => {}
                Some(slot) => {
                    *slot = entry;
                    changed = true;
                }
                None => {
                    self.entries.push(entry);
                    changed = true;
                }
            }
        }
        if changed { Applied::Changed } else { Applied::Unchanged }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::TerminalState;

    fn entry(id: &str, state: TerminalState) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: Some("tab-1".into()),
            state,
            busy: false,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    fn loaded() -> HostRoster {
        let mut r = HostRoster::default();
        r.apply_full(5, vec![entry("a", TerminalState::Idle), entry("b", TerminalState::Idle)]);
        r
    }

    #[test]
    fn starts_unloaded_and_a_delta_is_a_gap() {
        let mut r = HostRoster::default();
        assert!(!r.is_loaded());
        assert_eq!(r.apply_delta(1, vec![], &[]), Applied::Gap);
    }

    #[test]
    fn full_replaces_everything() {
        let mut r = loaded();
        assert_eq!(r.apply_full(9, vec![entry("c", TerminalState::Working)]), Applied::Changed);
        assert_eq!(r.revision(), 9);
        assert_eq!(r.entries().len(), 1);
        assert!(r.get("a").is_none());
    }

    #[test]
    fn identical_full_is_unchanged_and_older_full_is_ignored() {
        let mut r = loaded();
        let same = r.entries().to_vec();
        assert_eq!(r.apply_full(5, same), Applied::Unchanged);
        assert_eq!(r.apply_full(3, vec![]), Applied::Unchanged);
        assert_eq!(r.entries().len(), 2);
    }

    #[test]
    fn delta_upserts_in_place_appends_and_removes() {
        let mut r = loaded();
        let out = r.apply_delta(
            6,
            vec![entry("a", TerminalState::NeedsYou), entry("c", TerminalState::Idle)],
            &["b".to_string()],
        );
        assert_eq!(out, Applied::Changed);
        assert_eq!(r.revision(), 6);
        let ids: Vec<_> = r.entries().iter().map(|e| e.terminal_id.as_str()).collect();
        assert_eq!(ids, ["a", "c"]);
        assert_eq!(r.get("a").unwrap().state, TerminalState::NeedsYou);
    }

    #[test]
    fn stale_delta_is_ignored() {
        let mut r = loaded();
        assert_eq!(r.apply_delta(5, vec![entry("a", TerminalState::Working)], &[]), Applied::Unchanged);
        assert_eq!(r.apply_delta(2, vec![], &["a".to_string()]), Applied::Unchanged);
        assert_eq!(r.get("a").unwrap().state, TerminalState::Idle);
    }

    #[test]
    fn skipped_delta_is_a_gap_and_changes_nothing() {
        let mut r = loaded();
        assert_eq!(r.apply_delta(7, vec![], &["a".to_string()]), Applied::Gap);
        assert_eq!(r.revision(), 5);
        assert!(r.get("a").is_some());
    }

    #[test]
    fn delta_that_changes_nothing_still_advances_the_revision_without_a_redraw() {
        let mut r = loaded();
        assert_eq!(r.apply_delta(6, vec![entry("a", TerminalState::Idle)], &["zzz".to_string()]), Applied::Unchanged);
        assert_eq!(r.revision(), 6);
    }

    #[test]
    fn for_tab_filters_in_order() {
        let mut r = loaded();
        let mut other = entry("c", TerminalState::Idle);
        other.tab_id = Some("tab-2".into());
        r.apply_delta(6, vec![other], &[]);
        let ids: Vec<_> = r.for_tab("tab-1").map(|e| e.terminal_id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
    }
}
