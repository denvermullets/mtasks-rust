//! The optional working directory each team's new Terminals start in. A local
//! table only: nothing here is ever enqueued for Data sync. A directory that
//! no longer exists is handled where a shell starts (it falls back to home),
//! not here, so the stored path survives a drive being unplugged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, Result};

/// Remember `dir` for `team_id`, replacing any earlier one.
pub fn set(conn: &Connection, team_id: &str, dir: &Path) -> Result<()> {
    conn.execute(
        "INSERT INTO team_terminal_dirs (team_id, path) VALUES (?1, ?2)
         ON CONFLICT(team_id) DO UPDATE SET path = excluded.path",
        params![team_id, dir.to_string_lossy()],
    )?;
    Ok(())
}

/// Forget the team's directory; its new shells start in home again.
pub fn clear(conn: &Connection, team_id: &str) -> Result<()> {
    conn.execute("DELETE FROM team_terminal_dirs WHERE team_id = ?1", params![team_id])?;
    Ok(())
}

/// Every team's directory, by team id.
pub fn all(conn: &Connection) -> Result<HashMap<String, PathBuf>> {
    let mut stmt = conn.prepare("SELECT team_id, path FROM team_terminal_dirs")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, PathBuf::from(r.get::<_, String>(1)?))))?;
    rows.collect()
}

/// Remember `dir` for the project's new Terminals, replacing any earlier one.
pub fn set_project(conn: &Connection, project_id: &str, dir: &Path) -> Result<()> {
    conn.execute(
        "INSERT INTO project_terminal_dirs (project_id, path) VALUES (?1, ?2)
         ON CONFLICT(project_id) DO UPDATE SET path = excluded.path",
        params![project_id, dir.to_string_lossy()],
    )?;
    Ok(())
}

/// Forget the project's directory; its new shells start in the team's again.
pub fn clear_project(conn: &Connection, project_id: &str) -> Result<()> {
    conn.execute("DELETE FROM project_terminal_dirs WHERE project_id = ?1", params![project_id])?;
    Ok(())
}

/// Every project's directory, by project id.
pub fn all_projects(conn: &Connection) -> Result<HashMap<String, PathBuf>> {
    let mut stmt = conn.prepare("SELECT project_id, path FROM project_terminal_dirs")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, PathBuf::from(r.get::<_, String>(1)?))))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{migrations, sync_queue};

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    fn team(conn: &Connection, id: &str) {
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES (?1, ?1, ?1, 'x', 'x')",
            params![id],
        )
        .unwrap();
    }

    #[test]
    fn a_directory_round_trips_and_setting_again_replaces_it() {
        let c = mem();
        team(&c, "t1");
        assert!(all(&c).unwrap().is_empty());
        set(&c, "t1", Path::new("/work/api")).unwrap();
        set(&c, "t1", Path::new("/work/web")).unwrap();
        assert_eq!(all(&c).unwrap().get("t1"), Some(&PathBuf::from("/work/web")));
        clear(&c, "t1").unwrap();
        assert!(all(&c).unwrap().is_empty());
    }

    #[test]
    fn a_project_directory_round_trips_apart_from_the_teams() {
        let c = mem();
        team(&c, "t1");
        set(&c, "t1", Path::new("/work")).unwrap();
        set_project(&c, "p1", Path::new("/work/api")).unwrap();
        set_project(&c, "p1", Path::new("/work/web")).unwrap();
        assert_eq!(all_projects(&c).unwrap().get("p1"), Some(&PathBuf::from("/work/web")));
        assert_eq!(all(&c).unwrap().get("t1"), Some(&PathBuf::from("/work")));
        clear_project(&c, "p1").unwrap();
        assert!(all_projects(&c).unwrap().is_empty());
    }

    #[test]
    fn storing_a_directory_enqueues_nothing_for_data_sync() {
        let c = mem();
        team(&c, "t1");
        set(&c, "t1", Path::new("/work/api")).unwrap();
        assert_eq!(sync_queue::pending_count(&c).unwrap(), 0);
    }
}

/// A purged team takes its Terminal folders with it. The shared team purge in
/// `jait-data` knows nothing of these tables: `team_terminal_dirs` cascades from
/// `teams`, and a desktop trigger clears `project_terminal_dirs`.
#[cfg(test)]
mod team_purge_tests {
    use jait_data::db::team_purge::reconcile_listed_teams;
    use rusqlite::{params, Connection};

    use crate::db::migrations;

    const NOW: &str = "2026-01-01T00:00:00.000Z";

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    fn team(conn: &Connection, t: &str, rid: i64) {
        conn.execute(
            "INSERT INTO teams (id, name, identifier, remote_id, created_at, updated_at)
             VALUES (?1, ?1, ?1, ?2, ?3, ?3)",
            params![t, rid, NOW],
        )
        .unwrap();
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {sql}"), [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn purging_a_team_removes_its_terminal_directory_and_only_its_own() {
        let c = mem();
        team(&c, "gone", 1);
        team(&c, "kept", 2);
        super::set(&c, "gone", std::path::Path::new("/a")).unwrap();
        super::set(&c, "kept", std::path::Path::new("/b")).unwrap();

        reconcile_listed_teams(&c, &[2]).unwrap();

        let dirs = super::all(&c).unwrap();
        assert_eq!(dirs.keys().collect::<Vec<_>>(), vec!["kept"]);
    }

    #[test]
    fn purging_a_team_removes_its_projects_terminal_directories_and_only_theirs() {
        let c = mem();
        team(&c, "gone", 1);
        team(&c, "kept", 2);
        for (id, t) in [("gone-p", "gone"), ("kept-p", "kept")] {
            c.execute(
                "INSERT INTO projects (id, team_id, name, created_at, updated_at)
                 VALUES (?1, ?2, 'P', ?3, ?3)",
                params![id, t, NOW],
            )
            .unwrap();
            super::set_project(&c, id, std::path::Path::new("/a")).unwrap();
        }

        reconcile_listed_teams(&c, &[2]).unwrap();

        let dirs = super::all_projects(&c).unwrap();
        assert_eq!(dirs.keys().collect::<Vec<_>>(), vec!["kept-p"]);
    }

    #[test]
    fn purging_a_team_leaves_terminal_records_alone_and_enqueues_nothing() {
            use crate::db::terminal_records::{all, apply, Change, Stored};
        let c = mem();
        team(&c, "gone", 1);
        team(&c, "kept", 2);
        let rec = |k: &str, t: &str| Stored {
            key: k.into(),
            tab_id: crate::tab_id::TabId::parse("00000000000000000000000000000001").unwrap(),
            team_id: t.into(),
            project_id: None,
            name: k.into(),
            cwd: None,
        };
        apply(&c, &[Change::Added(rec("a", "gone")), Change::Added(rec("b", "kept"))]).unwrap();
        let before = count(&c, "sync_queue");

        reconcile_listed_teams(&c, &[2]).unwrap();

        assert_eq!(all(&c).unwrap(), vec![rec("a", "gone"), rec("b", "kept")]);
        assert_eq!(count(&c, "sync_queue"), before);
    }

}
