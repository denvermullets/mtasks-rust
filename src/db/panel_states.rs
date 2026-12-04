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

use crate::tabs::TabId;

/// Panes a layout can have, as in `terminal::panel::MAX_PANES`.
pub const PANES: usize = 4;

/// One panel's state, with no engine ids.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StoredPanel {
    pub visible: bool,
    /// `None` means the default height.
    pub height: Option<f32>,
    /// "single", "columns" or "grid"; anything else reads as single.
    pub layout: String,
    /// The Terminal record key in each pane, by slot.
    pub panes: [Option<String>; PANES],
    pub focused_pane: usize,
    /// How the panes share the panel: column weights, then row weights (see
    /// `terminal::panel::Splits`). Zeros, as in a row saved before splits
    /// were stored, read as even.
    pub splits: [[f32; PANES]; 2],
    /// The Tab's split groups other than the one showing (VS Code's
    /// terminal groups). A Terminal not in any group, or showing, is alone.
    pub groups: Vec<StoredGroup>,
    /// The showing panel's Pane tree as JSON text (`PaneTree::to_json`). `None`
    /// is a row saved before the Pane tree: it is built from the old columns.
    pub tree: Option<String>,
}

/// A split group parked while another shows: the same fields as the panel's
/// own layout, panes, focused pane and splits.
///
/// A group saved from the Pane tree is `{"tree": …, "focused": n}` and leaves
/// the old fields at their defaults; an old record has no `tree`/`focused`.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StoredGroup {
    pub layout: String,
    pub panes: [Option<String>; PANES],
    pub focused_pane: usize,
    pub splits: [[f32; PANES]; 2],
    /// The group's Pane tree as a JSON value (`PaneTree::to_json` parsed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<serde_json::Value>,
    /// Tree-order index of the focused Pane, with `tree`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused: Option<usize>,
}

/// Replace every stored panel with `rows`. One transaction, so a crash leaves
/// the old set or the new one. A Tab appears once; a repeat keeps the first.
pub fn save(conn: &Connection, rows: &[(Option<TabId>, StoredPanel)]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM panel_states", [])?;
    for (tab, p) in rows {
        let tab_id = tab.map(|id| id.to_string()).unwrap_or_default();
        // A row saved from the Pane tree leaves the old NOT NULL columns as placeholders.
        let panes = match p.tree {
            Some(_) => "[]".to_string(),
            None => serde_json::to_string(&p.panes).unwrap_or_else(|_| "[]".into()),
        };
        let splits = serde_json::to_string(&p.splits).unwrap_or_else(|_| "[]".into());
        let groups = serde_json::to_string(&p.groups).unwrap_or_else(|_| "[]".into());
        tx.execute(
            "INSERT OR IGNORE INTO panel_states
                 (tab_id, visible, height, layout, panes, focused_pane, splits, groups, tree)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                tab_id,
                p.visible as i64,
                p.height.map(f64::from),
                p.layout,
                panes,
                p.focused_pane as i64,
                splits,
                groups,
                p.tree
            ],
        )?;
    }
    tx.commit()
}

