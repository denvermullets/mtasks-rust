//! Each Tab's Terminal panel, saved locally so a relaunch can bring it back
//! (JRST-415, JRST-422). A local table only: nothing here is ever enqueued for
//! Data sync.
//!
//! Panes are stored by the Terminal record's `key` (see `terminal_records`),
//! never by the engine's `TerminalId`, which is new on every spawn.
//!
//! A row belongs to a Tab by its id, or to `None`: the one implicit Tab, which is how
//! panel state was saved before Tabs had their own. A launch moves it onto a
//! real Tab and the next save drops it.

use rusqlite::{params, Connection, Result};

use crate::tab_id::TabId;

/// One panel's state, with no engine ids.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoredPanel {
    pub visible: bool,
    /// `None` means the default height.
    pub height: Option<f32>,
    /// Tree-order index of the focused Pane in `tree`.
    pub focused_pane: usize,
    /// The Tab's split groups other than the one showing (VS Code's
    /// terminal groups). A Terminal not in any group, or showing, is alone.
    pub groups: Vec<StoredGroup>,
    /// The showing panel's Pane tree as JSON text (`PaneTree::to_json`).
    /// `None` is a row saved before the Pane tree that was never converted:
    /// it loads as one empty Pane.
    pub tree: Option<String>,
    /// The Tab's Claude panel (not part of the Pane tree). `None`: never
    /// saved, which loads as a closed panel.
    pub claude: Option<StoredClaude>,
}

/// The Tab's Claude panel as stored, in the `claude` column as
/// `{"open": bool, "mode": null | "<session id>", "width": n}`: `mode` null
/// follows, a string pins that session; no `width` is the default.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StoredClaude {
    pub open: bool,
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
}

/// A split group parked while another shows: its Pane tree and focus,
/// stored as `{"tree": …, "focused": n}`. A record from before the Pane tree
/// has no `tree` and is dropped on load.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StoredGroup {
    /// The group's Pane tree as a JSON value (`PaneTree::to_json` parsed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<serde_json::Value>,
    /// Tree-order index of the focused Pane.
    pub focused: usize,
}

/// Replace every stored panel with `rows`. One transaction, so a crash leaves
/// the old set or the new one. A Tab appears once; a repeat keeps the first.
pub fn save(conn: &Connection, rows: &[(Option<TabId>, StoredPanel)]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM panel_states", [])?;
    for (tab, p) in rows {
        let tab_id = tab.map(|id| id.to_string()).unwrap_or_default();
        let groups = serde_json::to_string(&p.groups).unwrap_or_else(|_| "[]".into());
        let claude = p.claude.as_ref().and_then(|c| serde_json::to_string(c).ok());
        tx.execute(
            "INSERT OR IGNORE INTO panel_states (tab_id, visible, height, focused_pane, groups, tree, claude)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![tab_id, p.visible as i64, p.height.map(f64::from), p.focused_pane as i64, groups, p.tree, claude],
        )?;
    }
    tx.commit()
}

