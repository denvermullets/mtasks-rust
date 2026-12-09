//! Jump search (I16, ADR 0016): the phone's Command palette. One query over
//! issues, teams, projects and Dashboards (Saved views are left out, ADR 0018),
//! ranked like the desktop palette (`src/palette_results.rs`) for the same text:
//!
//! - A typed query ranks matching teams first, then issues, then projects, then
//!   Dashboards. A blank query lists teams, projects and Dashboards (no issues).
//! - Issues use the shared matcher (`jait_core::issue_match`). Desktop puts the
//!   selected team's issues first; the phone has none, so issues sort by highest
//!   team number first, unnumbered issues last, ties in input order.
//! - Teams and projects and Dashboards match by case-insensitive name substring
//!   (a team also by identifier).
//! - At most [`MAX_ROWS`] results.
//!
//! Desktop's palette also offers commands, Tabs, Terminals and team sub-page
//! rows ("Core › Projects"); none of those are Jump targets on the phone.

use jait_core::issue_match::IssueQuery;
use jait_core::models::Team;
use jait_data::db::queries::{SearchableIssue, SearchableProject};
use jait_data::db::{dashboards, queries};

use crate::{CoreError, JaitCore};

/// Most results Jump ever returns (desktop's `MAX_ROWS`).
pub const MAX_ROWS: usize = 20;

/// What a Jump result opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum JumpKind {
    /// `target_id` is the issue's local id.
    Issue,
    /// `target_id` is the team's local id; opens its board.
    Team,
    /// `target_id` is the project's local id; `team_id` is its team.
    Project,
    /// `target_id` is the Dashboard's local id.
    Dashboard,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JumpResult {
    pub kind: JumpKind,
    /// The row's first line: "COR-12", the team, project or Dashboard name.
    pub primary: String,
    /// The row's second line: "Title · Team name", the team key, the team name, or empty.
    pub secondary: String,
    /// Local row id of the thing to open.
    pub target_id: String,
    /// The owning team's local id for an issue or project, else null.
    pub team_id: Option<String>,
}

/// Everything Jump searches, as plain data so the ranking is a pure function.
pub(crate) struct JumpData {
    pub issues: Vec<SearchableIssue>,
    pub teams: Vec<Team>,
    pub projects: Vec<SearchableProject>,
    /// (local id, name), in sidebar order.
    pub dashboards: Vec<(String, String)>,
}

fn name_matches(needle: &str, name: &str) -> bool {
    name.to_lowercase().contains(needle)
}

pub(crate) fn jump_results(query: &str, data: &JumpData) -> Vec<JumpResult> {
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    if !needle.is_empty() {
        push_teams(&needle, data, &mut rows);
    }
    push_issues(query, data, &mut rows);
    if needle.is_empty() {
        push_teams(&needle, data, &mut rows);
    }
    push_projects(&needle, data, &mut rows);
    push_dashboards(&needle, data, &mut rows);
    rows.truncate(MAX_ROWS);
    rows
}

fn push_issues(query: &str, data: &JumpData, rows: &mut Vec<JumpResult>) {
    let query = IssueQuery::parse(query);
    let mut found: Vec<&SearchableIssue> =
        data.issues.iter().filter(|s| query.matches(&s.issue, &s.team_identifier)).collect();
    // Desktop ranks the selected team's issues first; the phone has no selected
    // team, so every issue is "other team": highest number first, unnumbered last,
    // ties in input order (stable sort).
    found.sort_by_key(|s| std::cmp::Reverse(s.issue.team_number));
    for s in found {
        let number = s.issue.team_number.map_or_else(|| "\u{2014}".to_string(), |n| n.to_string());
        rows.push(JumpResult {
            kind: JumpKind::Issue,
            primary: format!("{}-{number}", s.team_identifier),
            secondary: format!("{} \u{b7} {}", s.issue.title, s.team_name),
            target_id: s.issue.id.clone(),
            team_id: Some(s.issue.team_id.clone()),
        });
    }
}

fn push_teams(needle: &str, data: &JumpData, rows: &mut Vec<JumpResult>) {
    for t in &data.teams {
        if t.archived_at.is_none() && (name_matches(needle, &t.name) || name_matches(needle, &t.identifier)) {
            rows.push(JumpResult {
                kind: JumpKind::Team,
                primary: t.name.clone(),
                secondary: t.identifier.clone(),
                target_id: t.id.clone(),
                team_id: None,
            });
        }
    }
}

