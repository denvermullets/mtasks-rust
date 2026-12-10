//! The issue screen's edit commands and picker options (JRAN-55, ADR 0019).
//! Logic is in `jait_data::db::issue_edit`. Each command writes locally, queues
//! an `issue/update` push, and fires one `EntityChange{Issue, [id]}`; a command
//! that changes nothing (same value) fires and queues nothing.

use jait_data::db::issue_edit as edit;

use crate::changes::{EntityChange, EntityKind};
use crate::{CoreError, JaitCore};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LaneOption {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PriorityOption {
    /// What `setIssuePriority` takes.
    pub value: i32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemberOption {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LabelOption {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    /// Among the five most-used labels (desktop lists these first as "frequent").
    pub frequent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectOption {
    pub id: String,
    /// "Launch", or "OPS · Launch" for another team's project.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EstimateOption {
    /// What `setIssueEstimate` takes.
    pub points: f64,
    /// "1 point", "3 points".
    pub label: String,
}

/// Every picker's choices for one issue's team, in desktop order. "No
/// assignee", "No project", "No estimate" and "no due date" are the `null`
/// arguments of the commands, not entries here.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IssueOptions {
    /// By board position.
    pub lanes: Vec<LaneOption>,
    /// No priority, Urgent, High, Medium, Low.
    pub priorities: Vec<PriorityOption>,
    /// By name.
    pub members: Vec<MemberOption>,
    /// Most used first (ties and the rest by name, ignoring case).
    pub labels: Vec<LabelOption>,
    pub estimates: Vec<EstimateOption>,
    /// The team's own projects, then other teams' (by team key, then name).
    pub projects: Vec<ProjectOption>,
}

impl From<edit::IssueOptions> for IssueOptions {
    fn from(o: edit::IssueOptions) -> Self {
        Self {
            lanes: o.lanes.into_iter().map(|l| LaneOption { id: l.id, name: l.name, color: l.color }).collect(),
            priorities: o.priorities.into_iter().map(|p| PriorityOption { value: p.value, label: p.label }).collect(),
            members: o.members.into_iter().map(|m| MemberOption { id: m.id, name: m.name }).collect(),
            labels: o
                .labels
                .into_iter()
                .map(|l| LabelOption { id: l.id, name: l.name, color: l.color, frequent: l.frequent })
                .collect(),
            estimates: o.estimates.into_iter().map(|e| EstimateOption { points: e.points, label: e.label }).collect(),
            projects: o.projects.into_iter().map(|p| ProjectOption { id: p.id, name: p.name }).collect(),
        }
    }
}

fn refused(e: edit::EditError) -> CoreError {
    CoreError::Storage(e.to_string())
}

impl JaitCore {
    pub(crate) fn edit_issue(
        &self,
        issue_id: &str,
        f: impl FnOnce(&rusqlite::Connection) -> Result<bool, edit::EditError>,
    ) -> Result<(), CoreError> {
        self.local_command(|conn| {
            Ok(f(conn).map_err(refused)?.then(|| {
                vec![EntityChange { kind: EntityKind::Issue, ids: vec![issue_id.to_string()] }]
            }))
        })
    }
}

#[uniffi::export]
impl JaitCore {
    /// What the pickers offer for the local issue `issue_id` (its team's
    /// values); `None` if the issue is unknown. Blocking read: call off the
    /// main thread. Re-run on Lane, Member, Label or Project change events.
    pub fn issue_options(&self, issue_id: String) -> Result<Option<IssueOptions>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let Some(issue) = jait_data::db::queries::get_issue(&conn, &issue_id).map_err(storage)? else {
            return Ok(None);
        };
        edit::options_for_team(&conn, &issue.team_id, issue.estimate)
            .map(|o| Some(o.into()))
            .map_err(storage)
    }

    /// What the New issue form's pickers offer for local team `team_id`: the same
    /// shape and order as `issueOptions`, with no current estimate to keep in the
    /// scale. `None` if the team is unknown. Blocking read: call off the main
    /// thread.
    pub fn new_issue_options(&self, team_id: String) -> Result<Option<IssueOptions>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let teams = jait_data::db::queries::all_teams(&conn).map_err(storage)?;
        if !teams.iter().any(|t| t.id == team_id) {
            return Ok(None);
        }
        edit::options_for_team(&conn, &team_id, None).map(|o| Some(o.into())).map_err(storage)
    }

    /// Set the title (trimmed; blank is refused with `CoreException.Storage`).
    pub fn set_issue_title(&self, issue_id: String, title: String) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_title(c, &issue_id, &title))
    }

    /// Set the Markdown body; blank clears it.
    pub fn set_issue_body(&self, issue_id: String, body: String) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_body(c, &issue_id, &body))
    }

    /// Move to Lane `lane_id` (one of `issueOptions().lanes`).
    pub fn set_issue_lane(&self, issue_id: String, lane_id: String) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_lane(c, &issue_id, &lane_id))
    }

    /// `priority` 0 urgent .. 4 no priority.
    pub fn set_issue_priority(&self, issue_id: String, priority: i32) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_priority(c, &issue_id, priority))
    }

    /// `null` unassigns.
    pub fn set_issue_assignee(&self, issue_id: String, member_id: Option<String>) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_assignee(c, &issue_id, member_id.as_deref()))
    }

    /// Replace the issue's whole label set (empty detaches all).
    pub fn set_issue_labels(&self, issue_id: String, label_ids: Vec<String>) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_labels(c, &issue_id, &label_ids))
    }

    /// Points from `issueOptions().estimates`; `null` clears.
    pub fn set_issue_estimate(&self, issue_id: String, points: Option<f64>) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_estimate(c, &issue_id, points))
    }

    /// `YYYY-MM-DD`; `null` clears.
    pub fn set_issue_due_date(&self, issue_id: String, date: Option<String>) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_due_date(c, &issue_id, date.as_deref()))
    }

    /// A project from `issueOptions().projects`; `null` clears.
    pub fn set_issue_project(&self, issue_id: String, project_id: Option<String>) -> Result<(), CoreError> {
        self.edit_issue(&issue_id, |c| edit::set_project(c, &issue_id, project_id.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{core_for, issue_json, listen, rails_with_issue, synced_issue, WAIT};
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::{json, Value};
    use std::sync::Arc;

    const PATCH: &str = "/api/v1/teams/5/issues/21";

    /// The standard fake plus a second Lane, member, label and project.
    fn rails() -> FakeRails {
        let rails = rails_with_issue();
        rails.json("GET", "/api/v1/teams/5/lanes", json!([
            { "id": 11, "name": "In Progress", "color": "#3B82F6", "position": 1 },
            { "id": 10, "name": "Backlog", "color": "#6B7280", "position": 0 }
        ]));
        rails.json("GET", "/api/v1/teams/5/members", json!([
            { "id": 8, "team_id": 5, "name": "Bob", "email": "bob@example.com" },
            { "id": 7, "team_id": 5, "name": "Ann", "email": "ann@example.com" }
        ]));
        rails.json("GET", "/api/v1/teams/5/labels", json!([
            { "id": 41, "team_id": 5, "name": "bug", "color": "#EF4444" },
            { "id": 42, "team_id": 5, "name": "Backend", "color": null },
            { "id": 43, "team_id": 5, "name": "alpha", "color": null }
        ]));
        let project = |id: i64, name: &str| json!({
            "id": id, "name": name, "description": null, "status": "started", "priority": "no_priority",
            "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
            "completed_issues_count": 0, "total_issues_count": 1, "progress_percentage": 0,
            "behind_schedule": false, "roadmap_commitment": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        });
        rails.json("GET", "/api/v1/teams/5/projects", json!([project(31, "Launch"), project(32, "Archive")]));
        rails.json("GET", "/api/v1/teams/5/projects/32", project(32, "Archive"));
        rails.on("PATCH", PATCH, |_| Reply::ok(issue_json(None)));
        rails
    }

    struct Fixture {
        rails: FakeRails,
        core: Arc<JaitCore>,
        id: String,
        events: std::sync::mpsc::Receiver<(Option<String>, Vec<EntityChange>)>,
    }

    fn fixture(tag: &str) -> Fixture {
        let rails = rails();
        let core = core_for(&rails, tag);
        let id = synced_issue(&core);
        let events = listen(&core);
        Fixture { rails, core, id, events }
    }

    impl Fixture {
        fn id_of(&self, table: &str, remote: i64) -> String {
            let conn = self.core.storage().open().unwrap();
            conn.query_row(&format!("SELECT id FROM {table} WHERE remote_id = ?1"), [remote], |r| r.get(0)).unwrap()
        }

        /// The change event the last command fired.
        fn event(&self) -> Vec<EntityChange> {
            self.events.recv_timeout(WAIT).expect("a change event").1
        }

        /// Push the queue and return the `issue` object the fake Rails received.
        fn pushed(&self) -> Value {
            let client = self.core.client().unwrap().unwrap();
            let report = self
                .core
                .runtime()
                .block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, self.core.storage()));
            assert_eq!(report.push.failed, 0, "{report:?}");
            let sent = self.rails.requests_to("PATCH", PATCH);
            assert_eq!(sent.len(), 1, "one push");
            sent[0].body.as_ref().unwrap()["issue"].clone()
        }

        fn screen(&self) -> crate::IssueScreen {
            self.core.issue(self.id.clone()).unwrap().unwrap()
        }

        fn changed(&self) -> Vec<EntityChange> {
            vec![EntityChange { kind: EntityKind::Issue, ids: vec![self.id.clone()] }]
        }
    }

    #[test]
    fn the_title_updates_the_query_fires_an_event_and_is_pushed() {
        let f = fixture("edit-title");
        f.core.set_issue_title(f.id.clone(), "  New title ".into()).unwrap();
        assert_eq!(f.event(), f.changed());
        let s = f.screen();
        assert_eq!(s.title, "New title");
        assert!(s.has_unsynced_changes);
        assert_eq!(f.pushed()["title"], "New title");
        assert!(!f.screen().has_unsynced_changes);
    }

    #[test]
    fn a_blank_title_is_refused_and_writes_nothing() {
        let f = fixture("edit-title-blank");
        assert!(f.core.set_issue_title(f.id.clone(), "   ".into()).is_err());
        assert_eq!(f.screen().title, "Fix the thing");
        assert!(!f.screen().has_unsynced_changes);
        assert!(f.events.try_recv().is_err());
    }

    #[test]
    fn the_body_updates_the_query_fires_an_event_and_is_pushed() {
        let f = fixture("edit-body");
        f.core.set_issue_body(f.id.clone(), "## Plan\n\n- [ ] one".into()).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().body, "## Plan\n\n- [ ] one");
        assert_eq!(f.pushed()["description"], "## Plan\n\n- [ ] one");
    }

    #[test]
    fn the_lane_updates_the_query_fires_an_event_and_is_pushed() {
        let f = fixture("edit-lane");
        let backlog = f.id_of("lanes", 10);
        f.core.set_issue_lane(f.id.clone(), backlog.clone()).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().lane.name, "Backlog");
        assert_eq!(f.pushed()["lane_id"], 10);
    }

    #[test]
    fn a_lane_from_nowhere_is_refused() {
        let f = fixture("edit-lane-bad");
        assert!(f.core.set_issue_lane(f.id.clone(), "nope".into()).is_err());
        assert_eq!(f.screen().lane.name, "In Progress");
        assert!(f.events.try_recv().is_err());
    }

    #[test]
    fn the_priority_updates_the_query_fires_an_event_and_is_pushed() {
        let f = fixture("edit-priority");
        f.core.set_issue_priority(f.id.clone(), 0).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().priority.label, "Urgent");
        assert_eq!(f.pushed()["priority"], "urgent");
        assert!(f.core.set_issue_priority(f.id.clone(), 9).is_err());
    }

    #[test]
    fn the_assignee_changes_and_clearing_it_pushes_a_clear() {
        let f = fixture("edit-assignee");
        let bob = f.id_of("members", 8);
        f.core.set_issue_assignee(f.id.clone(), Some(bob)).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().assignee.unwrap().name, "Bob");
        assert_eq!(f.pushed()["assignee_id"], 8);

        f.core.set_issue_assignee(f.id.clone(), None).unwrap();
        assert_eq!(f.event(), f.changed());
        assert!(f.screen().assignee.is_none());
        let client = f.core.client().unwrap().unwrap();
        f.core.runtime().block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, f.core.storage()));
        let sent = f.rails.requests_to("PATCH", PATCH);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].body.as_ref().unwrap()["issue"]["assignee_id"], Value::Null);
    }

    #[test]
    fn the_labels_are_replaced_and_clearing_them_all_pushes_an_empty_set() {
        let f = fixture("edit-labels");
        let alpha = f.id_of("labels", 43);
        f.core.set_issue_labels(f.id.clone(), vec![alpha]).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().labels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["alpha"]);
        assert_eq!(f.pushed()["label_ids"], json!([43]));

        f.core.set_issue_labels(f.id.clone(), vec![]).unwrap();
        assert_eq!(f.event(), f.changed());
        assert!(f.screen().labels.is_empty());
        let client = f.core.client().unwrap().unwrap();
        f.core.runtime().block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, f.core.storage()));
        let sent = f.rails.requests_to("PATCH", PATCH);
        assert_eq!(sent[1].body.as_ref().unwrap()["issue"]["label_ids"], json!([]));
    }

    #[test]
    fn the_estimate_changes_and_clearing_it_pushes_a_clear() {
        let f = fixture("edit-estimate");
        f.core.set_issue_estimate(f.id.clone(), Some(8.0)).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().estimate.unwrap().label, "8pt");
        assert_eq!(f.pushed()["estimate"], 8);
        assert!(f.core.set_issue_estimate(f.id.clone(), Some(4.0)).is_err());

        f.core.set_issue_estimate(f.id.clone(), None).unwrap();
        assert_eq!(f.event(), f.changed());
        assert!(f.screen().estimate.is_none());
        let client = f.core.client().unwrap().unwrap();
        f.core.runtime().block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, f.core.storage()));
        assert_eq!(f.rails.requests_to("PATCH", PATCH)[1].body.as_ref().unwrap()["issue"]["estimate"], Value::Null);
    }

    #[test]
    fn the_due_date_changes_and_clearing_it_pushes_a_clear() {
        let f = fixture("edit-due");
        f.core.set_issue_due_date(f.id.clone(), Some("2030-03-04".into())).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().due.unwrap().date, "2030-03-04");
        assert_eq!(f.pushed()["due_date"], "2030-03-04");
        assert!(f.core.set_issue_due_date(f.id.clone(), Some("March 4".into())).is_err());

        f.core.set_issue_due_date(f.id.clone(), None).unwrap();
        assert_eq!(f.event(), f.changed());
        assert!(f.screen().due.is_none());
        let client = f.core.client().unwrap().unwrap();
        f.core.runtime().block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, f.core.storage()));
        assert_eq!(f.rails.requests_to("PATCH", PATCH)[1].body.as_ref().unwrap()["issue"]["due_date"], Value::Null);
    }

    #[test]
    fn the_project_changes_and_clearing_it_pushes_a_clear() {
        let f = fixture("edit-project");
        let archive = f.id_of("projects", 32);
        f.core.set_issue_project(f.id.clone(), Some(archive)).unwrap();
        assert_eq!(f.event(), f.changed());
        assert_eq!(f.screen().project.unwrap().name, "Archive");
        assert_eq!(f.pushed()["project_id"], 32);

        f.core.set_issue_project(f.id.clone(), None).unwrap();
        assert_eq!(f.event(), f.changed());
        assert!(f.screen().project.is_none());
        let client = f.core.client().unwrap().unwrap();
        f.core.runtime().block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, f.core.storage()));
        assert_eq!(f.rails.requests_to("PATCH", PATCH)[1].body.as_ref().unwrap()["issue"]["project_id"], Value::Null);
    }

    #[test]
    fn setting_the_value_it_already_has_fires_and_queues_nothing() {
        let f = fixture("edit-noop");
        f.core.set_issue_title(f.id.clone(), "Fix the thing".into()).unwrap();
        f.core.set_issue_priority(f.id.clone(), 1).unwrap();
        f.core.set_issue_due_date(f.id.clone(), Some("2026-01-05".into())).unwrap();
        assert!(f.events.try_recv().is_err());
        assert!(!f.screen().has_unsynced_changes);
    }

    #[test]
    fn an_unknown_issue_is_an_error_and_has_no_options() {
        let f = fixture("edit-unknown");
        assert!(f.core.set_issue_title("nope".into(), "x".into()).is_err());
        assert_eq!(f.core.issue_options("nope".into()).unwrap(), None);
    }

    #[test]
    fn the_options_are_the_teams_values_in_desktop_order() {
        let f = fixture("edit-options");
        let o = f.core.issue_options(f.id.clone()).unwrap().unwrap();

        assert_eq!(o.lanes.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Backlog", "In Progress"]);
        assert_eq!(
            o.priorities.iter().map(|p| (p.value, p.label.as_str())).collect::<Vec<_>>(),
            [(4, "No priority"), (0, "Urgent"), (1, "High"), (2, "Medium"), (3, "Low")]
        );
        assert_eq!(o.members.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Ann", "Bob"]);
        // The issue carries bug and Backend, so they come first (used), then alpha.
        assert_eq!(
            o.labels.iter().map(|l| (l.name.as_str(), l.frequent)).collect::<Vec<_>>(),
            [("Backend", true), ("bug", true), ("alpha", false)]
        );
        assert_eq!(
            o.estimates.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
            ["1 point", "2 points", "3 points", "5 points", "8 points", "13 points"]
        );
        assert_eq!(o.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Archive", "Launch"]);
    }

    #[test]
    fn a_new_issue_in_a_team_gets_that_teams_options_with_nothing_preselected() {
        let f = fixture("new-issue-options");
        let team = f.core.team_list().unwrap().remove(0).id;
        let o = f.core.new_issue_options(team).unwrap().unwrap();
        assert_eq!(o.lanes.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Backlog", "In Progress"]);
        assert_eq!(o.priorities.len(), 5);
        assert_eq!(o.members.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Ann", "Bob"]);
        // No issue's labels to rank by here; the frequent flag is the same rule.
        assert_eq!(o.labels.len(), 3);
        assert_eq!(
            o.estimates.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
            ["1 point", "2 points", "3 points", "5 points", "8 points", "13 points"]
        );
        assert_eq!(o.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Archive", "Launch"]);
        assert_eq!(f.core.new_issue_options("nope".into()).unwrap(), None);
    }
}
