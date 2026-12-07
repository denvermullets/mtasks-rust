//! Terminal records: what the Host remembers about each Terminal so a later
//! launch can list it again (a name and a working directory, never a process
//! or scrollback). Ids are chosen by the caller, so keys imported from the
//! app (JRST-768) are kept unchanged. The `start_label` (team + project) is
//! opaque: the Host stores it and never interprets it (ADR 0007).
//!
//! Every function does its own writes in one statement or one transaction;
//! callers batch by collecting changes and calling [`apply`] once. Nothing is
//! written for state changes or keystrokes, only for record changes.

use rusqlite::{params, Connection, OptionalExtension, Result};

pub(super) const MIGRATION_SQL: &str = "CREATE TABLE terminal_records (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    tab_id TEXT NOT NULL,
    cwd TEXT,
    position INTEGER NOT NULL,
    start_label TEXT
);
CREATE INDEX terminal_records_tab ON terminal_records (tab_id, position);";

/// One stored Terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRecord {
    pub id: String,
    pub name: String,
    pub tab_id: String,
    pub cwd: Option<String>,
    /// Order within the Tab, ascending. Assigned by the store.
    pub position: i64,
    /// Opaque start label (team + project); never interpreted by the Host.
    pub start_label: Option<String>,
}

/// A new record. It goes to the end of its Tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTerminal {
    pub id: String,
    pub name: String,
    pub tab_id: String,
    pub cwd: Option<String>,
    pub start_label: Option<String>,
}

/// A change to the records, for [`apply`] (one transaction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Insert(NewTerminal),
    Rename { id: String, name: String },
    /// To the end of another Tab.
    MoveToTab { id: String, tab_id: String },
    /// To `index` (0-based, clamped) within its own Tab.
    Reorder { id: String, index: usize },
    SetCwd { id: String, cwd: Option<String> },
    SetStartLabel { id: String, start_label: Option<String> },
    Delete { id: String },
}

/// Insert at the end of its Tab. An id that already exists is left alone
/// (returns `false`), so a repeated import changes nothing.
pub fn insert(conn: &Connection, t: &NewTerminal) -> Result<bool> {
    let n = conn.execute(
        "INSERT OR IGNORE INTO terminal_records (id, name, tab_id, cwd, position, start_label)
         VALUES (?1, ?2, ?3, ?4,
                 (SELECT COALESCE(MAX(position) + 1, 0) FROM terminal_records WHERE tab_id = ?3), ?5)",
        params![t.id, t.name, t.tab_id, t.cwd, t.start_label],
    )?;
    Ok(n > 0)
}

pub fn rename(conn: &Connection, id: &str, name: &str) -> Result<bool> {
    Ok(conn.execute("UPDATE terminal_records SET name = ?2 WHERE id = ?1", params![id, name])? > 0)
}

pub fn set_cwd(conn: &Connection, id: &str, cwd: Option<&str>) -> Result<bool> {
    Ok(conn.execute("UPDATE terminal_records SET cwd = ?2 WHERE id = ?1", params![id, cwd])? > 0)
}

pub fn set_start_label(conn: &Connection, id: &str, label: Option<&str>) -> Result<bool> {
    Ok(conn.execute("UPDATE terminal_records SET start_label = ?2 WHERE id = ?1", params![id, label])? > 0)
}

/// Move to the end of `tab_id`. Moving within the same Tab changes nothing.
pub fn move_to_tab(conn: &Connection, id: &str, tab_id: &str) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let r = move_to_tab_in(&tx, id, tab_id)?;
    tx.commit()?;
    Ok(r)
}

fn move_to_tab_in(conn: &Connection, id: &str, tab_id: &str) -> Result<bool> {
    let tx = conn;
    let current: Option<String> = tx
        .query_row("SELECT tab_id FROM terminal_records WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?;
    let moved = match current {
        None => false,
        Some(t) if t == tab_id => true,
        Some(_) => {
            tx.execute(
                "UPDATE terminal_records SET tab_id = ?2,
                    position = (SELECT COALESCE(MAX(position) + 1, 0) FROM terminal_records WHERE tab_id = ?2)
                 WHERE id = ?1",
                params![id, tab_id],
            )?;
            true
        }
    };
    Ok(moved)
}

/// Put the record at `index` (0-based, clamped to the Tab's length) among its
/// Tab's records; the others keep their relative order. Positions of the Tab
/// are renumbered 0..n.
pub fn reorder(conn: &Connection, id: &str, index: usize) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let r = reorder_in(&tx, id, index)?;
    tx.commit()?;
    Ok(r)
}

