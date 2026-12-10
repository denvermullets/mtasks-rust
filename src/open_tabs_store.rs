//! The open Tabs, saved locally so a later launch can restore them. A local
//! table only: nothing here is ever enqueued for Data sync. The rules for the
//! set live in `crate::tabs`; this module only stores and loads it.

use std::collections::HashMap;

use rusqlite::{params, Connection, Result};

use crate::tab_id::TabId;
use crate::tabs::{Page, Tab, TabKey, TabSet};

/// What a launch reads back: the Tabs and the page each one returns to.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub tabs: TabSet,
    pub pages: HashMap<TabId, Page>,
}

/// Replace the stored Tabs with `tabs`, keeping their order and which one is
/// active. `pages` is each Tab's page by position; a missing entry is the
/// root. One transaction, so a crash leaves the old set or the new one.
pub fn save(conn: &Connection, tabs: &TabSet, pages: &[Page]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM open_tabs", [])?;
    for (position, tab) in tabs.tabs().iter().enumerate() {
        let (kind, ref_id) = to_parts(&tab.key);
        let page = pages.get(position).and_then(Page::encode);
        tx.execute(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active, page, tab_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                position as i64,
                kind,
                ref_id,
                (position == tabs.active_index()) as i64,
                page,
                tab.id.to_string()
            ],
        )?;
    }
    tx.commit()
}

/// The stored Tabs in order with their active Tab and pages, or `None` if none are
/// stored. Rows of a kind this build doesn't know are skipped; `home` is the
/// fallback if that leaves nothing.
pub fn load(conn: &Connection, home: &TabKey) -> Result<Option<Stored>> {
    let mut stmt = conn
        .prepare("SELECT kind, ref_id, is_active, page, tab_id FROM open_tabs ORDER BY position")?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, Option<String>, bool, Option<String>, Option<String>)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_>>()?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut tabs = Vec::new();
    let mut pages = HashMap::new();
    let mut active = 0;
    for (kind, ref_id, is_active, page, tab_id) in rows {
        // A project Tab stored before ADR 0004 is a Tab on its team, on the
        // project's page. A project that is gone drops the row.
        let (parts, page) = match (kind.as_str(), ref_id) {
            ("project", Some(project_id)) => {
                let team: Option<String> = conn
                    .query_row("SELECT team_id FROM projects WHERE id = ?1", [&project_id], |r| r.get(0))
                    .ok();
                (team.map(|t| ("team".to_string(), Some(t))), Some(format!("project:{project_id}")))
            }
            (kind, ref_id) => (Some((kind.to_string(), ref_id)), page),
        };
        let Some(key) = parts.and_then(|(kind, ref_id)| from_parts(&kind, ref_id)) else {
            continue;
        };
        if is_active {
            active = tabs.len();
        }
        // A row without a readable id (none after migration 46) gets a new one.
        let id = tab_id.as_deref().and_then(TabId::parse).unwrap_or_default();
        pages.entry(id).or_insert_with(|| Page::decode(page.as_deref()));
        tabs.push(Tab { id, key });
    }
    Ok(Some(Stored { tabs: TabSet::from_tabs(tabs, active, home), pages }))
}

pub(crate) fn to_parts(key: &TabKey) -> (&'static str, Option<&str>) {
    match key {
        TabKey::Team(id) => ("team", Some(id)),
        TabKey::MyIssues => ("my_issues", None),
        TabKey::Inbox => ("inbox", None),
        TabKey::Settings => ("settings", None),
        TabKey::SessionArchive => ("session_archive", None),
        TabKey::Shortcuts => ("shortcuts", None),
        TabKey::Dashboard(id) => ("dashboard", Some(id)),
    }
}

