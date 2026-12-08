//! The Terminals of each Tab, saved locally so a later launch can list them
//! again (JRST-414). A record belongs to the Tab it was started in (`tab_id`,
//! ADR 0004); its `team_id` and `project_id` are only where that Tab was when
//! it started. A record is a name and a working directory: never a process or
//! scrollback. A local table only: nothing here is ever enqueued for Data
//! sync, and a team's removal leaves its records alone.
//!
//! `key` is the record's own id, stable across launches. It is not the
//! engine's `TerminalId`, which is new on every spawn and every restart.

use std::path::PathBuf;

use rusqlite::{params, Connection, Result};

use crate::tab_id::TabId;

/// One stored Terminal.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub key: String,
    /// The Tab it belongs to.
    pub tab_id: TabId,
    /// The team the Tab was on when it started.
    pub team_id: String,
    /// The project the Tab was on when it started (local id), if any.
    pub project_id: Option<String>,
    pub name: String,
    pub cwd: Option<PathBuf>,
}

/// A change to the strip, as `Roster` reports it and `apply` stores it.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Only tests add records now: the Host owns them (ADR 0007).
    #[cfg(test)]
    Added(Stored),
    Renamed { key: String, name: String },
    Removed { key: String },
    /// The folder the record's next shell starts in (Restart, or the next
    /// launch) follows a new strip folder; the live shell of an Open Terminal does not move.
    Moved { key: String, cwd: Option<PathBuf> },
    /// The Terminal moved to another Tab (JRST-565).
    Retabbed { key: String, tab_id: TabId },
}

/// Store `changes` in order, in one transaction. A change to a record that is
/// gone does nothing. Once the Host confirmed the import (JRST-818) this
/// table is frozen and nothing is written.
pub fn apply(conn: &Connection, changes: &[Change]) -> Result<()> {
    if super::host_import::is_confirmed(conn)? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for change in changes {
        match change {
            #[cfg(test)]
            Change::Added(s) => {
                tx.execute(
                    "INSERT OR IGNORE INTO terminal_records (id, team_id, name, cwd, position, project_id, tab_id)
                     VALUES (?1, ?2, ?3, ?4,
                             (SELECT COALESCE(MAX(position) + 1, 0) FROM terminal_records), ?5, ?6)",
                    params![
                        s.key,
                        s.team_id,
                        s.name,
                        s.cwd.as_ref().map(|p| p.to_string_lossy()),
                        s.project_id,
                        s.tab_id.to_string()
                    ],
                )?;
            }
            Change::Renamed { key, name } => {
                tx.execute("UPDATE terminal_records SET name = ?2 WHERE id = ?1", params![key, name])?;
            }
            Change::Removed { key } => {
                tx.execute("DELETE FROM terminal_records WHERE id = ?1", params![key])?;
            }
            Change::Retabbed { key, tab_id } => {
                tx.execute(
                    "UPDATE terminal_records SET tab_id = ?2 WHERE id = ?1",
                    params![key, tab_id.to_string()],
                )?;
            }
            Change::Moved { key, cwd } => {
                tx.execute(
                    "UPDATE terminal_records SET cwd = ?2 WHERE id = ?1",
                    params![key, cwd.as_ref().map(|p| p.to_string_lossy())],
                )?;
            }
        }
    }
    tx.commit()
}

/// Every stored Terminal, in the order they were added. Read at launch.
pub fn all(conn: &Connection) -> Result<Vec<Stored>> {
    let mut stmt = conn
        .prepare("SELECT id, team_id, name, cwd, project_id, tab_id FROM terminal_records ORDER BY position, id")?;
    let rows = stmt.query_map([], |r| {
        Ok(Stored {
            key: r.get(0)?,
            team_id: r.get(1)?,
            name: r.get(2)?,
            cwd: r.get::<_, Option<String>>(3)?.map(PathBuf::from),
            project_id: r.get(4)?,
            tab_id: TabId::parse(&r.get::<_, String>(5)?).unwrap_or_default(),
        })
    })?;
    rows.collect()
}

