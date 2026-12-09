//! Project field and text commands plus their option queries (JRAN-98, ADR 0021).
//! The write is `jait_data::db::project_edit`; this is the UniFFI surface over it.
//! A Roadmap commitment is `set_roadmap_commitment` (JRAN-93), not repeated here.

use jait_core::models::{Priority, ProjectStatus};
use jait_data::db::project_edit as edit;

use crate::{CoreError, EntityChange, EntityKind, JaitCore, ProjectLead};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProjectStatusChoice {
    Backlog,
    Started,
    Paused,
    Completed,
    Cancelled,
}

impl From<ProjectStatusChoice> for ProjectStatus {
    fn from(s: ProjectStatusChoice) -> Self {
        match s {
            ProjectStatusChoice::Backlog => ProjectStatus::Backlog,
            ProjectStatusChoice::Started => ProjectStatus::Started,
            ProjectStatusChoice::Paused => ProjectStatus::Paused,
            ProjectStatusChoice::Completed => ProjectStatus::Completed,
            ProjectStatusChoice::Cancelled => ProjectStatus::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProjectPriorityChoice {
    Urgent,
    High,
    Medium,
    Low,
    NoPriority,
}

impl From<ProjectPriorityChoice> for Priority {
    fn from(p: ProjectPriorityChoice) -> Self {
        match p {
            ProjectPriorityChoice::Urgent => Priority::Urgent,
            ProjectPriorityChoice::High => Priority::High,
            ProjectPriorityChoice::Medium => Priority::Medium,
            ProjectPriorityChoice::Low => Priority::Low,
            ProjectPriorityChoice::NoPriority => Priority::None,
        }
    }
}

/// One entry of a status or priority picker. `value` matches `ProjectScreen.status`
/// (`backlog`..`cancelled`) or `ProjectScreen.priority` ("0".."4").
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectFieldOption {
    pub value: String,
    pub label: String,
}

fn storage(e: rusqlite::Error) -> CoreError {
    CoreError::Storage(e.to_string())
}

impl JaitCore {
    /// Run a project edit; when it wrote something, announce a `Project` change
    /// and let sync push. Refused edits (unknown project, no change, invalid
    /// value) write, queue and announce nothing.
    fn edit_project(
        &self,
        project_id: String,
        f: impl FnOnce(&rusqlite::Connection, &str) -> rusqlite::Result<bool>,
    ) -> Result<(), CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let changed = f(&conn, &project_id).map_err(storage)?;
        drop(conn);
        if changed {
            self.local_write(vec![EntityChange { kind: EntityKind::Project, ids: vec![project_id] }], |_| Ok(()))?;
        }
        Ok(())
    }
}

#[uniffi::export]
impl JaitCore {
    /// Rename a project (trimmed; a blank title is refused). Like every project
    /// command below: written locally, queued for sync, announced with a
    /// `Project` change event, and a no-op (no event, nothing queued) when the
    /// project is unknown or the value is unchanged or invalid.
    pub fn set_project_title(&self, project_id: String, title: String) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_title(c, id, &title))
    }

