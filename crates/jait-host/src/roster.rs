//! The Host's in-memory roster: one [`RosterEntry`] per Terminal, a revision
//! counter, and delta broadcasting.
//!
//! The store (`store::terminals`) holds what survives a restart (name, Tab,
//! cwd, order); the roster holds what only exists while the Host runs (state,
//! Busy, Input holder). At start every stored Terminal is `Stopped`
//! (ADR 0007: screens live only in memory).
//!
//! Every mutation that changes something bumps the revision by one and
//! broadcasts one `Event::RosterDelta` to all clients, while the roster lock is
//! held, so clients see deltas in revision order. A mutation that changes
//! nothing bumps and broadcasts nothing. The lock is brief and sync: never
//! `.await` inside a closure passed here.
//!
//! ```ignore
//! ctx.roster.update("t1", |e| e.state = TerminalState::Idle);   // one change
//! ctx.roster.change(|b| { b.upsert(entry); b.remove("old"); }); // one delta, one revision
//! ```

use std::sync::Mutex;

use jait_proto::control::{EndedReason, Event, Revision, RosterEntry, RosterResult, TerminalState};
use rusqlite::Connection;
use tokio::sync::broadcast;

use crate::store::{runs, terminals};

/// The first revision a fresh Host reports.
pub const FIRST_REVISION: Revision = 1;

pub struct Roster {
    inner: Mutex<Inner>,
    events: broadcast::Sender<Event>,
}

struct Inner {
    revision: Revision,
    /// Roster order: Tab, then position within the Tab (as loaded); new
    /// Terminals are appended.
    entries: Vec<RosterEntry>,
}

/// Collects the changes of one [`Roster::change`] call into a single delta.
#[derive(Default)]
pub struct Batch {
    upserted: Vec<RosterEntry>,
    removed: Vec<String>,
}

/// A stored Terminal as a roster entry: `Stopped`, not busy, nobody typing.
pub fn stopped_entry(r: &terminals::TerminalRecord) -> RosterEntry {
    RosterEntry {
        terminal_id: r.id.clone(),
        name: r.name.clone(),
        tab_id: Some(r.tab_id.clone()),
        state: TerminalState::Stopped,
        busy: false,
        input_holder: None,
        ended: None,
        need: None,
        sidebar: None,
        position: r.position.max(0) as u32,
    }
}

impl Roster {
    /// Build the roster from the store: every Terminal `Stopped`.
    pub fn load(conn: &Connection, events: broadcast::Sender<Event>) -> rusqlite::Result<Roster> {
        let crashed = runs::crashed(conn)?;
        let entries = terminals::list(conn)?
            .iter()
            .map(|r| {
                let mut e = stopped_entry(r);
                if crashed.contains(&r.id) {
                    e.ended = Some(EndedReason::HostCrashed);
                }
                e
            })
            .collect();
        Ok(Roster::with_entries(entries, events))
    }