/// Delete the records of Tabs that are not in `open_tabs`: the reopen history
/// is in memory, so on launch every closed Tab has left it. With no saved
/// Tabs at all nothing is deleted. Returns how many records went. Does
/// nothing once the Host confirmed the import (the table is frozen).
pub fn purge_closed_tabs(conn: &Connection) -> Result<usize> {
    if super::host_import::is_confirmed(conn)? {
        return Ok(0);
    }
    let open: Vec<TabId> = conn
        .prepare("SELECT tab_id FROM open_tabs")?
        .query_map([], |r| r.get::<_, Option<String>>(0))?
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|t| t.as_deref().and_then(TabId::parse))
        .collect();
    if open.is_empty() {
        return Ok(0);
    }
    let mut gone = 0;
    for rec in all(conn)? {
        if !open.contains(&rec.tab_id) {
            gone += conn.execute("DELETE FROM terminal_records WHERE id = ?1", params![rec.key])?;
        }
    }
    Ok(gone)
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

    fn tab(n: u128) -> TabId {
        TabId::parse(&format!("{n:032x}")).unwrap()
    }

    fn stored(key: &str, team: &str, name: &str, cwd: Option<&str>) -> Stored {
        Stored {
            key: key.into(),
            tab_id: tab(1),
            team_id: team.into(),
            project_id: None,
            name: name.into(),
            cwd: cwd.map(PathBuf::from),
        }
    }

    #[test]
    fn a_confirmed_import_freezes_the_table() {
        let c = mem();
        team(&c, "t1");
        apply(&c, &[Change::Added(stored("k1", "t1", "one", None))]).unwrap();
        crate::db::host_import::confirm(&c).unwrap();
        apply(
            &c,
            &[
                Change::Added(stored("k2", "t1", "two", None)),
                Change::Renamed { key: "k1".into(), name: "renamed".into() },
                Change::Removed { key: "k1".into() },
            ],
        )
        .unwrap();
        let rows = all(&c).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "one");
        assert_eq!(purge_closed_tabs(&c).unwrap(), 0);
    }

    #[test]
    fn launch_purges_records_of_tabs_that_are_not_open() {
        let c = mem();
        team(&c, "t1");
        c.execute(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active, page, tab_id) VALUES (0, 'team', 't1', 1, NULL, ?1)",
            params![tab(1).to_string()],
        )
        .unwrap();
        let open = stored("k1", "t1", "Terminal 1", None);
        let closed = Stored { tab_id: tab(2), ..stored("k2", "t1", "Terminal 1", None) };
        apply(&c, &[Change::Added(open.clone()), Change::Added(closed)]).unwrap();
        assert_eq!(purge_closed_tabs(&c).unwrap(), 1);
        assert_eq!(all(&c).unwrap(), vec![open]);
    }

    #[test]
    fn a_retabbed_record_comes_back_in_its_new_tab() {
        let c = mem();
        team(&c, "t1");
        apply(&c, &[Change::Added(stored("k1", "t1", "Terminal 1", Some("/w")))]).unwrap();
        apply(&c, &[Change::Retabbed { key: "k1".into(), tab_id: tab(2) }]).unwrap();
        let got = all(&c).unwrap();
        assert_eq!((got[0].tab_id, got[0].name.as_str(), got[0].cwd.clone()), (tab(2), "Terminal 1", Some("/w".into())));
    }

    #[test]
    fn a_project_terminal_keeps_its_project() {
        let c = mem();
        team(&c, "t1");
        let rec = Stored { project_id: Some("p1".into()), ..stored("k1", "t1", "Terminal 1", None) };
        apply(&c, &[Change::Added(rec.clone())]).unwrap();
        assert_eq!(all(&c).unwrap(), vec![rec]);
    }

    #[test]
    fn records_round_trip_in_the_order_they_were_added() {
        let c = mem();
        team(&c, "t1");
        team(&c, "t2");
        let a = stored("k-b", "t1", "Terminal 1", Some("/work/api"));
        let b = stored("k-a", "t2", "Terminal 1", None);
        let d = stored("k-c", "t1", "Terminal 2", None);
        apply(&c, &[Change::Added(a.clone()), Change::Added(b.clone())]).unwrap();
        apply(&c, &[Change::Added(d.clone())]).unwrap();
        assert_eq!(all(&c).unwrap(), vec![a, b, d]);
    }

    #[test]
    fn renaming_and_closing_update_the_record() {
        let c = mem();
        team(&c, "t1");
        apply(
            &c,
            &[
                Change::Added(stored("k1", "t1", "Terminal 1", None)),
                Change::Added(stored("k2", "t1", "Terminal 2", None)),
                Change::Renamed { key: "k1".into(), name: "claude".into() },
                Change::Removed { key: "k2".into() },
            ],
        )
        .unwrap();
        assert_eq!(all(&c).unwrap(), vec![stored("k1", "t1", "claude", None)]);
    }

    #[test]
    fn moving_a_record_changes_only_its_folder() {
        let c = mem();
        team(&c, "t1");
        apply(
            &c,
            &[
                Change::Added(stored("k1", "t1", "Terminal 1", None)),
                Change::Added(stored("k2", "t1", "Terminal 2", Some("/old"))),
                Change::Moved { key: "k1".into(), cwd: Some("/work".into()) },
                Change::Moved { key: "k2".into(), cwd: None },
            ],
        )
        .unwrap();
        assert_eq!(
            all(&c).unwrap(),
            vec![stored("k1", "t1", "Terminal 1", Some("/work")), stored("k2", "t1", "Terminal 2", None)]
        );
    }

    #[test]
    fn a_change_to_a_record_that_is_gone_does_nothing() {
        let c = mem();
        apply(
            &c,
            &[
                Change::Renamed { key: "k1".into(), name: "x".into() },
                Change::Removed { key: "k1".into() },
                Change::Moved { key: "k1".into(), cwd: None },
            ],
        )
        .unwrap();
        assert!(all(&c).unwrap().is_empty());
    }

    #[test]
    fn a_record_keeps_its_tab_and_outlives_its_team() {
        let c = mem();
        team(&c, "gone");
        let a = Stored { tab_id: tab(7), ..stored("k1", "gone", "Terminal 1", None) };
        let b = Stored { tab_id: tab(8), ..stored("k2", "gone", "Terminal 2", None) };
        apply(&c, &[Change::Added(a.clone()), Change::Added(b.clone())]).unwrap();
        c.execute("DELETE FROM teams WHERE id = 'gone'", []).unwrap();
        assert_eq!(all(&c).unwrap(), vec![a, b]);
    }

    #[test]
    fn storing_records_enqueues_nothing_for_data_sync() {
        let c = mem();
        team(&c, "t1");
        apply(
            &c,
            &[
                Change::Added(stored("k1", "t1", "Terminal 1", None)),
                Change::Renamed { key: "k1".into(), name: "x".into() },
                Change::Removed { key: "k1".into() },
            ],
        )
        .unwrap();
        assert_eq!(sync_queue::pending_count(&c).unwrap(), 0);
    }
}
