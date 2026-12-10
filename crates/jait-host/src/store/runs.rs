//! Which Terminals are Open, durably, so a crash can be told from a clean
//! exit (ADR 0008, JRST-844).
//!
//! One row per Terminal that is Open (`open`) or that the Host's crash ended
//! (`crashed`); Stopped Terminals have no row. Rows are written only on
//! transitions, in one transaction per batch.
//!
//! - [`mark_open`] / [`mark_stopped`]: called when a Terminal starts or stops.
//!   Opening also clears a crash mark (starting a marked Terminal).
//! - [`recover_after_crash`]: at Host start, rows still `open` mean the last
//!   Host died without a clean exit; they become `crashed`.
//! - [`clear_open`]: on a clean exit, so the next start finds nothing.

use std::collections::HashSet;

use rusqlite::{params, Connection, Result};

pub(super) const MIGRATION_SQL: &str = "CREATE TABLE terminal_runs (
    terminal_id TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('open', 'crashed'))
);";

/// Record these Terminals as Open (one transaction). Clears any crash mark.
pub fn mark_open(conn: &Connection, ids: &[&str]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for id in ids {
        tx.execute(
            "INSERT INTO terminal_runs (terminal_id, status) VALUES (?1, 'open')
             ON CONFLICT(terminal_id) DO UPDATE SET status = 'open' WHERE status != 'open'",
            params![id],
        )?;
    }
    tx.commit()
}

/// Record these Terminals as Stopped (one transaction). Drops the row, and
/// with it any crash mark.
pub fn mark_stopped(conn: &Connection, ids: &[&str]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for id in ids {
        tx.execute("DELETE FROM terminal_runs WHERE terminal_id = ?1", params![id])?;
    }
    tx.commit()
}

/// Host start: whatever is still `open` was open when the last Host died.
/// Turn those into `crashed` marks. Returns how many.
pub fn recover_after_crash(conn: &Connection) -> Result<usize> {
    conn.execute("UPDATE terminal_runs SET status = 'crashed' WHERE status = 'open'", [])
}

/// Clean exit: forget the Open set (those Terminals end normally).
pub fn clear_open(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM terminal_runs WHERE status = 'open'", []).map(|_| ())
}

/// Terminals marked as ended by a crash.
pub fn crashed(conn: &Connection) -> Result<HashSet<String>> {
    conn.prepare("SELECT terminal_id FROM terminal_runs WHERE status = 'crashed'")?
        .query_map([], |r| r.get(0))?
        .collect()
}

/// Terminals recorded as Open right now.
pub fn open(conn: &Connection) -> Result<HashSet<String>> {
    conn.prepare("SELECT terminal_id FROM terminal_runs WHERE status = 'open'")?
        .query_map([], |r| r.get(0))?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        store::migrate(&c).unwrap();
        c
    }

    #[test]
    fn open_then_crash_marks_only_the_open_ones() {
        let c = db();
        mark_open(&c, &["a", "b", "c"]).unwrap();
        mark_stopped(&c, &["c"]).unwrap();
        assert_eq!(recover_after_crash(&c).unwrap(), 2);
        assert_eq!(crashed(&c).unwrap(), HashSet::from(["a".into(), "b".into()]));
        assert!(open(&c).unwrap().is_empty());
    }

    #[test]
    fn clean_exit_leaves_no_marks() {
        let c = db();
        mark_open(&c, &["a"]).unwrap();
        clear_open(&c).unwrap();
        assert_eq!(recover_after_crash(&c).unwrap(), 0);
        assert!(crashed(&c).unwrap().is_empty());
    }

    #[test]
    fn starting_clears_the_mark_and_marks_survive_restarts() {
        let c = db();
        mark_open(&c, &["a", "b"]).unwrap();
        recover_after_crash(&c).unwrap();
        recover_after_crash(&c).unwrap();
        assert_eq!(crashed(&c).unwrap().len(), 2);
        mark_open(&c, &["a"]).unwrap();
        assert_eq!(crashed(&c).unwrap(), HashSet::from(["b".into()]));
        assert_eq!(open(&c).unwrap(), HashSet::from(["a".into()]));
        // a clean exit does not erase the other Terminal's crash mark
        clear_open(&c).unwrap();
        assert_eq!(crashed(&c).unwrap(), HashSet::from(["b".into()]));
    }
}
