//! The desktop's Tab list, mirrored in the Host store (ADR 0007). Tabs are
//! created only on the desktop; each `set_tabs` replaces the whole list. The
//! Host uses it so a phone can start a Terminal in an existing Tab with that
//! Tab's start label (team and project).
//!
//! No foreign key points here: dropping a Tab from the list never touches
//! Terminal records.

use super::StoreError;
use rusqlite::{params, Connection};

pub(super) const MIGRATION_SQL: &str = "CREATE TABLE tabs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    team TEXT,
    project TEXT,
    position INTEGER NOT NULL
);";

/// One desktop Tab. `team` and `project` form the start label; the Host
/// stores them opaquely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub name: String,
    pub team: Option<String>,
    pub project: Option<String>,
    /// The Tab's folder; a `create` without its own `cwd` starts here.
    pub cwd: Option<String>,
}

/// Migration 7: the Tab's folder.
pub(super) const CWD_MIGRATION_SQL: &str = "ALTER TABLE tabs ADD COLUMN cwd TEXT;";

/// Replace the whole list (one transaction). Order is preserved. Later
/// duplicates of an id win.
pub fn replace_all(conn: &Connection, tabs: &[Tab]) -> Result<(), StoreError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM tabs", [])?;
    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO tabs (id, name, team, project, position, cwd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (i, t) in tabs.iter().enumerate() {
            stmt.execute(params![t.id, t.name, t.team, t.project, i as i64, t.cwd])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// All Tabs in the order last set.
pub fn list(conn: &Connection) -> Result<Vec<Tab>, StoreError> {
    let mut stmt = conn.prepare("SELECT id, name, team, project, cwd FROM tabs ORDER BY position")?;
    let rows = stmt.query_map([], |r| {
        Ok(Tab { id: r.get(0)?, name: r.get(1)?, team: r.get(2)?, project: r.get(3)?, cwd: r.get(4)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// One Tab by id.
pub fn get(conn: &Connection, id: &str) -> Result<Option<Tab>, StoreError> {
    let mut stmt = conn.prepare("SELECT id, name, team, project, cwd FROM tabs WHERE id = ?1")?;
    let mut rows = stmt.query_map([id], |r| {
        Ok(Tab { id: r.get(0)?, name: r.get(1)?, team: r.get(2)?, project: r.get(3)?, cwd: r.get(4)? })
    })?;
    Ok(rows.next().transpose()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::migrate;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c
    }

    fn tab(id: &str, name: &str) -> Tab {
        Tab { id: id.into(), name: name.into(), team: Some("47".into()), project: None, cwd: None }
    }

    #[test]
    fn empty_by_default() {
        assert!(list(&conn()).unwrap().is_empty());
    }

    #[test]
    fn replace_all_then_list_keeps_order_and_fields() {
        let c = conn();
        let tabs = vec![
            tab("b", "Second"),
            Tab { project: Some("349".into()), ..tab("a", "First") },
            Tab { team: None, cwd: Some("/work/c".into()), ..tab("c", "Third") },
        ];
        replace_all(&c, &tabs).unwrap();
        assert_eq!(list(&c).unwrap(), tabs);
        assert_eq!(get(&c, "a").unwrap(), Some(tabs[1].clone()));
        assert_eq!(get(&c, "zzz").unwrap(), None);
    }

    #[test]
    fn replace_all_replaces_the_whole_list() {
        let c = conn();
        replace_all(&c, &[tab("a", "A"), tab("b", "B")]).unwrap();
        replace_all(&c, &[tab("b", "B2"), tab("d", "D")]).unwrap();
        assert_eq!(list(&c).unwrap(), vec![tab("b", "B2"), tab("d", "D")]);
        replace_all(&c, &[]).unwrap();
        assert!(list(&c).unwrap().is_empty());
    }

    #[test]
    fn duplicate_ids_do_not_fail() {
        let c = conn();
        replace_all(&c, &[tab("a", "old"), tab("a", "new")]).unwrap();
        assert_eq!(list(&c).unwrap(), vec![tab("a", "new")]);
    }

    #[test]
    fn a_missing_tab_leaves_other_tables_alone() {
        // Stand-in for the terminals table: a record naming a Tab id that
        // later disappears from the list must survive.
        let c = conn();
        c.execute_batch(
            "CREATE TABLE fake_terminals (id TEXT, tab_id TEXT);
             INSERT INTO fake_terminals VALUES ('t1', 'gone');",
        )
        .unwrap();
        replace_all(&c, &[tab("gone", "G")]).unwrap();
        replace_all(&c, &[tab("other", "O")]).unwrap();
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM fake_terminals WHERE tab_id = 'gone'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }
}