/// Every stored panel. A row whose Tab id doesn't read back is skipped,
/// and a damaged `panes` value reads as empty panes.
pub fn load(conn: &Connection) -> Result<Vec<(Option<TabId>, StoredPanel)>> {
    let mut stmt = conn.prepare(
        "SELECT tab_id, visible, height, layout, panes, focused_pane, splits, groups, tree FROM panel_states",
    )?;
    let rows = stmt.query_map([], |r| {
        let tab_id: String = r.get(0)?;
        let panes: String = r.get(4)?;
        let panes: Vec<Option<String>> = serde_json::from_str(&panes).unwrap_or_default();
        let mut slots: [Option<String>; PANES] = Default::default();
        for (slot, key) in panes.into_iter().take(PANES).enumerate() {
            slots[slot] = key;
        }
        let splits = r
            .get::<_, Option<String>>(6)?
            .and_then(|s| serde_json::from_str::<[[f32; PANES]; 2]>(&s).ok())
            .unwrap_or_default();
        // Missing (a row saved before groups) or damaged: no parked groups.
        let groups = r
            .get::<_, Option<String>>(7)?
            .and_then(|s| serde_json::from_str::<Vec<StoredGroup>>(&s).ok())
            .unwrap_or_default();
        Ok((
            tab_id,
            StoredPanel {
                visible: r.get::<_, i64>(1)? != 0,
                height: r.get::<_, Option<f64>>(2)?.map(|h| h as f32),
                layout: r.get(3)?,
                panes: slots,
                focused_pane: r.get::<_, i64>(5)?.max(0) as usize,
                splits,
                groups,
                tree: r.get::<_, Option<String>>(8)?,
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

    fn panel(layout: &str, panes: [Option<&str>; PANES]) -> StoredPanel {
        StoredPanel {
            visible: true,
            height: Some(310.5),
            layout: layout.into(),
            panes: panes.map(|k| k.map(str::to_string)),
            focused_pane: 1,
            splits: [[1.5, 0.5, 1.0, 1.0], [0.75, 1.25, 1.0, 1.0]],
            groups: Vec::new(),
            tree: None,
        }
    }

    #[test]
    fn parked_split_groups_round_trip() {
        let conn = mem();
        let group = StoredGroup {
            layout: "columns".into(),
            panes: [Some("k3".into()), Some("k4".into()), None, None],
            focused_pane: 1,
            splits: [[1.5, 0.5, 1.0, 1.0], [1.0; PANES]],
            ..StoredGroup::default()
        };
        let p = StoredPanel { groups: vec![group], ..panel("single", [Some("k1"), None, None, None]) };
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap(), vec![(None, p)]);
    }

    #[test]
    fn a_row_saved_before_splits_loads_them_as_zeros() {
        let conn = mem();
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, height, layout, panes, focused_pane)
             VALUES ('', 1, NULL, 'columns', '[]', 0)",
            [],
        )
        .unwrap();
        assert_eq!(load(&conn).unwrap()[0].1.splits, [[0.0; PANES]; 2]);
    }

    #[test]
    fn a_row_with_a_tree_round_trips_and_one_without_loads_none() {
        let conn = mem();
        let tree = r#"{"pane":"k1"}"#.to_string();
        // A row with a tree stores placeholders in the old columns.
        let with = StoredPanel { tree: Some(tree), ..panel("tree", [None, None, None, None]) };
        let without = panel("grid", [None, None, None, None]);
        let (a, b) = (TabId::new(), TabId::new());
        save(&conn, &[(Some(a), with.clone()), (Some(b), without.clone())]).unwrap();
        let loaded = load(&conn).unwrap();
        assert_eq!(loaded.iter().find(|(k, _)| *k == Some(a)).unwrap().1, with);
        assert_eq!(loaded.iter().find(|(k, _)| *k == Some(b)).unwrap().1.tree, None);
    }

    #[test]
    fn a_parked_group_can_carry_a_tree_and_focus() {
        let conn = mem();
        let group = StoredGroup {
            tree: Some(serde_json::json!({"pane": "k3"})),
            focused: Some(2),
            ..StoredGroup::default()
        };
        let p = StoredPanel { groups: vec![group], ..panel("single", [None, None, None, None]) };
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap(), vec![(None, p)]);
        let raw: String = conn.query_row("SELECT groups FROM panel_states", [], |r| r.get(0)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v[0]["tree"], serde_json::json!({"pane": "k3"}));
        assert_eq!(v[0]["focused"], 2);
    }

    #[test]
    fn an_old_group_record_without_tree_fields_still_loads() {
        let conn = mem();
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, layout, panes, focused_pane, groups)
             VALUES ('', 1, 'single', '[]', 0,
               '[{\"layout\":\"columns\",\"panes\":[\"k3\",null,null,null],\"focused_pane\":1,\"splits\":[[1,1,1,1],[1,1,1,1]]}]')",
            [],
        )
        .unwrap();
        let g = &load(&conn).unwrap()[0].1.groups[0];
        assert_eq!((g.layout.as_str(), g.tree.clone(), g.focused), ("columns", None, None));
    }

    #[test]
    fn nothing_stored_loads_empty() {
        assert!(load(&mem()).unwrap().is_empty());
    }

    #[test]
    fn the_implicit_panel_round_trips() {
        let conn = mem();
        let p = panel("columns", [Some("k1"), None, Some("k2"), None]);
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap(), vec![(None, p)]);
    }

    #[test]
    fn a_default_height_round_trips_as_none() {
        let conn = mem();
        let p = StoredPanel { layout: "single".into(), ..StoredPanel::default() };
        save(&conn, &[(None, p.clone())]).unwrap();
        assert_eq!(load(&conn).unwrap()[0].1, p);
    }

    #[test]
    fn each_tabs_panel_round_trips_separately() {
        let conn = mem();
        let rows = vec![
            (Some(TabId::new()), panel("grid", [Some("a"), Some("b"), None, None])),
            (Some(TabId::new()), panel("single", [Some("a"), None, None, None])),
            (Some(TabId::new()), StoredPanel { layout: "single".into(), ..Default::default() }),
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
        save(&conn, &[(None, panel("grid", [None, None, None, None]))]).unwrap();
        let second = vec![(Some(TabId::new()), panel("columns", [Some("x"), None, None, None]))];
        save(&conn, &second).unwrap();
        assert_eq!(load(&conn).unwrap(), second);
    }

    #[test]
    fn a_damaged_panes_value_reads_as_empty_panes() {
        let conn = mem();
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, layout, panes, focused_pane)
             VALUES ('', 1, 'grid', 'not json', 0)",
            [],
        )
        .unwrap();
        let loaded = load(&conn).unwrap();
        assert_eq!(loaded[0].1.panes, <[Option<String>; PANES]>::default());
    }

    #[test]
    fn saving_enqueues_nothing_for_data_sync() {
        let conn = mem();
        save(&conn, &[(None, panel("grid", [Some("a"), None, None, None]))]).unwrap();
        let queued: i64 = conn.query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(queued, 0);
    }
}
