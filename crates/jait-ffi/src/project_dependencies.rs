//! The Project dependency map query (JRAN-104, ADR 0020): a project's issues as rank
//! sections. The graph is desktop's `dep_graph::project_graph`; the layout is in
//! `jait_data::db::project_dependency_map`.

use jait_data::db::project_dependency_map as map;

use crate::{CoreError, JaitCore};

/// One issue row in a rank section.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RankRow {
    /// Local issue id.
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    /// 0 urgent .. 4 no priority.
    pub priority: i32,
    pub priority_label: String,
    /// "after COR-1, COR-2" on every row after Rank 1; null on Rank 1 rows and on
    /// rows linked only by relates/duplicates.
    pub line: Option<String>,
    /// Local ids of the issues `line` names, in the same order.
    pub line_issue_ids: Vec<String>,
    /// Set only for an issue outside the project that a link pulled in: its
    /// project's name, or "No project".
    pub outside_project: Option<String>,
}

/// One rank section. `rank` starts at 1 ("start here").
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RankSection {
    pub rank: u32,
    pub rows: Vec<RankRow>,
}

/// The Project dependency map, Rank 1 first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectDependencyMap {
    pub project_name: String,
    /// Echo of the Active / All switch (true = Active: completed and canceled dropped).
    pub active_only: bool,
    pub ranks: Vec<RankSection>,
}