fn push_projects(needle: &str, data: &JumpData, rows: &mut Vec<JumpResult>) {
    for p in &data.projects {
        if name_matches(needle, &p.name) {
            rows.push(JumpResult {
                kind: JumpKind::Project,
                primary: p.name.clone(),
                secondary: p.team_name.clone(),
                target_id: p.id.clone(),
                team_id: Some(p.team_id.clone()),
            });
        }
    }
}

fn push_dashboards(needle: &str, data: &JumpData, rows: &mut Vec<JumpResult>) {
    for (id, name) in &data.dashboards {
        if name_matches(needle, name) {
            rows.push(JumpResult {
                kind: JumpKind::Dashboard,
                primary: name.clone(),
                secondary: String::new(),
                target_id: id.clone(),
                team_id: None,
            });
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// Jump: issues, teams, projects and Dashboards matching `query`, best first
    /// (see the module docs for the order). Never returns Saved views.
    /// Synchronous SQLite read: call it off the main thread.
    pub fn jump_search(&self, query: String) -> Result<Vec<JumpResult>, CoreError> {
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let blank = query.trim().is_empty();
        let data = JumpData {
            issues: if blank { Vec::new() } else { queries::searchable_issues(&conn).map_err(storage)? },
            teams: queries::all_teams(&conn).map_err(storage)?,
            projects: queries::searchable_projects(&conn).map_err(storage)?,
            dashboards: dashboards::list(&conn)
                .map_err(storage)?
                .into_iter()
                .map(|d| (d.id, d.name))
                .collect(),
        };
        Ok(jump_results(&query, &data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, EntityChange};
    use jait_data::fake_rails::FakeRails;
    use serde_json::{json, Value};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Recorder(Mutex<Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn issue(id: i64, n: i64, title: &str) -> Value {
        json!({
            "id": id, "identifier": format!("X-{n}"), "title": title, "priority": "low",
            "estimate": null, "due_date": null, "lane": {"id": 11, "name": "Backlog"},
            "assignee": null, "creator": null, "project": null, "labels": [],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z",
        })
    }

    fn project(id: i64, name: &str) -> Value {
        json!({"id": id, "name": name, "description": null, "status": "started", "priority": "no_priority",
               "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
               "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
               "behind_schedule": false, "roadmap_commitment": null, "files": [],
               "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"})
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json(
            "GET",
            "/api/v1/me",
            json!({"id": 7, "name": "F", "email": "f@e.com", "token": {"name": "t", "scopes": ["read", "write"]}}),
        );
        rails.json(
            "GET",
            "/api/v1/teams",
            json!([
                {"id": 1, "name": "Mobile", "identifier": "MOB", "role": "owner"},
                {"id": 2, "name": "Web", "identifier": "WEB", "role": "member"},
            ]),
        );
        for team in [1, 2] {
            rails.json(
                "GET",
                &format!("/api/v1/teams/{team}/lanes"),
                json!([{"id": 10 + team, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"}]),
            );
        }
        rails.json(
            "GET",
            "/api/v1/teams/1/issues",
            json!([issue(21, 1, "Fix mobile login"), issue(22, 2, "Login screen"), issue(23, 12, "Unrelated")]),
        );
        rails.json("GET", "/api/v1/teams/2/issues", json!([issue(31, 3, "Web login form")]));
        rails.json("GET", "/api/v1/teams/1/projects", json!([project(41, "Login revamp")]));
        rails.json("GET", "/api/v1/teams/1/projects/41", project(41, "Login revamp"));
        rails.json(
            "GET",
            "/api/v1/dashboards",
            json!([
                {"id": 1, "name": "Login watch", "position": 0, "updated_at": "2026-01-01T00:00:00Z", "groups": []},
                {"id": 2, "name": "Other", "position": 1, "updated_at": "2026-01-01T00:00:00Z", "groups": []},
            ]),
        );
        rails.json(
            "GET",
            "/api/v1/saved_views",
            json!([{"id": 9, "team_id": 1, "name": "Login saved view", "updated_at": "2026-01-01T00:00:00Z"}]),
        );
        rails
    }

    fn synced(rails: &FakeRails, tag: &str) -> Arc<JaitCore> {
        let dir = std::env::temp_dir().join(format!("jait-ffi-jump-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let (tx, rx): (_, Receiver<Vec<EntityChange>>) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        core.start_sync().unwrap();
        rx.recv_timeout(Duration::from_secs(10)).expect("a change event");
        core.stop_sync();
        core
    }

    fn rows(core: &JaitCore, q: &str) -> Vec<(JumpKind, String)> {
        core.jump_search(q.into()).unwrap().into_iter().map(|r| (r.kind, r.primary)).collect()
    }

    #[test]
    fn a_typed_query_ranks_teams_then_issues_then_projects_then_dashboards() {
        let core = synced(&rails(), "rank");
        let got = rows(&core, "login");
        assert_eq!(
            got,
            [
                (JumpKind::Issue, "WEB-3".to_string()),
                (JumpKind::Issue, "MOB-2".to_string()),
                (JumpKind::Issue, "MOB-1".to_string()),
                (JumpKind::Project, "Login revamp".to_string()),
                (JumpKind::Dashboard, "Login watch".to_string()),
            ]
        );
        // A query that names a team ranks the team first.
        let got = rows(&core, "mob");
        assert_eq!(got[0], (JumpKind::Team, "Mobile".to_string()));
    }

    #[test]
    fn each_result_carries_its_kind_and_target() {
        let core = synced(&rails(), "target");
        let all = core.jump_search("login".into()).unwrap();
        let issue = all.iter().find(|r| r.primary == "MOB-1").unwrap();
        assert_eq!(issue.secondary, "Fix mobile login \u{b7} Mobile");
        assert!(issue.team_id.is_some() && !issue.target_id.is_empty());
        let project = all.iter().find(|r| r.kind == JumpKind::Project).unwrap();
        assert_eq!(project.secondary, "Mobile");
        assert_eq!(project.team_id, issue.team_id);
        let dash = all.iter().find(|r| r.kind == JumpKind::Dashboard).unwrap();
        assert_eq!(dash.team_id, None);
        let team = &core.jump_search("web".into()).unwrap()[0];
        assert_eq!((team.kind, team.secondary.as_str()), (JumpKind::Team, "WEB"));
        assert_eq!(team.target_id, core.jump_search("web".into()).unwrap()[0].target_id);
    }

    #[test]
    fn issue_identifiers_match_exactly_like_the_palette() {
        let core = synced(&rails(), "ident");
        assert_eq!(rows(&core, "MOB-1"), [(JumpKind::Issue, "MOB-1".to_string())]);
        assert_eq!(rows(&core, "2"), [(JumpKind::Issue, "MOB-2".to_string())]); // not MOB-12
        assert_eq!(rows(&core, "web-3"), [(JumpKind::Issue, "WEB-3".to_string())]);
    }

    #[test]
    fn saved_views_are_never_returned() {
        let core = synced(&rails(), "views");
        for q in ["login", "saved", "", "view"] {
            let got = core.jump_search(q.into()).unwrap();
            assert!(!format!("{got:?}").contains("saved view"), "{q}");
        }
    }

    #[test]
    fn a_blank_query_lists_teams_projects_and_dashboards_but_no_issues() {
        let core = synced(&rails(), "blank");
        let got = rows(&core, "  ");
        assert_eq!(
            got.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            [JumpKind::Team, JumpKind::Team, JumpKind::Project, JumpKind::Dashboard, JumpKind::Dashboard]
        );
    }

    #[test]
    fn results_are_capped_at_twenty() {
        let rails = rails();
        let many: Vec<Value> = (1..=30).map(|n| issue(100 + n, n, "Bulk item")).collect();
        rails.json("GET", "/api/v1/teams/1/issues", json!(many));
        let core = synced(&rails, "cap");
        assert_eq!(core.jump_search("bulk".into()).unwrap().len(), MAX_ROWS);
    }

    #[test]
    fn nothing_matches_before_sync_or_for_nonsense() {
        let rails = rails();
        let core = synced(&rails, "none");
        assert!(core.jump_search("zzzzqq".into()).unwrap().is_empty());
    }
}
