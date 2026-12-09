//! The Hierarchy outline query (JRAN-88, ADR 0020). Logic is in
//! `jait_data::db::hierarchy_view`; this is the UniFFI surface over it.

use std::collections::HashSet;

use jait_data::db::hierarchy_view as view;

use crate::{CoreError, JaitCore};

/// One line of the outline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HierarchyRow {
    /// Local issue id.
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    /// `#RRGGBB` when the team set one.
    pub lane_color: Option<String>,
    /// Completed or canceled lane: draw dimmed.
    pub closed: bool,
    pub assignee: Option<String>,
    /// 0 for the top-level issue; indent by this.
    pub depth: u32,
    pub has_children: bool,
    /// Its children are showing below it (chevron down); false when collapsed.
    pub expanded: bool,
    /// Closed direct Sub-issues. `None` for a leaf.
    pub done: Option<u32>,
    /// Direct Sub-issues. `None` for a leaf.
    pub total: Option<u32>,
    /// The row to highlight: the issue the page is centred on.
    pub is_focus: bool,
    /// On the path from the top-level issue down to the focus, focus included.
    pub on_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HierarchyScreen {
    pub focus_id: String,
    /// Rows showing, top to bottom. Empty when the issue has no parent and no
    /// Sub-issues ("No parent or sub-issues yet").
    pub rows: Vec<HierarchyRow>,
    /// The tree is deeper than 10 levels; open a deeper issue to see the rest.
    pub truncated: bool,
}