fn reorder_in(conn: &Connection, id: &str, index: usize) -> Result<bool> {
    let tx = conn;
    let tab: Option<String> = tx
        .query_row("SELECT tab_id FROM terminal_records WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?;
    let Some(tab) = tab else { return Ok(false) };
    let mut ids: Vec<String> = tx
        .prepare("SELECT id FROM terminal_records WHERE tab_id = ?1 ORDER BY position, id")?
        .query_map(params![tab], |r| r.get(0))?
        .collect::<Result<_>>()?;
    ids.retain(|i| i != id);
    ids.insert(index.min(ids.len()), id.to_string());
    for (pos, i) in ids.iter().enumerate() {
        tx.execute("UPDATE terminal_records SET position = ?2 WHERE id = ?1", params![i, pos as i64])?;
    }
    Ok(true)
}

pub fn delete(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.execute("DELETE FROM terminal_records WHERE id = ?1", params![id])? > 0)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<TerminalRecord>> {
    conn.query_row(
        "SELECT id, name, tab_id, cwd, position, start_label FROM terminal_records WHERE id = ?1",
        params![id],
        row,
    )
    .optional()
}

/// Every record, grouped by Tab (Tab id order) and in order within each Tab.
pub fn list(conn: &Connection) -> Result<Vec<TerminalRecord>> {
    conn.prepare(
        "SELECT id, name, tab_id, cwd, position, start_label FROM terminal_records
         ORDER BY tab_id, position, id",
    )?
    .query_map([], row)?
    .collect()
}

/// The records of one Tab, in order.
pub fn list_for_tab(conn: &Connection, tab_id: &str) -> Result<Vec<TerminalRecord>> {
    conn.prepare(
        "SELECT id, name, tab_id, cwd, position, start_label FROM terminal_records
         WHERE tab_id = ?1 ORDER BY position, id",
    )?
    .query_map(params![tab_id], row)?
    .collect()
}

/// Apply `changes` in order, in one transaction (one fsync). A change to a
/// record that is gone does nothing.
pub fn apply(conn: &Connection, changes: &[Change]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for c in changes {
        match c {
            Change::Insert(t) => insert(&tx, t).map(drop)?,
            Change::Rename { id, name } => rename(&tx, id, name).map(drop)?,
            Change::MoveToTab { id, tab_id } => move_to_tab_in(&tx, id, tab_id).map(drop)?,
            Change::Reorder { id, index } => reorder_in(&tx, id, *index).map(drop)?,
            Change::SetCwd { id, cwd } => set_cwd(&tx, id, cwd.as_deref()).map(drop)?,
            Change::SetStartLabel { id, start_label } => {
                set_start_label(&tx, id, start_label.as_deref()).map(drop)?
            }
            Change::Delete { id } => delete(&tx, id).map(drop)?,
        }
    }
    tx.commit()
}

fn row(r: &rusqlite::Row<'_>) -> Result<TerminalRecord> {
    Ok(TerminalRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        tab_id: r.get(2)?,
        cwd: r.get(3)?,
        position: r.get(4)?,
        start_label: r.get(5)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{open, DataDir};

    fn conn(name: &str) -> (Connection, DataDir) {
        let p = std::env::temp_dir().join(format!("jait-host-terms-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        let dir = DataDir::at(p);
        (open(&dir).unwrap(), dir)
    }

    fn new(id: &str, tab: &str) -> NewTerminal {
        NewTerminal {
            id: id.into(),
            name: format!("Terminal {id}"),
            tab_id: tab.into(),
            cwd: None,
            start_label: None,
        }
    }

    fn ids(v: Vec<TerminalRecord>) -> Vec<String> {
        v.into_iter().map(|r| r.id).collect()
    }

    #[test]
    fn insert_keeps_caller_ids_and_fields_and_appends_per_tab() {
        let (c, dir) = conn("insert");
        let mut a = new("imported-key-1", "t1");
        a.cwd = Some("/work".into());
        a.start_label = Some("team:x/project:y".into());
        assert!(insert(&c, &a).unwrap());
        insert(&c, &new("b", "t1")).unwrap();
        insert(&c, &new("c", "t2")).unwrap();
        let got = get(&c, "imported-key-1").unwrap().unwrap();
        assert_eq!(
            got,
            TerminalRecord {
                id: "imported-key-1".into(),
                name: "Terminal imported-key-1".into(),
                tab_id: "t1".into(),
                cwd: Some("/work".into()),
                position: 0,
                start_label: Some("team:x/project:y".into()),
            }
        );
        assert_eq!(get(&c, "b").unwrap().unwrap().position, 1);
        assert_eq!(get(&c, "c").unwrap().unwrap().position, 0);
        // Re-inserting an existing id changes nothing.
        assert!(!insert(&c, &new("imported-key-1", "t2")).unwrap());
        assert_eq!(get(&c, "imported-key-1").unwrap().unwrap().tab_id, "t1");
        let _ = std::fs::remove_dir_all(dir.path());
    }

    #[test]
    fn rename_cwd_and_label_update_only_that_record() {
        let (c, dir) = conn("edit");
        insert(&c, &new("a", "t1")).unwrap();
        insert(&c, &new("b", "t1")).unwrap();
        assert!(rename(&c, "a", "Build").unwrap());
        assert!(set_cwd(&c, "a", Some("/x")).unwrap());
        assert!(set_start_label(&c, "a", Some("L")).unwrap());
        let a = get(&c, "a").unwrap().unwrap();
        assert_eq!((a.name.as_str(), a.cwd.as_deref(), a.start_label.as_deref()), ("Build", Some("/x"), Some("L")));
        assert_eq!(get(&c, "b").unwrap().unwrap().name, "Terminal b");
        assert!(set_cwd(&c, "a", None).unwrap());
        assert_eq!(get(&c, "a").unwrap().unwrap().cwd, None);
        assert!(!rename(&c, "missing", "x").unwrap());
        let _ = std::fs::remove_dir_all(dir.path());
    }

    #[test]
    fn move_to_tab_goes_to_the_end_of_the_new_tab() {
        let (c, dir) = conn("move");
        for (id, tab) in [("a", "t1"), ("b", "t1"), ("c", "t2"), ("d", "t2")] {
            insert(&c, &new(id, tab)).unwrap();
        }
        assert!(move_to_tab(&c, "a", "t2").unwrap());
        assert_eq!(ids(list_for_tab(&c, "t1").unwrap()), ["b"]);
        assert_eq!(ids(list_for_tab(&c, "t2").unwrap()), ["c", "d", "a"]);
        // Same tab: unchanged. Missing: false.
        assert!(move_to_tab(&c, "c", "t2").unwrap());
        assert_eq!(ids(list_for_tab(&c, "t2").unwrap()), ["c", "d", "a"]);
        assert!(!move_to_tab(&c, "zz", "t2").unwrap());
        let _ = std::fs::remove_dir_all(dir.path());
    }

    #[test]
    fn reorder_within_a_tab() {
        let (c, dir) = conn("reorder");
        for id in ["a", "b", "c", "d"] {
            insert(&c, &new(id, "t1")).unwrap();
        }
        insert(&c, &new("x", "t2")).unwrap();
        reorder(&c, "d", 0).unwrap();
        assert_eq!(ids(list_for_tab(&c, "t1").unwrap()), ["d", "a", "b", "c"]);
        reorder(&c, "d", 2).unwrap();
        assert_eq!(ids(list_for_tab(&c, "t1").unwrap()), ["a", "b", "d", "c"]);
        reorder(&c, "a", 99).unwrap();
        assert_eq!(ids(list_for_tab(&c, "t1").unwrap()), ["b", "d", "c", "a"]);
        let positions: Vec<i64> = list_for_tab(&c, "t1").unwrap().iter().map(|r| r.position).collect();
        assert_eq!(positions, [0, 1, 2, 3]);
        assert_eq!(ids(list_for_tab(&c, "t2").unwrap()), ["x"]);
        assert!(!reorder(&c, "missing", 0).unwrap());
        let _ = std::fs::remove_dir_all(dir.path());
    }

    #[test]
    fn delete_and_list_in_tab_then_order() {
        let (c, dir) = conn("list");
        insert(&c, &new("a", "t2")).unwrap();
        insert(&c, &new("b", "t1")).unwrap();
        insert(&c, &new("c", "t2")).unwrap();
        insert(&c, &new("d", "t1")).unwrap();
        assert_eq!(ids(list(&c).unwrap()), ["b", "d", "a", "c"]);
        assert!(delete(&c, "b").unwrap());
        assert!(!delete(&c, "b").unwrap());
        assert_eq!(ids(list(&c).unwrap()), ["d", "a", "c"]);
        let _ = std::fs::remove_dir_all(dir.path());
    }

    #[test]
    fn apply_runs_a_batch_in_one_transaction_and_survives_reopen() {
        let (c, dir) = conn("apply");
        apply(
            &c,
            &[
                Change::Insert(new("a", "t1")),
                Change::Insert(new("b", "t1")),
                Change::Rename { id: "a".into(), name: "One".into() },
                Change::Reorder { id: "b".into(), index: 0 },
                Change::SetCwd { id: "a".into(), cwd: Some("/w".into()) },
                Change::SetStartLabel { id: "a".into(), start_label: Some("L".into()) },
                Change::MoveToTab { id: "b".into(), tab_id: "t2".into() },
                Change::Delete { id: "gone".into() },
            ],
        )
        .unwrap();
        drop(c);
        let c = open(&dir).unwrap();
        let all = list(&c).unwrap();
        assert_eq!(ids(all.clone()), ["a", "b"]);
        assert_eq!(all[0].name, "One");
        assert_eq!(all[0].cwd.as_deref(), Some("/w"));
        assert_eq!(all[1].tab_id, "t2");
        let _ = std::fs::remove_dir_all(dir.path());
    }
}