impl From<map::ProjectDependencyMap> for ProjectDependencyMap {
    fn from(m: map::ProjectDependencyMap) -> Self {
        Self {
            project_name: m.project_name,
            active_only: m.active_only,
            ranks: m
                .ranks
                .into_iter()
                .map(|s| RankSection {
                    rank: s.rank as u32,
                    rows: s
                        .rows
                        .into_iter()
                        .map(|r| RankRow {
                            id: r.id,
                            key: r.key,
                            title: r.title,
                            lane_name: r.lane_name,
                            priority: r.priority_value,
                            priority_label: r.priority_label,
                            line: r.line,
                            line_issue_ids: r.line_issue_ids,
                            outside_project: r.outside_project,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The Project dependency map for the local project `project_id` as rank
    /// sections; `active_only` is desktop's Active (true) / All (false) switch.
    /// `None` when the project does not exist. Synchronous SQLite read: call it off
    /// the main thread, and re-run it on an `EntityKind.Issue` change.
    pub fn project_dependency_map(
        &self,
        project_id: String,
        active_only: bool,
    ) -> Result<Option<ProjectDependencyMap>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        map::project_dependency_map(&conn, &project_id, active_only)
            .map(|m| m.map(ProjectDependencyMap::from))
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LinkKind;
    use jait_core::models::{Project, ProjectStatus};
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::time::{Duration, Instant};

    const N: i64 = 8;

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json(
            "GET",
            "/api/v1/teams/5/lanes",
            json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]),
        );
        let issues: Vec<_> = (1..=N)
            .map(|id| {
                json!({
                    "id": id, "identifier": format!("COR-{id}"), "title": format!("Issue {id}"), "priority": "medium",
                    "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
                    "assignee": null, "creator": null, "project": null, "labels": [],
                    "parent_issue_id": null,
                    "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
                })
            })
            .collect();
        rails.json("GET", "/api/v1/teams/5/issues", json!(issues));
        rails
    }

    /// Issues COR-1..COR-8 (index 0..7) synced, sync stopped. Issues 1..=6 belong to
    /// project "Alpha" (returned id), 7 to project "Beta", 8 to none.
    fn core_with_project(rails: &FakeRails, tag: &str) -> (std::sync::Arc<JaitCore>, Vec<String>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-pdm-{tag}-{}", std::process::id()));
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
        let count = || {
            core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issues", [], |r| r.get::<_, i64>(0)).unwrap()
        };
        while count() != N {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
        core.stop_sync();
        let conn = core.storage().open().unwrap();
        let ids: Vec<String> = (1..=N)
            .map(|n| conn.query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap())
            .collect();
        let team_id: String = conn.query_row("SELECT team_id FROM issues LIMIT 1", [], |r| r.get(0)).unwrap();
        let mk = |id: &str, name: &str| Project {
            id: id.into(),
            remote_id: None,
            team_id: team_id.clone(),
            name: name.into(),
            description: None,
            status: Some(ProjectStatus::Started),
            priority: 0,
            lead_id: None,
            start_date: None,
            due_date: None,
            roadmap_commitment: None,
            velocity_score: 0,
            completed_issues_count: 0,
            total_issues_count: 0,
            progress_percentage: 0,
            behind_schedule: false,
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
        };
        jait_data::db::queries::insert_project(&conn, &mk("proj-alpha", "Alpha")).unwrap();
        jait_data::db::queries::insert_project(&conn, &mk("proj-beta", "Beta")).unwrap();
        for (i, id) in ids.iter().enumerate() {
            let p = match i {
                0..=5 => Some("proj-alpha"),
                6 => Some("proj-beta"),
                _ => None,
            };
            conn.execute("UPDATE issues SET project_id = ?1 WHERE id = ?2", rusqlite::params![p, id]).unwrap();
        }
        (core, ids, "proj-alpha".into())
    }

    fn blocks(core: &JaitCore, ids: &[String], a: usize, b: usize) {
        core.add_link(ids[a - 1].clone(), LinkKind::Blocks, ids[b - 1].clone()).unwrap();
    }

    fn keys(s: &RankSection) -> Vec<&str> {
        s.rows.iter().map(|r| r.key.as_str()).collect()
    }

    fn complete(core: &JaitCore, id: &str) {
        core.storage()
            .open()
            .unwrap()
            .execute("UPDATE issues SET completed_at = '2026-02-01T00:00:00.000Z' WHERE id = ?1", [id])
            .unwrap();
    }

    #[test]
    fn ranks_hold_each_issue_after_everything_that_blocks_it_with_after_lines() {
        let rails = rails();
        let (core, ids, proj) = core_with_project(&rails, "ranks");
        // 1,2 block 3; 3 blocks 4; 1 blocks 4 (so 4 is still rank 3); 5 unlinked; 6 blocks nothing.
        for (a, b) in [(1, 3), (2, 3), (3, 4), (1, 4)] {
            blocks(&core, &ids, a, b);
        }
        let m = core.project_dependency_map(proj, false).unwrap().unwrap();
        assert_eq!(m.project_name, "Alpha");
        assert!(!m.active_only);
        assert_eq!(m.ranks.iter().map(|s| s.rank).collect::<Vec<_>>(), vec![1, 2, 3]);
        let mut first = keys(&m.ranks[0]);
        first.sort();
        assert_eq!(first, vec!["COR-1", "COR-2", "COR-5", "COR-6"]);
        assert!(m.ranks[0].rows.iter().all(|r| r.line.is_none() && r.line_issue_ids.is_empty()));
        assert_eq!(keys(&m.ranks[1]), vec!["COR-3"]);
        assert_eq!(m.ranks[1].rows[0].line.as_deref(), Some("after COR-1, COR-2"));
        assert_eq!(m.ranks[1].rows[0].line_issue_ids, vec![ids[0].clone(), ids[1].clone()]);
        assert_eq!(keys(&m.ranks[2]), vec!["COR-4"]);
        assert_eq!(m.ranks[2].rows[0].line.as_deref(), Some("after COR-1, COR-3"));
        assert_eq!(m.ranks[2].rows[0].outside_project, None);
    }

    #[test]
    fn active_drops_completed_issues_and_all_keeps_them() {
        let rails = rails();
        let (core, ids, proj) = core_with_project(&rails, "active");
        blocks(&core, &ids, 1, 2);
        blocks(&core, &ids, 2, 3);
        complete(&core, &ids[0]);
        let all = core.project_dependency_map(proj.clone(), false).unwrap().unwrap();
        assert_eq!(all.ranks.len(), 3);
        let active = core.project_dependency_map(proj, true).unwrap().unwrap();
        assert!(active.active_only);
        let all_keys: Vec<&str> = active.ranks.iter().flat_map(|s| keys(s)).collect();
        assert!(!all_keys.contains(&"COR-1"));
        assert_eq!(active.ranks.len(), 2);
        assert_eq!(keys(&active.ranks[0]).contains(&"COR-2"), true);
        // COR-2 lost its only blocker with COR-1, so it starts the chain.
        assert_eq!(active.ranks[0].rows.iter().find(|r| r.key == "COR-2").unwrap().line, None);
        assert_eq!(active.ranks[1].rows[0].line.as_deref(), Some("after COR-2"));
    }

    #[test]
    fn an_outside_issue_appears_through_a_link_and_is_labelled_with_its_project() {
        let rails = rails();
        let (core, ids, proj) = core_with_project(&rails, "outside");
        blocks(&core, &ids, 1, 7); // 7 is in Beta
        blocks(&core, &ids, 8, 2); // 8 has no project
        let m = core.project_dependency_map(proj, false).unwrap().unwrap();
        let find = |key: &str| m.ranks.iter().flat_map(|s| &s.rows).find(|r| r.key == key).unwrap();
        assert_eq!(find("COR-7").outside_project.as_deref(), Some("Beta"));
        assert_eq!(find("COR-8").outside_project.as_deref(), Some("No project"));
        assert_eq!(find("COR-1").outside_project, None);
        assert_eq!(find("COR-7").line.as_deref(), Some("after COR-1"));
    }

    #[test]
    fn unknown_project_is_none() {
        let rails = rails();
        let (core, _ids, _proj) = core_with_project(&rails, "unknown");
        assert!(core.project_dependency_map("nope".into(), false).unwrap().is_none());
    }

    #[test]
    fn ranks_match_desktops_project_graph_for_the_same_data() {
        let rails = rails();
        let (core, ids, proj) = core_with_project(&rails, "parity");
        for (a, b) in [(1, 2), (1, 3), (2, 4), (3, 4), (4, 5), (6, 1), (7, 6)] {
            blocks(&core, &ids, a, b);
        }
        core.add_link(ids[7].clone(), LinkKind::RelatesTo, ids[5].clone()).unwrap();
        complete(&core, &ids[3]);
        let conn = core.storage().open().unwrap();
        let project = jait_data::db::queries::get_project(&conn, &proj).unwrap().unwrap();
        let issues = jait_data::db::queries::issues_for_team(&conn, &project.team_id).unwrap();
        let lanes = jait_data::db::queries::lanes_for_team(&conn, &project.team_id).unwrap();
        let projects = jait_data::db::queries::projects_for_team(&conn, &project.team_id).unwrap();
        let deps = jait_data::db::queries::all_issue_dependencies(&conn).unwrap();
        for active in [false, true] {
            let g = jait_core::dep_graph::project_graph(&project, &deps, &issues, &lanes, &projects, active);
            let m = core.project_dependency_map(proj.clone(), active).unwrap().unwrap();
            let want: Vec<(u32, Vec<String>)> = g
                .columns
                .iter()
                .enumerate()
                .map(|(i, c)| (i as u32 + 1, c.iter().map(|n| n.issue.id.clone()).collect()))
                .collect();
            let got: Vec<(u32, Vec<String>)> =
                m.ranks.iter().map(|s| (s.rank, s.rows.iter().map(|r| r.id.clone()).collect())).collect();
            assert_eq!(got, want, "active={active}");
            let outside_want: Vec<Option<String>> =
                g.columns.iter().flatten().map(|n| n.outside_project.clone()).collect();
            let outside_got: Vec<Option<String>> =
                m.ranks.iter().flat_map(|s| &s.rows).map(|r| r.outside_project.clone()).collect();
            assert_eq!(outside_got, outside_want, "active={active}");
        }
    }
}
