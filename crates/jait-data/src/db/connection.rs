use rusqlite::{Connection, Result};
use std::path::Path;

use super::migrations::{self, Migration};

/// Open (creating and migrating) the database at `path`. The caller owns
/// path resolution; the db layer never looks one up. `extra` is the app's own
/// migration list, run after the shared one.
pub fn open_at(path: &Path, extra: &[Migration]) -> Result<Connection> {
    // Parallel tests share one fresh database, so migrate one at a time.
    #[cfg(test)]
    static MIGRATING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[cfg(test)]
    let _migrating = MIGRATING.lock().unwrap_or_else(|e| e.into_inner());

    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    migrations::run(&conn, extra)?;
    Ok(conn)
}

pub fn seed_default_data(conn: &Connection) -> Result<()> {
    let count: i32 = conn.query_row("SELECT COUNT(*) FROM teams", [], |row| row.get(0))?;
    if count > 0 {
        return Ok(());
    }

    let now = crate::db::now_iso();
    let team_id = uuid::Uuid::new_v4().to_string();

    conn.execute(
        "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![team_id, "My Project", "PROJ", &now, &now],
    )?;

    let lanes = [
        ("Backlog", "#6B7280", 0),
        ("In Progress", "#3B82F6", 1),
        ("Done", "#10B981", 2),
        ("Canceled", "#EF4444", 3),
    ];

    for (name, color, position) in &lanes {
        let lane_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO lanes (id, name, color, position, team_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![lane_id, name, color, position, team_id, &now, &now],
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn open_at_creates_and_migrates_a_database_at_the_given_path() {
        let dir = std::env::temp_dir().join(format!("mtasks-open-at-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("custom.db");
        let conn = open_at(&path, &[]).unwrap();
        assert!(path.exists());
        let n: i32 = conn.query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }
}
