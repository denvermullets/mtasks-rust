//! A team's projects sectioned by Roadmap commitment (JRAN-93, ADR 0021), and the
//! command that changes a project's commitment. Logic lives in
//! `jait_data::db::team_projects`; this is the UniFFI surface over it.

use jait_core::models::RoadmapCommitment;
use jait_data::db::team_projects as view;

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// Where a project sits on the Roadmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Commitment {
    Now,
    Next,
    Later,
}

impl From<Commitment> for RoadmapCommitment {
    fn from(c: Commitment) -> Self {
        match c {
            Commitment::Now => RoadmapCommitment::Now,
            Commitment::Next => RoadmapCommitment::Next,
            Commitment::Later => RoadmapCommitment::Later,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectRow {
    /// Local project id (what `EntityKind.Project` change events carry).
    pub id: String,
    /// "PROJ-360"; absent until the project has synced.
    pub key: Option<String>,
    pub name: String,
    /// `backlog`, `started`, `paused` or `cancelled`; absent when the server sent none.
    pub status: Option<String>,
    /// "Started", or "No status".
    pub status_label: String,
    /// `YYYY-MM-DD`.
    pub target_date: Option<String>,
    /// "Jul 6", or "Jul 6, 2027" in another year.
    pub target_label: Option<String>,
    /// 0 to 100.
    pub progress: u8,
    /// Behind its pace: show the bar in the danger colour.
    pub behind: bool,
    /// A change to this project has not synced yet (⏳).
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectSection {
    /// `now`, `next`, `later` or `none`.
    pub key: String,
    /// "Now", "Next", "Later" or "Not on the Roadmap".
    pub title: String,
    /// Desktop's lane subtitle; absent for "Not on the Roadmap".
    pub subtitle: Option<String>,
    pub rows: Vec<ProjectRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamProjectsScreen {
    /// Now, Next, Later, Not on the Roadmap: always all four, in that order.
    pub sections: Vec<ProjectSection>,
}

impl From<view::ProjectSection> for ProjectSection {
    fn from(s: view::ProjectSection) -> Self {
        Self {
            key: s.key.into(),
            title: s.title.into(),
            subtitle: s.subtitle.map(Into::into),
            rows: s
                .rows
                .into_iter()
                .map(|r| ProjectRow {
                    id: r.id,
                    key: r.key,
                    name: r.name,
                    status: r.status,
                    status_label: r.status_label,
                    target_date: r.target_date,
                    target_label: r.target_label,
                    progress: r.progress,
                    behind: r.behind,
                    pending: r.pending,
                })
                .collect(),
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The team's Projects page: Now, Next, Later and Not on the Roadmap, each row
    /// ready to show. Completed projects are left out, as on desktop's Roadmap.
    /// `None` for an unknown team. Synchronous SQLite read: call it off the main
    /// thread, and re-run it on a change event naming `EntityKind.Project`.
    pub fn team_projects(&self, team_id: String) -> Result<Option<TeamProjectsScreen>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        if !jait_data::db::queries::all_teams(&conn).map_err(storage)?.iter().any(|t| t.id == team_id) {
            return Ok(None);
        }
        let today = chrono::Local::now().date_naive();
        let sections = view::team_projects(&conn, &team_id, today).map_err(storage)?;
        Ok(Some(TeamProjectsScreen { sections: sections.into_iter().map(Into::into).collect() }))
    }

    /// Put a project in a Roadmap lane, or take it off with `None`. Written
    /// locally, queued for sync, and announced with a `Project` change event.
    /// Does nothing (no event, no queue entry) when the project is unknown or
    /// already there.
    pub fn set_roadmap_commitment(
        &self,
        project_id: String,
        commitment: Option<Commitment>,
    ) -> Result<(), CoreError> {
        let c = commitment.map(RoadmapCommitment::from);
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let changed = view::set_roadmap_commitment(&conn, &project_id, c)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        drop(conn);
        if changed {
            self.local_write(vec![EntityChange { kind: EntityKind::Project, ids: vec![project_id] }], |_| Ok(()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeListener;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(10);

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn project(id: i64, name: &str, status: &str, due: Option<&str>, commitment: Option<&str>, pct: i64) -> serde_json::Value {
        json!({"id": id, "name": name, "description": null, "status": status, "priority": "no_priority",
               "lead": null, "start_date": null, "due_date": due, "velocity_score": 0,
               "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": pct,
               "behind_schedule": false, "roadmap_commitment": commitment,
               "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"})
    }

    /// Core (team 5): Now has Late (due 2027-03-01) and Early (due 2027-01-05) and
    /// Undated; Next has Next-up; Later has Someday; off the Roadmap: Zebra, apple,
    /// and a completed project. Ops (team 6) has its own Now project.
    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 6, "name": "Ops", "identifier": "OPS", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([]));
        rails.json("GET", "/api/v1/teams/6/lanes", json!([]));
        rails.json("GET", "/api/v1/teams/5/members", json!([]));
        rails.json("GET", "/api/v1/teams/6/members", json!([]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([]));
        rails.json("GET", "/api/v1/teams/6/issues", json!([]));
        let core = vec![
            project(31, "Late", "started", Some("2027-03-01"), Some("now"), 40),
            project(32, "Undated", "backlog", None, Some("now"), 0),
            project(33, "Early", "started", Some("2027-01-05"), Some("now"), 75),
            project(34, "Next-up", "paused", Some("2027-06-01"), Some("next"), 10),
            project(35, "Someday", "backlog", None, Some("later"), 0),
            project(36, "Zebra", "backlog", None, None, 0),
            project(37, "apple", "started", Some("2027-02-02"), None, 5),
            project(38, "Shipped", "completed", None, Some("now"), 100),
        ];
        rails.json("GET", "/api/v1/teams/5/projects", json!(core));
        for p in &core {
            let id = p["id"].as_i64().unwrap();
            rails.json("GET", &format!("/api/v1/teams/5/projects/{id}"), p.clone());
        }
        let ops = project(39, "Ops now", "started", None, Some("now"), 0);
        rails.json("GET", "/api/v1/teams/6/projects", json!([ops.clone()]));
        rails.json("GET", "/api/v1/teams/6/projects/39", ops);
        rails.on("PATCH", "/api/v1/teams/5/projects/37", |_| {
            Reply::ok(project(37, "apple", "started", Some("2027-02-02"), Some("next"), 5))
        });
        rails
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + WAIT;
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-projects-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        let count = |t: &str| -> i64 {
            core.storage().open().unwrap().query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap()
        };
        wait_for(|| count("projects") == 9);
        core.stop_sync();
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        std::thread::sleep(Duration::from_millis(100));
        while rx.try_recv().is_ok() {}
        let team = core.team_list().unwrap().into_iter().find(|t| t.name == "Core").unwrap().id;
        (core, rx, team)
    }

    fn names(s: &ProjectSection) -> Vec<&str> {
        s.rows.iter().map(|r| r.name.as_str()).collect()
    }

    fn project_id(core: &JaitCore, name: &str) -> String {
        core.storage().open().unwrap()
            .query_row("SELECT id FROM projects WHERE name = ?1", [name], |r| r.get(0)).unwrap()
    }

    #[test]
    fn sections_and_order_match_desktops_roadmap() {
        let (core, _e, team) = synced(&rails(), "sections");
        let screen = core.team_projects(team).unwrap().unwrap();
        let keys: Vec<_> = screen.sections.iter().map(|s| (s.key.as_str(), s.title.as_str())).collect();
        assert_eq!(keys, [("now", "Now"), ("next", "Next"), ("later", "Later"), ("none", "Not on the Roadmap")]);
        let subs: Vec<_> = screen.sections.iter().map(|s| s.subtitle.as_deref()).collect();
        assert_eq!(subs, [
            Some("Shipping in the next ~6 weeks"),
            Some("Starting once Now slots open"),
            Some("On the radar, not committed"),
            None]);
        // Lanes: target date ascending, undated last. Completed projects are hidden.
        assert_eq!(names(&screen.sections[0]), ["Early", "Late", "Undated"]);
        assert_eq!(names(&screen.sections[1]), ["Next-up"]);
        assert_eq!(names(&screen.sections[2]), ["Someday"]);
        // Off the Roadmap: by name, ignoring case; only this team's projects.
        assert_eq!(names(&screen.sections[3]), ["apple", "Zebra"]);
    }

    #[test]
    fn a_row_carries_status_target_date_and_progress() {
        let (core, _e, team) = synced(&rails(), "rows");
        let screen = core.team_projects(team).unwrap().unwrap();
        let early = &screen.sections[0].rows[0];
        assert_eq!(early.key.as_deref(), Some("PROJ-33"));
        assert_eq!(early.status.as_deref(), Some("started"));
        assert_eq!(early.status_label, "Started");
        assert_eq!(early.target_date.as_deref(), Some("2027-01-05"));
        assert!(early.target_label.as_deref().unwrap().starts_with("Jan 5"));
        assert_eq!(early.progress, 75);
        assert!(!early.pending);
        let undated = &screen.sections[0].rows[2];
        assert_eq!((undated.target_date.clone(), undated.target_label.clone()), (None, None));
        assert_eq!(undated.status_label, "Backlog");
    }

    #[test]
    fn an_unknown_team_has_no_screen() {
        let (core, _e, _) = synced(&rails(), "unknown");
        assert_eq!(core.team_projects("nope".into()).unwrap(), None);
    }

    #[test]
    fn a_commitment_change_moves_the_row_at_once_fires_an_event_and_is_pushed() {
        let rails = rails();
        let (core, events, team) = synced(&rails, "change");
        let apple = project_id(&core, "apple");

        core.set_roadmap_commitment(apple.clone(), Some(Commitment::Next)).unwrap();
        let changes = events.recv_timeout(WAIT).expect("a change event");
        assert_eq!(changes, vec![EntityChange { kind: EntityKind::Project, ids: vec![apple.clone()] }]);

        let screen = core.team_projects(team.clone()).unwrap().unwrap();
        assert_eq!(names(&screen.sections[1]), ["apple", "Next-up"]);
        assert_eq!(names(&screen.sections[3]), ["Zebra"]);
        assert!(screen.sections[1].rows[0].pending, "shows as unsynced");
        assert_eq!(queue_len(&core), 1);
        assert!(rails.requests_to("PATCH", "/api/v1/teams/5/projects/37").is_empty());

        core.start_sync().unwrap();
        wait_for(|| queue_len(&core) == 0);
        core.stop_sync();
        let sent = rails.requests_to("PATCH", "/api/v1/teams/5/projects/37");
        assert_eq!(sent.len(), 1);
        let body = sent[0].body.clone().unwrap().to_string();
        assert!(body.contains("\"roadmap_commitment\":\"next\""), "{body}");
        let screen = core.team_projects(team).unwrap().unwrap();
        assert!(!screen.sections[1].rows[0].pending);
    }

    #[test]
    fn removing_a_project_from_the_roadmap_moves_it_to_the_last_section() {
        let rails = rails();
        let (core, _e, team) = synced(&rails, "remove");
        let late = project_id(&core, "Late");
        core.set_roadmap_commitment(late, None).unwrap();
        let screen = core.team_projects(team).unwrap().unwrap();
        assert_eq!(names(&screen.sections[0]), ["Early", "Undated"]);
        assert_eq!(names(&screen.sections[3]), ["apple", "Late", "Zebra"]);
        assert_eq!(queue_len(&core), 1);

        // The push sends an explicit null (JRAN-98's tri-state ProjectParams), so Rails clears it.
        core.start_sync().unwrap();
        wait_for(|| queue_len(&core) == 0);
        core.stop_sync();
        let sent = rails.requests_to("PATCH", "/api/v1/teams/5/projects/31");
        assert_eq!(sent.len(), 1);
        assert!(sent[0].body.clone().unwrap().to_string().contains("\"roadmap_commitment\":null"));
    }

    #[test]
    fn setting_the_commitment_it_already_has_or_an_unknown_project_does_nothing() {
        let (core, events, _) = synced(&rails(), "noop");
        let late = project_id(&core, "Late");
        core.set_roadmap_commitment(late, Some(Commitment::Now)).unwrap();
        core.set_roadmap_commitment("nope".into(), Some(Commitment::Now)).unwrap();
        assert_eq!(queue_len(&core), 0);
        assert!(events.try_recv().is_err());
    }
}
