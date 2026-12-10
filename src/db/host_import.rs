//! Whether the Terminal Host confirmed the one-time import of this app's
//! `terminal_records` (JRST-818, ADR 0007). Once it has, the app never
//! writes `terminal_records` again: a downgrade then sees the old table as
//! it was at import. Local only, never enqueued to sync_queue.

use rusqlite::{params, Connection, Result};

/// Has the Host confirmed the import?
pub fn is_confirmed(conn: &Connection) -> Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM host_import WHERE id = 1)", [], |r| r.get(0))
}

/// Record that the Host confirmed the import. Repeating does nothing.
pub fn confirm(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO host_import (id, confirmed_at) VALUES (1, ?1)",
        params![chrono::Utc::now().format(super::TS_FORMAT).to_string()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfirmed_until_confirmed_and_confirming_twice_is_fine() {
        let c = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&c).unwrap();
        assert!(!is_confirmed(&c).unwrap());
        confirm(&c).unwrap();
        confirm(&c).unwrap();
        assert!(is_confirmed(&c).unwrap());
    }
}