/// Every stored panel. A row whose Tab id doesn't read back is skipped,
/// and damaged groups read as none.
pub fn load(conn: &Connection) -> Result<Vec<(Option<TabId>, StoredPanel)>> {
    let mut stmt =
        conn.prepare("SELECT tab_id, visible, height, focused_pane, groups, tree, claude FROM panel_states")?;
    let rows = stmt.query_map([], |r| {
        let tab_id: String = r.get(0)?;
        let groups = r
            .get::<_, Option<String>>(4)?
            .and_then(|s| serde_json::from_str::<Vec<StoredGroup>>(&s).ok())
            .unwrap_or_default();
        Ok((
            tab_id,
            StoredPanel {
                visible: r.get::<_, i64>(1)? != 0,
                height: r.get::<_, Option<f64>>(2)?.map(|h| h as f32),
                focused_pane: r.get::<_, i64>(3)?.max(0) as usize,
                groups,
                tree: r.get::<_, Option<String>>(5)?,
                claude: r
                    .get::<_, Option<String>>(6)?
                    .and_then(|s| serde_json::from_str::<StoredClaude>(&s).ok()),
            },
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (tab_id, panel) = row?;
        if tab_id.is_empty() {
            out.push((None, panel));
        } else if let Some(id) = TabId::parse(&tab_id) {
            out.push((Some(id), panel));
        }
    }
    Ok(out)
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

    fn panel(tree: &str) -> StoredPanel {
        StoredPanel { visible: true, height: Some(310.5), focused_pane: 1, groups: Vec::new(), tree: Some(tree.into()), claude: None }
    }

    #[test]
    fn a_claude_panel_round_trips_and_a_damaged_one_reads_as_none() {
        let conn = mem();
        let claude = StoredClaude { open: true, mode: Some("sess".into()), width: Some(444.0) };
        let p = StoredPanel { claude: Some(claude), ..panel(r#"{"pane":"k1"}"#) };
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap(), vec![(None, p)]);
        let raw: String = conn.query_row("SELECT claude FROM panel_states", [], |r| r.get(0)).unwrap();
        assert_eq!(raw, r#"{"open":true,"mode":"sess","width":444.0}"#);
        conn.execute("UPDATE panel_states SET claude = 'not json'", []).unwrap();
        assert_eq!(load(&conn).unwrap()[0].1.claude, None);
    }

    const COLUMNS: &str =
        r#"{"split":"along","children":[{"weight":1.5,"node":{"pane":"k1"}},{"weight":0.5,"node":{"pane":null}}]}"#;

    #[test]
    fn a_panel_round_trips() {
        let conn = mem();
        let p = panel(COLUMNS);
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap(), vec![(None, p)]);
    }

    #[test]
    fn a_row_with_no_tree_loads_with_none() {
        let conn = mem();
        conn.execute("INSERT INTO panel_states (tab_id, visible, focused_pane) VALUES ('', 1, 2)", []).unwrap();
        let p = &load(&conn).unwrap()[0].1;
        assert_eq!((p.tree.clone(), p.visible, p.focused_pane), (None, true, 2));
    }

    #[test]
    fn a_parked_group_round_trips_as_tree_and_focus() {
        let conn = mem();
        let group = StoredGroup { tree: Some(serde_json::json!({"pane": "k3"})), focused: 2 };
        let p = StoredPanel { groups: vec![group], ..panel(r#"{"pane":"k1"}"#) };
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap(), vec![(None, p)]);
        let raw: String = conn.query_row("SELECT groups FROM panel_states", [], |r| r.get(0)).unwrap();
        assert_eq!(raw, r#"[{"tree":{"pane":"k3"},"focused":2}]"#);
    }

    #[test]
    fn an_old_group_record_loads_with_no_tree() {
        let conn = mem();
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, focused_pane, groups)
             VALUES ('', 1, 0,
               '[{\"layout\":\"columns\",\"panes\":[\"k3\",null,null,null],\"focused_pane\":1,\"splits\":[[1,1,1,1],[1,1,1,1]]}]')",
            [],
        )
        .unwrap();
        let g = &load(&conn).unwrap()[0].1.groups[0];
        assert_eq!(g.tree, None);
    }

    #[test]
    fn damaged_groups_read_as_none() {
        let conn = mem();
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, focused_pane, groups) VALUES ('', 1, 0, 'not json')",
            [],
        )
        .unwrap();
        assert!(load(&conn).unwrap()[0].1.groups.is_empty());
    }

    #[test]
    fn nothing_stored_loads_empty() {
        assert!(load(&mem()).unwrap().is_empty());
    }

    #[test]
    fn a_default_height_round_trips_as_none() {
        let conn = mem();
        let p = StoredPanel { tree: Some(r#"{"pane":null}"#.into()), ..StoredPanel::default() };
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap()[0].1, p);
    }

    #[test]
    fn each_tabs_panel_round_trips_separately() {
        let conn = mem();
        let rows = vec![
            (Some(TabId::new()), panel(COLUMNS)),
            (Some(TabId::new()), panel(r#"{"pane":"a"}"#)),
            (Some(TabId::new()), StoredPanel::default()),
        ];
        save(&conn, &rows).unwrap();
        let mut loaded = load(&conn).unwrap();
        let mut want = rows;
        loaded.sort_by_key(|(k, _)| k.map(|id| id.to_string()));
        want.sort_by_key(|(k, _)| k.map(|id| id.to_string()));
        assert_eq!(loaded, want);
    }

    #[test]
    fn saving_again_replaces_what_was_stored() {
        let conn = mem();
        save(&conn, &[(None, panel(COLUMNS))]).unwrap();
        let second = vec![(Some(TabId::new()), panel(r#"{"pane":"x"}"#))];
        save(&conn, &second).unwrap();
        assert_eq!(load(&conn).unwrap(), second);
    }

    #[test]
    fn saving_enqueues_nothing_for_data_sync() {
        let conn = mem();
        save(&conn, &[(None, panel(COLUMNS))]).unwrap();
        let queued: i64 = conn.query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(queued, 0);
    }
}