    /// The description's Markdown source; an empty string clears it.
    pub fn set_project_description(&self, project_id: String, markdown: String) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_description(c, id, &markdown))
    }

    pub fn set_project_status(&self, project_id: String, status: ProjectStatusChoice) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_status(c, id, status.into()))
    }

    pub fn set_project_priority(&self, project_id: String, priority: ProjectPriorityChoice) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_priority(c, id, priority.into()))
    }

    /// `lead_id` is a `ProjectLead.id` from `project_lead_options`; `None` clears
    /// the lead. A member outside the project's team is refused.
    pub fn set_project_lead(&self, project_id: String, lead_id: Option<String>) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_lead(c, id, lead_id.as_deref()))
    }

    /// `YYYY-MM-DD`, or `None` to clear (the clear is pushed to Rails).
    pub fn set_project_start_date(&self, project_id: String, date: Option<String>) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_start_date(c, id, date.as_deref()))
    }

    /// `YYYY-MM-DD`, or `None` to clear (the clear is pushed to Rails).
    pub fn set_project_target_date(&self, project_id: String, date: Option<String>) -> Result<(), CoreError> {
        self.edit_project(project_id, |c, id| edit::set_target_date(c, id, date.as_deref()))
    }

    /// The status picker's entries, in desktop's order.
    pub fn project_status_options(&self) -> Vec<ProjectFieldOption> {
        ["backlog", "started", "paused", "completed", "cancelled"]
            .into_iter()
            .map(|v| {
                let label = v[..1].to_uppercase() + &v[1..];
                ProjectFieldOption { value: v.into(), label }
            })
            .collect()
    }

    /// The priority picker's entries, urgent first.
    pub fn project_priority_options(&self) -> Vec<ProjectFieldOption> {
        (0..=4)
            .map(|n| ProjectFieldOption { value: n.to_string(), label: Priority::from_i32(n).label().to_string() })
            .collect()
    }

    /// The lead picker: the project's team members by name; empty for an unknown project.
    pub fn project_lead_options(&self, project_id: String) -> Result<Vec<ProjectLead>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(edit::lead_options(&conn, &project_id)
            .map_err(storage)?
            .into_iter()
            .map(|(id, name)| ProjectLead { id, name })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, ProjectScreen};
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::{json, Value};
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

    fn project_json() -> Value {
        json!({"id": 31, "name": "Launch", "description": "Ship it.", "status": "started", "priority": "high",
               "lead": {"id": 71, "name": "Ada Lovelace"}, "start_date": "2026-01-01", "due_date": "2026-01-31",
               "velocity_score": 0, "completed_issues_count": 0, "total_issues_count": 0,
               "progress_percentage": 0, "behind_schedule": false, "roadmap_commitment": "now",
               "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"})
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([]));
        rails.json("GET", "/api/v1/teams/5/members", json!([
            {"id": 72, "name": "Grace Hopper", "email": "g@example.com"},
            {"id": 71, "name": "Ada Lovelace", "email": "a@example.com"}]));
        rails.json("GET", "/api/v1/teams/5/projects", json!([project_json()]));
        rails.json("GET", "/api/v1/teams/5/projects/31", project_json());
        rails.on("PATCH", "/api/v1/teams/5/projects/31", |_| Reply::ok(project_json()));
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

    fn setup(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-pedit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(dir.join("jait.db").to_string_lossy().into(), dir.join("files").to_string_lossy().into())
            .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        let count = |t: &str| -> i64 {
            core.storage().open().unwrap().query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap()
        };
        wait_for(|| count("projects") == 1 && count("members") == 2);
        core.stop_sync();
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        std::thread::sleep(Duration::from_millis(100));
        while rx.try_recv().is_ok() {}
        let id = core.storage().open().unwrap()
            .query_row("SELECT id FROM projects WHERE remote_id = 31", [], |r| r.get(0)).unwrap();
        (core, rx, id)
    }

    /// Runs `edit`, then checks: the query shows it at once, one Project change
    /// event fired, the edit is queued (not yet sent), and after a sync Rails got
    /// exactly one PATCH whose project body is returned for `check`.
    fn pushed(tag: &str, edit: impl Fn(&JaitCore, &str), shown: impl Fn(&ProjectScreen)) -> Value {
        let rails = rails();
        let (core, events, id) = setup(&rails, tag);
        edit(&core, &id);
        let changes = events.recv_timeout(WAIT).expect("a change event");
        assert_eq!(changes, vec![EntityChange { kind: EntityKind::Project, ids: vec![id.clone()] }]);
        let s = core.project(id.clone()).unwrap().unwrap();
        shown(&s);
        assert!(s.has_unsynced_changes);
        assert_eq!(queue_len(&core), 1);
        assert!(rails.requests_to("PATCH", "/api/v1/teams/5/projects/31").is_empty());
        core.start_sync().unwrap();
        wait_for(|| queue_len(&core) == 0);
        core.stop_sync();
        let sent = rails.requests_to("PATCH", "/api/v1/teams/5/projects/31");
        assert_eq!(sent.len(), 1);
        assert!(!core.project(id).unwrap().unwrap().has_unsynced_changes);
        sent[0].body.clone().unwrap()["project"].clone()
    }

    #[test]
    fn title_updates_fires_and_pushes() {
        let body = pushed("title", |c, id| c.set_project_title(id.into(), "  Relaunch ".into()).unwrap(),
            |s| assert_eq!(s.title, "Relaunch"));
        assert_eq!(body["name"], "Relaunch");
    }

    #[test]
    fn description_updates_fires_and_pushes() {
        let body = pushed("desc", |c, id| c.set_project_description(id.into(), "# New\nText".into()).unwrap(),
            |s| assert_eq!(s.description, "# New\nText"));
        assert_eq!(body["description"], "# New\nText");
    }

    #[test]
    fn clearing_the_description_pushes_an_empty_one() {
        let body = pushed("desc-clear", |c, id| c.set_project_description(id.into(), "".into()).unwrap(),
            |s| assert_eq!(s.description, ""));
        assert_eq!(body["description"], "");
    }

    #[test]
    fn status_updates_fires_and_pushes() {
        let body = pushed("status", |c, id| c.set_project_status(id.into(), ProjectStatusChoice::Paused).unwrap(),
            |s| assert_eq!((s.status.as_deref(), s.status_label.as_str()), (Some("paused"), "Paused")));
        assert_eq!(body["status"], "paused");
    }

    #[test]
    fn priority_updates_fires_and_pushes() {
        let body = pushed("prio", |c, id| c.set_project_priority(id.into(), ProjectPriorityChoice::Urgent).unwrap(),
            |s| assert_eq!((s.priority, s.priority_label.as_str()), (0, "Urgent")));
        assert_eq!(body["priority"], "urgent");
    }

    #[test]
    fn lead_updates_fires_and_pushes() {
        let body = pushed("lead", |c, id| {
            let grace = c.project_lead_options(id.into()).unwrap().into_iter().find(|l| l.name == "Grace Hopper").unwrap();
            c.set_project_lead(id.into(), Some(grace.id)).unwrap()
        }, |s| assert_eq!(s.lead.as_ref().map(|l| l.name.as_str()), Some("Grace Hopper")));
        assert_eq!(body["lead_id"], 72);
    }

    #[test]
    fn clearing_the_lead_pushes_a_clear() {
        let body = pushed("lead-clear", |c, id| c.set_project_lead(id.into(), None).unwrap(),
            |s| assert_eq!(s.lead, None));
        assert_eq!(body["lead_id"], Value::Null);
        assert!(body.as_object().unwrap().contains_key("lead_id"));
    }

    #[test]
    fn start_date_updates_fires_and_pushes() {
        let body = pushed("start", |c, id| c.set_project_start_date(id.into(), Some("2026-02-03".into())).unwrap(),
            |s| assert_eq!(s.start_date.as_ref().map(|d| d.date.as_str()), Some("2026-02-03")));
        assert_eq!(body["start_date"], "2026-02-03");
    }

    #[test]
    fn target_date_updates_fires_and_pushes() {
        let body = pushed("target", |c, id| c.set_project_target_date(id.into(), Some("2026-03-04".into())).unwrap(),
            |s| assert_eq!(s.target_date.as_ref().map(|d| d.date.as_str()), Some("2026-03-04")));
        assert_eq!(body["due_date"], "2026-03-04");
    }

    #[test]
    fn clearing_a_date_pushes_a_clear() {
        let body = pushed("start-clear", |c, id| c.set_project_start_date(id.into(), None).unwrap(),
            |s| assert_eq!(s.start_date, None));
        assert_eq!(body["start_date"], Value::Null);
        assert!(body.as_object().unwrap().contains_key("start_date"));
        let body = pushed("target-clear", |c, id| c.set_project_target_date(id.into(), None).unwrap(),
            |s| assert_eq!(s.target_date, None));
        assert_eq!(body["due_date"], Value::Null);
        assert!(body.as_object().unwrap().contains_key("due_date"));
    }

    #[test]
    fn a_push_keeps_the_roadmap_commitment_it_was_not_asked_to_change() {
        let body = pushed("keeps", |c, id| c.set_project_title(id.into(), "X".into()).unwrap(), |_| {});
        assert_eq!(body["roadmap_commitment"], "now");
    }

    #[test]
    fn refused_edits_write_nothing_and_stay_quiet() {
        let rails = rails();
        let (core, events, id) = setup(&rails, "refused");
        core.set_project_title(id.clone(), "   ".into()).unwrap(); // blank title
        core.set_project_title(id.clone(), "Launch".into()).unwrap(); // unchanged
        core.set_project_status(id.clone(), ProjectStatusChoice::Started).unwrap(); // unchanged
        core.set_project_start_date(id.clone(), Some("not a date".into())).unwrap();
        core.set_project_lead(id.clone(), Some("nobody".into())).unwrap();
        core.set_project_title("nope".into(), "Y".into()).unwrap(); // unknown project
        assert_eq!(queue_len(&core), 0);
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(core.project(id).unwrap().unwrap().title, "Launch");
    }

    #[test]
    fn option_queries() {
        let rails = rails();
        let (core, _e, id) = setup(&rails, "options");
        let status: Vec<(String, String)> = core.project_status_options().into_iter().map(|o| (o.value, o.label)).collect();
        assert_eq!(status, [("backlog", "Backlog"), ("started", "Started"), ("paused", "Paused"),
                            ("completed", "Completed"), ("cancelled", "Cancelled")]
            .map(|(a, b)| (a.to_string(), b.to_string())));
        let prio: Vec<(String, String)> = core.project_priority_options().into_iter().map(|o| (o.value, o.label)).collect();
        assert_eq!(prio, [("0", "Urgent"), ("1", "High"), ("2", "Medium"), ("3", "Low"), ("4", "No priority")]
            .map(|(a, b)| (a.to_string(), b.to_string())));
        let leads: Vec<String> = core.project_lead_options(id).unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(leads, ["Ada Lovelace", "Grace Hopper"]);
        assert!(core.project_lead_options("nope".into()).unwrap().is_empty());
    }
}