impl From<view::HierarchyOutline> for HierarchyScreen {
    fn from(o: view::HierarchyOutline) -> Self {
        Self {
            focus_id: o.focus_id,
            truncated: o.truncated,
            rows: o
                .rows
                .into_iter()
                .map(|r| HierarchyRow {
                    id: r.id,
                    key: r.key,
                    title: r.title,
                    lane_name: r.lane_name,
                    lane_color: r.lane_color,
                    closed: r.closed,
                    assignee: r.assignee,
                    depth: r.depth as u32,
                    has_children: r.has_children,
                    expanded: r.expanded,
                    done: r.done.map(|n| n as u32),
                    total: r.total.map(|n| n as u32),
                    is_focus: r.is_focus,
                    on_path: r.on_path,
                })
                .collect(),
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The Sub-issue tree `issue_id` sits in, from its top-level issue, as
    /// outline rows; `None` when the issue does not exist. Levels 3 and deeper
    /// start collapsed except the path down to the focus. `toggled` are the
    /// ids the user flipped away from that default (Tab UI state, kept by
    /// Kotlin); a flipped id that is not showing is ignored. Synchronous
    /// SQLite read: call it off the main thread, and re-run it when a change
    /// event names `EntityKind.Issue` or Lane.
    pub fn hierarchy_outline(
        &self,
        issue_id: String,
        toggled: Vec<String>,
    ) -> Result<Option<HierarchyScreen>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let flipped: HashSet<String> = toggled.into_iter().collect();
        view::hierarchy_outline(&conn, &issue_id, &flipped)
            .map(|o| o.map(HierarchyScreen::from))
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn issue_json(id: i64, parent: Option<i64>, lane: i64) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("COR-{id}"), "title": format!("Issue {id}"), "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": lane, "name": "x" },
            "assignee": null, "creator": null, "project": null, "labels": [],
            "parent_issue": parent.map(|p| json!({ "id": p, "identifier": format!("COR-{p}") })),
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    /// 1 -> 2 -> 3 -> 4 -> 5 (a chain five deep) and 1 -> 6; 7 is on its own.
    /// Issues 5 and 6 sit in the completed lane.
    fn synced(tag: &str) -> (Arc<JaitCore>, impl Fn(i64) -> String) {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json(
            "GET",
            "/api/v1/teams/5/lanes",
            json!([
                { "id": 11, "name": "Doing", "color": "#6B7280", "position": 0, "category": "started" },
                { "id": 12, "name": "Done", "color": "#10B981", "position": 1, "category": "completed" }
            ]),
        );
        rails.json(
            "GET",
            "/api/v1/teams/5/issues",
            json!([
                issue_json(1, None, 11),
                issue_json(2, Some(1), 11),
                issue_json(3, Some(2), 11),
                issue_json(4, Some(3), 11),
                issue_json(5, Some(4), 12),
                issue_json(6, Some(1), 12),
                issue_json(7, None, 11)
            ]),
        );
        let dir = std::env::temp_dir().join(format!("jait-ffi-hier-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let count = || core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issues", [], |r| r.get::<_, i64>(0)).unwrap();
        while count() < 7 {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
        core.stop_sync();
        let c2 = core.clone();
        let id = move |n: i64| -> String {
            c2.storage().open().unwrap().query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap()
        };
        std::mem::forget(rails);
        (core, id)
    }

    fn keys(s: &HierarchyScreen) -> Vec<&str> {
        s.rows.iter().map(|r| r.key.as_str()).collect()
    }

    #[test]
    fn rows_depths_and_counts_match_desktops_outline() {
        let (core, id) = synced("rows");
        let s = core.hierarchy_outline(id(1), vec![]).unwrap().unwrap();
        // Depth 3 (issue 4) is shown but collapsed, so 5 is hidden.
        assert_eq!(keys(&s), ["COR-1", "COR-2", "COR-3", "COR-4", "COR-6"]);
        let depths: Vec<u32> = s.rows.iter().map(|r| r.depth).collect();
        assert_eq!(depths, [0, 1, 2, 3, 1]);
        let done_total: Vec<(Option<u32>, Option<u32>)> = s.rows.iter().map(|r| (r.done, r.total)).collect();
        // 1: child 6 is done of 2; 2, 3, 4 have one open/one done child; 6 is a leaf.
        assert_eq!(
            done_total,
            [(Some(1), Some(2)), (Some(0), Some(1)), (Some(0), Some(1)), (Some(1), Some(1)), (None, None)]
        );
        let four = &s.rows[3];
        assert!(four.has_children && !four.expanded);
        assert!(s.rows[2].expanded);
        assert!(s.rows[4].closed && !s.rows[0].closed);
        assert_eq!(s.rows[4].lane_name, "Done");
        assert!(!s.truncated);
    }

    #[test]
    fn the_focus_path_is_marked_and_stays_open_from_any_issue_in_the_tree() {
        let (core, id) = synced("path");
        let s = core.hierarchy_outline(id(5), vec![]).unwrap().unwrap();
        // Same tree from the top-level issue, with the path to 5 opened.
        assert_eq!(keys(&s), ["COR-1", "COR-2", "COR-3", "COR-4", "COR-5", "COR-6"]);
        let focus: Vec<&str> = s.rows.iter().filter(|r| r.is_focus).map(|r| r.key.as_str()).collect();
        assert_eq!(focus, ["COR-5"]);
        let on_path: Vec<&str> = s.rows.iter().filter(|r| r.on_path).map(|r| r.key.as_str()).collect();
        assert_eq!(on_path, ["COR-1", "COR-2", "COR-3", "COR-4", "COR-5"]);
        assert_eq!(s.focus_id, id(5));
    }

    #[test]
    fn toggled_ids_flip_the_default_both_ways() {
        let (core, id) = synced("toggle");
        let opened = core.hierarchy_outline(id(1), vec![id(4)]).unwrap().unwrap();
        assert_eq!(keys(&opened), ["COR-1", "COR-2", "COR-3", "COR-4", "COR-5", "COR-6"]);
        let closed = core.hierarchy_outline(id(1), vec![id(2)]).unwrap().unwrap();
        assert_eq!(keys(&closed), ["COR-1", "COR-2", "COR-6"]);
        assert!(!closed.rows[1].expanded && closed.rows[1].has_children);
    }

    #[test]
    fn an_issue_with_no_relations_has_no_rows_and_an_unknown_issue_is_none() {
        let (core, id) = synced("empty");
        let s = core.hierarchy_outline(id(7), vec![]).unwrap().unwrap();
        assert!(s.rows.is_empty() && !s.truncated);
        assert!(core.hierarchy_outline("nope".into(), vec![]).unwrap().is_none());
    }

    #[test]
    fn a_local_reparent_shows_at_once() {
        let (core, id) = synced("reparent");
        core.detach(id(6)).unwrap();
        let s = core.hierarchy_outline(id(1), vec![]).unwrap().unwrap();
        assert_eq!(keys(&s), ["COR-1", "COR-2", "COR-3", "COR-4"]);
        assert_eq!(s.rows[0].total, Some(1));
    }
}