pub(crate) fn from_parts(kind: &str, ref_id: Option<String>) -> Option<TabKey> {
    match (kind, ref_id) {
        ("team", Some(id)) => Some(TabKey::Team(id)),
        ("my_issues", _) => Some(TabKey::MyIssues),
        ("inbox", _) => Some(TabKey::Inbox),
        ("settings", _) => Some(TabKey::Settings),
        ("session_archive", _) => Some(TabKey::SessionArchive),
        ("shortcuts", _) => Some(TabKey::Shortcuts),
        ("dashboard", Some(id)) => Some(TabKey::Dashboard(id)),
        _ => None,
    }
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

    fn home() -> TabKey {
        TabKey::Team("home".into())
    }

    fn all_kinds() -> Vec<TabKey> {
        vec![
            TabKey::Team("t1".into()),
            TabKey::Team("t2".into()),
            TabKey::MyIssues,
            TabKey::Inbox,
            TabKey::Dashboard("d1".into()),
            TabKey::Settings,
            TabKey::SessionArchive,
            TabKey::Shortcuts,
        ]
    }

    #[test]
    fn a_moved_tab_comes_back_in_its_new_place_with_the_same_active_tab() {
        let conn = mem();
        let mut tabs = TabSet::from_keys(all_kinds(), 1, &home());
        tabs.move_tab(1, 4);
        save(&conn, &tabs, &[]).unwrap();
        let back = load(&conn, &home()).unwrap().unwrap().tabs;
        assert_eq!(back.tabs()[4].key, TabKey::Team("t2".into()));
        assert_eq!(back.active_key(), &TabKey::Team("t2".into()));
        assert_eq!(back, tabs);
    }

    #[test]
    fn nothing_stored_loads_as_none() {
        assert_eq!(load(&mem(), &home()).unwrap(), None);
    }

    #[test]
    fn tabs_round_trip_keeping_order_and_the_active_tab() {
        let conn = mem();
        let tabs = TabSet::from_keys(all_kinds(), 3, &home());
        save(&conn, &tabs, &[]).unwrap();
        let loaded = load(&conn, &home()).unwrap().unwrap().tabs;
        assert_eq!(loaded, tabs);
        assert_eq!(loaded.active_key(), &TabKey::Inbox);
    }

    #[test]
    fn saving_again_replaces_the_stored_tabs() {
        let conn = mem();
        save(&conn, &TabSet::from_keys(all_kinds(), 4, &home()), &[]).unwrap();
        let second = TabSet::from_keys(vec![TabKey::MyIssues, TabKey::Team("t2".into())], 0, &home());
        save(&conn, &second, &[]).unwrap();
        assert_eq!(load(&conn, &home()).unwrap().unwrap().tabs, second);
    }

    #[test]
    fn saving_enqueues_nothing_for_data_sync() {
        let conn = mem();
        save(&conn, &TabSet::from_keys(all_kinds(), 0, &home()), &[]).unwrap();
        let queued: i64 = conn
            .query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(queued, 0);
    }

    #[test]
    fn rows_of_an_unknown_kind_are_skipped() {
        let conn = mem();
        conn.execute_batch(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES
               (0, 'team', 't1', 0), (1, 'hologram', 'x', 1), (2, 'inbox', NULL, 0);",
        )
        .unwrap();
        let loaded = load(&conn, &home()).unwrap().unwrap().tabs;
        assert_eq!(loaded.keys(), [TabKey::Team("t1".into()), TabKey::Inbox]);
        assert_eq!(loaded.active_index(), 0);
    }

    #[test]
    fn with_no_active_row_the_first_tab_is_active() {
        // Migration 47 adds Tabs for orphaned Terminals as inactive rows, so an
        // empty open_tabs can end up with no active row at all.
        let conn = mem();
        conn.execute_batch(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active, tab_id) VALUES
               (0, 'team', 't1', 0, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'),
               (1, 'team', 't2', 0, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb');",
        )
        .unwrap();
        let loaded = load(&conn, &home()).unwrap().unwrap().tabs;
        assert_eq!(loaded.active_index(), 0);
        assert_eq!(loaded.active_key(), &TabKey::Team("t1".into()));
    }

    #[test]
    fn each_tabs_page_round_trips_and_a_missing_page_is_the_root() {
        let conn = mem();
        let keys = vec![
            TabKey::Team("t1".into()),
            TabKey::Team("t2".into()),
            TabKey::Team("t3".into()),
            TabKey::Team("t4".into()),
        ];
        let tabs = TabSet::from_keys(keys.clone(), 0, &home());
        let pages = [Page::Roadmap, Page::SavedView("v1".into()), Page::Projects];
        save(&conn, &tabs, &pages).unwrap();
        let stored = load(&conn, &home()).unwrap().unwrap();
        assert_eq!(stored.pages[&stored.tabs.tabs()[0].id], Page::Roadmap);
        assert_eq!(stored.pages[&stored.tabs.tabs()[1].id], Page::SavedView("v1".into()));
        assert_eq!(stored.pages[&stored.tabs.tabs()[2].id], Page::Projects);
        assert_eq!(stored.pages[&stored.tabs.tabs()[3].id], Page::Root);
    }

    #[test]
    fn rows_stored_before_pages_existed_load_as_the_root() {
        let conn = mem();
        conn.execute_batch(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES (0, 'team', 't1', 1);",
        )
        .unwrap();
        let stored = load(&conn, &home()).unwrap().unwrap();
        assert_eq!(stored.pages[&stored.tabs.tabs()[0].id], Page::Root);
    }

    #[test]
    fn tabs_on_the_same_page_round_trip_with_their_ids_and_pages() {
        let conn = mem();
        let key = TabKey::Team("t1".into());
        let tabs = TabSet::from_keys(vec![key.clone(), key.clone(), TabKey::Inbox, key], 1, &home());
        let pages = [Page::Roadmap, Page::Projects, Page::Root, Page::Project("p1".into())];
        save(&conn, &tabs, &pages).unwrap();
        let stored = load(&conn, &home()).unwrap().unwrap();
        assert_eq!(stored.tabs, tabs);
        assert_eq!(stored.tabs.active_id(), tabs.tabs()[1].id);
        for (tab, page) in tabs.tabs().iter().zip(pages) {
            assert_eq!(stored.pages[&tab.id], page);
        }
    }

    #[test]
    fn a_project_tab_stored_before_adr_0004_loads_as_its_team_on_the_projects_page() {
        let conn = mem();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO projects (id, name, team_id, created_at, updated_at) VALUES ('p1', 'P', 't1', '', '');
             INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES
               (0, 'project', 'p1', 1), (1, 'project', 'gone', 0);",
        )
        .unwrap();
        let stored = load(&conn, &home()).unwrap().unwrap();
        assert_eq!(stored.tabs.keys(), [TabKey::Team("t1".into())]);
        assert_eq!(stored.pages[&stored.tabs.tabs()[0].id], Page::Project("p1".into()));
    }

    #[test]
    fn a_row_without_an_id_gets_one_and_ids_stay_distinct() {
        let conn = mem();
        conn.execute_batch(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES
               (0, 'team', 't1', 1), (1, 'team', 't1', 0);",
        )
        .unwrap();
        let loaded = load(&conn, &home()).unwrap().unwrap().tabs;
        assert_eq!(loaded.tabs().len(), 2);
        assert_ne!(loaded.tabs()[0].id, loaded.tabs()[1].id);
    }
}
