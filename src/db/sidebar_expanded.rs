//! Which teams the sidebar has expanded, kept so a relaunch (an update, say)
//! shows the same ones. A single local row; nothing here is ever enqueued for
//! Data sync. No row means the set was never saved.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Result};

/// The saved set, by local team id, or `None` if none was ever saved. A
/// damaged value reads as `None`. Ids of teams removed since are kept;
/// the caller drops them.
pub fn load(conn: &Connection) -> Result<Option<HashSet<String>>> {
    let raw: Option<String> = conn
        .query_row("SELECT team_ids FROM sidebar_expanded WHERE id = 1", [], |r| r.get(0))
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok()).map(|ids| ids.into_iter().collect()))
}

/// Replace the saved set with `teams`.
pub fn save(conn: &Connection, teams: &HashSet<String>) -> Result<()> {
    let mut ids: Vec<&String> = teams.iter().collect();
    ids.sort();
    let json = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "INSERT INTO sidebar_expanded (id, team_ids) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET team_ids = excluded.team_ids",
        params![json],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrations;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nothing_saved_loads_none() {
        assert_eq!(load(&mem()).unwrap(), None);
    }

    #[test]
    fn a_set_round_trips_and_saving_again_replaces_it() {
        let conn = mem();
        save(&conn, &set(&["t2", "t1"])).unwrap();
        assert_eq!(load(&conn).unwrap(), Some(set(&["t1", "t2"])));
        save(&conn, &set(&["t3"])).unwrap();
        assert_eq!(load(&conn).unwrap(), Some(set(&["t3"])));
    }

    #[test]
    fn an_empty_set_is_saved_not_none() {
        let conn = mem();
        save(&conn, &HashSet::new()).unwrap();
        assert_eq!(load(&conn).unwrap(), Some(HashSet::new()));
    }

    #[test]
    fn a_damaged_value_reads_as_never_saved() {
        let conn = mem();
        conn.execute("INSERT INTO sidebar_expanded (id, team_ids) VALUES (1, 'nope')", []).unwrap();
        assert_eq!(load(&conn).unwrap(), None);
    }

    #[test]
    fn saving_enqueues_nothing_for_data_sync() {
        let conn = mem();
        save(&conn, &set(&["t1"])).unwrap();
        let queued: i64 = conn.query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(queued, 0);
    }
}
