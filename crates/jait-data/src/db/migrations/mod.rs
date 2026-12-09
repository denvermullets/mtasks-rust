use rusqlite::{Connection, Result};
use std::collections::HashSet;

mod shared;

pub use shared::SHARED;

/// One schema step.
/// Lists of these are supplied by the shared crate and by each app.
#[derive(Debug)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub up: &'static str,
}

/// Migrations that rebuild a table other tables reference. They must run with
/// `PRAGMA foreign_keys=OFF`, which is a no-op inside a transaction, so `run`
/// toggles it around the transaction.
const FK_OFF_MIGRATIONS: &[u32] = &[15, 20];

/// Run the shared list plus the app-supplied list.
pub fn run(conn: &Connection, extra: &[Migration]) -> Result<()> {
    run_with(conn, shared::SHARED, extra)
}

/// The one runner: applies `shared` plus the app-supplied `extra` list in
/// version order against the one `schema_migrations` table.
pub fn run_with(conn: &Connection, shared: &[Migration], extra: &[Migration]) -> Result<()> {
    let mut all: Vec<&Migration> = shared.iter().chain(extra.iter()).collect();
    all.sort_by_key(|m| m.version);
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;

    bootstrap_legacy(conn)?;

    let applied: HashSet<u32> = {
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0).map(|v| v as u32))?;
        rows.collect::<Result<_>>()?
    };

    for migration in all {
        if applied.contains(&migration.version) {
            continue;
        }
        let fk_off = FK_OFF_MIGRATIONS.contains(&migration.version);
        let fk_was_on: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        let toggle_fk = fk_off && fk_was_on == 1;
        if toggle_fk {
            conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
        }
        let tx = conn.unchecked_transaction()?;
        if let Err(e) = tx.execute_batch(migration.up) {
            drop(tx);
            if toggle_fk {
                conn.execute_batch("PRAGMA foreign_keys=ON;")?;
            }
            return Err(e);
        }
        let now = crate::db::now_iso();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![migration.version as i64, &now],
        )?;
        tx.commit()?;
        if toggle_fk {
            conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        }
        eprintln!(
            "Applied migration v{} ({})",
            migration.version, migration.name
        );
    }

    Ok(())
}

fn bootstrap_legacy(conn: &Connection) -> Result<()> {
    let migrations_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })?;
    if migrations_count > 0 {
        return Ok(());
    }

    let teams_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='teams'",
        [],
        |row| row.get(0),
    )?;
    if teams_exists == 0 {
        return Ok(());
    }

    let now = crate::db::now_iso();
    conn.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
        rusqlite::params![&now],
    )?;
    Ok(())
}