    /// A roster with the given entries (tests, or callers that already loaded).
    pub fn with_entries(entries: Vec<RosterEntry>, events: broadcast::Sender<Event>) -> Roster {
        Roster { inner: Mutex::new(Inner { revision: FIRST_REVISION, entries }), events }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The whole roster and its revision, consistent with each other.
    pub fn snapshot(&self) -> RosterResult {
        let g = self.lock();
        RosterResult { revision: g.revision, terminals: g.entries.clone() }
    }

    pub fn revision(&self) -> Revision {
        self.lock().revision
    }

    pub fn get(&self, terminal_id: &str) -> Option<RosterEntry> {
        self.lock().entries.iter().find(|e| e.terminal_id == terminal_id).cloned()
    }

    /// Add or replace an entry (replaced in place, new ones appended).
    /// Returns the current revision.
    pub fn upsert(&self, entry: RosterEntry) -> Revision {
        self.change(|b| b.upsert(entry))
    }

    /// Edit an entry in place (its `terminal_id` cannot change). `None` when the
    /// Terminal is not in the roster. Returns the current revision (unchanged if
    /// `f` changed nothing).
    pub fn update(&self, terminal_id: &str, f: impl FnOnce(&mut RosterEntry)) -> Option<Revision> {
        let mut g = self.lock();
        let i = g.entries.iter().position(|e| e.terminal_id == terminal_id)?;
        let before = g.entries[i].clone();
        f(&mut g.entries[i]);
        g.entries[i].terminal_id = before.terminal_id.clone();
        if g.entries[i] != before {
            let changed = g.entries[i].clone();
            self.publish(&mut g, vec![changed], vec![]);
        }
        Some(g.revision)
    }

    /// Let `f` edit every entry in place, under one lock: one revision and one
    /// delta carrying only the entries that changed (none = nothing sent).
    /// `f` cannot change an entry's `terminal_id`.
    pub fn modify(&self, mut f: impl FnMut(&mut RosterEntry)) -> Revision {
        let mut g = self.lock();
        let mut changed = Vec::new();
        for e in g.entries.iter_mut() {
            let before = e.clone();
            f(e);
            e.terminal_id = before.terminal_id.clone();
            if *e != before {
                changed.push(e.clone());
            }
        }
        if changed.is_empty() {
            return g.revision;
        }
        self.publish(&mut g, changed, vec![]);
        g.revision
    }

    /// Remove an entry. `None` when it was not there.
    pub fn remove(&self, terminal_id: &str) -> Option<Revision> {
        let mut g = self.lock();
        let i = g.entries.iter().position(|e| e.terminal_id == terminal_id)?;
        g.entries.remove(i);
        self.publish(&mut g, vec![], vec![terminal_id.to_string()]);
        Some(g.revision)
    }

    /// Apply several changes as one revision and one delta (removals first,
    /// then upserts). Returns the current revision (unchanged if nothing changed).
    pub fn change(&self, f: impl FnOnce(&mut Batch)) -> Revision {
        let mut batch = Batch::default();
        f(&mut batch);
        let mut g = self.lock();
        let (mut up, mut rm): (Vec<RosterEntry>, Vec<String>) = (Vec::new(), Vec::new());
        for id in batch.removed {
            if let Some(i) = g.entries.iter().position(|e| e.terminal_id == id) {
                g.entries.remove(i);
                rm.push(id);
            }
        }
        for e in batch.upserted {
            match g.entries.iter().position(|x| x.terminal_id == e.terminal_id) {
                Some(i) if g.entries[i] == e => continue,
                Some(i) => g.entries[i] = e.clone(),
                None => g.entries.push(e.clone()),
            }
            rm.retain(|id| *id != e.terminal_id);
            up.retain(|x| x.terminal_id != e.terminal_id);
            up.push(e);
        }
        if up.is_empty() && rm.is_empty() {
            return g.revision;
        }
        self.publish(&mut g, up, rm);
        g.revision
    }

    /// Apply a new Tab/order for Terminals as `(terminal_id, tab_id, position)`
    /// (from the store after a reorder or move). One revision and one delta
    /// carrying only the entries that changed; the roster is kept in Tab then
    /// position order. Returns the current revision (unchanged if nothing differs).
    pub fn reposition(&self, places: &[(String, String, u32)]) -> Revision {
        let mut g = self.lock();
        let mut changed = Vec::new();
        for (id, tab, pos) in places {
            if let Some(e) = g.entries.iter_mut().find(|e| e.terminal_id == *id) {
                if e.tab_id.as_deref() != Some(tab.as_str()) || e.position != *pos {
                    e.tab_id = Some(tab.clone());
                    e.position = *pos;
                    changed.push(e.clone());
                }
            }
        }
        if changed.is_empty() {
            return g.revision;
        }
        g.entries.sort_by(|a, b| (&a.tab_id, a.position).cmp(&(&b.tab_id, b.position)));
        self.publish(&mut g, changed, vec![]);
        g.revision
    }

    /// Bump the revision and broadcast the delta. Caller holds the lock.
    fn publish(&self, g: &mut Inner, upserted: Vec<RosterEntry>, removed: Vec<String>) {
        g.revision += 1;
        let _ = self.events.send(Event::RosterDelta { revision: g.revision, upserted, removed });
    }
}

impl Batch {
    pub fn upsert(&mut self, entry: RosterEntry) {
        self.upserted.push(entry);
    }

    pub fn remove(&mut self, terminal_id: impl Into<String>) {
        self.removed.push(terminal_id.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: Some("tab".into()),
            state: TerminalState::Stopped,
            busy: false,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    fn roster() -> (Roster, broadcast::Receiver<Event>) {
        let (tx, rx) = broadcast::channel(16);
        (Roster::with_entries(vec![entry("a")], tx), rx)
    }

    #[test]
    fn a_change_bumps_the_revision_and_broadcasts_one_delta() {
        let (r, mut rx) = roster();
        let rev = r.update("a", |e| e.state = TerminalState::Idle).unwrap();
        assert_eq!(rev, FIRST_REVISION + 1);
        match rx.try_recv().unwrap() {
            Event::RosterDelta { revision, upserted, removed } => {
                assert_eq!(revision, rev);
                assert_eq!(upserted[0].state, TerminalState::Idle);
                assert!(removed.is_empty());
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_no_op_changes_nothing() {
        let (r, mut rx) = roster();
        assert_eq!(r.update("a", |_| {}), Some(FIRST_REVISION));
        assert_eq!(r.upsert(entry("a")), FIRST_REVISION);
        assert!(r.update("zzz", |_| {}).is_none());
        assert!(r.remove("zzz").is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_batch_is_one_revision() {
        let (r, mut rx) = roster();
        let rev = r.change(|b| {
            b.upsert(entry("b"));
            b.upsert(entry("c"));
            b.remove("a");
        });
        assert_eq!(rev, FIRST_REVISION + 1);
        match rx.try_recv().unwrap() {
            Event::RosterDelta { upserted, removed, .. } => {
                assert_eq!(upserted.len(), 2);
                assert_eq!(removed, vec!["a".to_string()]);
            }
            e => panic!("{e:?}"),
        }
        assert!(rx.try_recv().is_err());
        let ids: Vec<_> = r.snapshot().terminals.into_iter().map(|e| e.terminal_id).collect();
        assert_eq!(ids, ["b", "c"]);
    }

    #[test]
    fn remove_then_snapshot() {
        let (r, mut rx) = roster();
        assert_eq!(r.remove("a"), Some(FIRST_REVISION + 1));
        assert!(
            matches!(rx.try_recv().unwrap(), Event::RosterDelta { removed, .. } if removed == ["a"])
        );
        assert!(r.snapshot().terminals.is_empty());
    }
}
