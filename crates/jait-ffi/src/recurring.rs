//! Recurring issues (JRAN-117, JRAN-19): a team's list, ready to show, and the
//! commands to create, edit, pause/resume and delete one. The list, the
//! schedule wording and the next-run text are desktop's own
//! (`jait_data::db::recurring_issues::list_rows`, `jait_core::schedule_summary`).
//! Each command writes locally and queues its push in one transaction, then
//! announces a `RecurringIssue` change, exactly like the desktop's writes.

use chrono::NaiveDate;
use jait_core::models::Priority;
use jait_data::db::recurring_issues::{
    self as db, NewRecurringIssue, RecurringEdit, RecurringIssueRow, ScheduleEdit,
};

use crate::issue_edit::LaneOption;
use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// A label chip on a row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecurringLabel {
    pub name: String,
    /// `#RRGGBB`, if the label has one.
    pub color: Option<String>,
}

/// One row of a team's Recurring issues screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecurringIssueItem {
    /// Local id (what change events and the commands take).
    pub id: String,
    pub title: String,
    /// "Every 2 weeks on Wednesday".
    pub schedule: String,
    /// Ready to show: "2026-11-06 MT", "pending" while an unsynced create or
    /// reschedule makes the date untrustworthy, or "-" with no date.
    pub next_run: String,
    pub active: bool,
    /// "Active" or "Paused".
    pub state: String,
    pub assignee: Option<String>,
    pub project: Option<String>,
    /// Lane spawned issues start in, or "First lane".
    pub lane: String,
    pub labels: Vec<RecurringLabel>,
}

fn next_run_label(r: &RecurringIssueRow) -> String {
    if r.next_run_pending {
        return "pending".to_string();
    }
    match (&r.next_run_on, &r.time_zone_label) {
        (Some(d), Some(z)) => format!("{d} {z}"),
        (Some(d), None) => d.clone(),
        (None, _) => "-".to_string(),
    }
}

impl From<RecurringIssueRow> for RecurringIssueItem {
    fn from(r: RecurringIssueRow) -> Self {
        Self {
            next_run: next_run_label(&r),
            state: if r.active { "Active" } else { "Paused" }.to_string(),
            id: r.id,
            title: r.title,
            schedule: r.schedule,
            active: r.active,
            assignee: r.assignee,
            project: r.project_name,
            lane: r.lane,
            labels: r.labels.into_iter().map(|l| RecurringLabel { name: l.name, color: l.color }).collect(),
        }
    }
}

/// The create / edit form as the phone hands it over. References are local ids.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecurringInput {
    pub title: String,
    pub description: Option<String>,
    /// 0 urgent, 1 high, 2 medium, 3 low, 4 no priority.
    pub priority: i32,
    /// "daily", "weekly" or "monthly".
    pub frequency: String,
    pub interval: i64,
    /// 0 (Sunday) to 6; used for weekly only.
    pub weekday: Option<i64>,
    /// 1 to 31; used for monthly only.
    pub day_of_month: Option<i64>,
    /// First run, `YYYY-MM-DD`.
    pub starts_on: String,
    /// Edit only: the user changed Starts on (even back to today), so the
    /// schedule counts as moved. Ignored on create.
    pub starts_on_moved: bool,
    /// `None` lets the server use the creator's zone (on edit: keep the stored one).
    pub time_zone: Option<String>,
    pub assignee_id: Option<String>,
    pub project_id: Option<String>,
    pub lane_id: Option<String>,
    /// The full label set.
    pub label_ids: Vec<String>,
}

/// Why a form was refused, per field (`None` = fine). Same rules and wording as
/// the desktop form.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct RecurringFormErrors {
    pub title: Option<String>,
    pub interval: Option<String>,
    pub weekday: Option<String>,
    pub day_of_month: Option<String>,
    pub starts_on: Option<String>,
}

impl RecurringFormErrors {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RecurringSaveOutcome {
    /// Written locally and queued; `id` is the local id (new on create).
    Saved { id: String },
    /// Nothing written.
    Invalid { errors: RecurringFormErrors },
    /// An edit that changed nothing, or a row that no longer exists.
    Unchanged,
}

struct Checked {
    title: String,
    description: Option<String>,
    interval: i64,
    weekday: Option<i64>,
    day_of_month: Option<i64>,
}

fn check(input: &RecurringInput) -> Result<Checked, RecurringFormErrors> {
    let mut e = RecurringFormErrors::default();
    let title = input.title.trim();
    if title.is_empty() {
        e.title = Some("Title can't be blank".into());
    }
    let interval = if (1..=365).contains(&input.interval) {
        input.interval
    } else {
        e.interval = Some("Interval must be a whole number from 1 to 365".into());
        1
    };
    let (mut weekday, mut day_of_month) = (None, None);
    match input.frequency.as_str() {
        "daily" => {}
        "weekly" => match input.weekday {
            Some(w) if (0..=6).contains(&w) => weekday = Some(w),
            _ => e.weekday = Some("Weekday must be 0 to 6".into()),
        },
        "monthly" => match input.day_of_month {
            Some(d) if (1..=31).contains(&d) => day_of_month = Some(d),
            _ => e.day_of_month = Some("Day of month must be from 1 to 31".into()),
        },
        _ => e.interval = Some("Frequency must be daily, weekly or monthly".into()),
    }
    if NaiveDate::parse_from_str(input.starts_on.trim(), "%Y-%m-%d").is_err() {
        e.starts_on = Some("Starts on must be a valid date (YYYY-MM-DD)".into());
    }
    if !e.is_empty() {
        return Err(e);
    }
    let description = input.description.as_deref().unwrap_or("");
    Ok(Checked {
        title: title.to_string(),
        description: (!description.trim().is_empty()).then(|| description.trim_end().to_string()),
        interval,
        weekday,
        day_of_month,
    })
}

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

fn change(id: &str) -> Vec<EntityChange> {
    vec![EntityChange { kind: EntityKind::RecurringIssue, ids: vec![id.to_string()] }]
}

#[uniffi::export]
impl JaitCore {
    /// A team's Recurring issues, oldest first, ready to show. Re-run it when a
    /// change event names `EntityKind::RecurringIssue`.
    pub fn recurring_issues(&self, team_id: String) -> Result<Vec<RecurringIssueItem>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        Ok(db::list_rows(&conn, &team_id).map_err(storage)?.into_iter().map(Into::into).collect())
    }

    /// The stored Recurring issue as the form's input, so Edit can prefill
    /// without overwriting fields; `None` if the row is gone. Like desktop's
    /// edit form, `starts_on` is today (the server keeps its own schedule
    /// anchor) and `starts_on_moved` is false: leave both alone unless the
    /// user changes Starts on. Saving the prefilled form unchanged is
    /// `Unchanged`.
    pub fn recurring_issue_input(&self, id: String) -> Result<Option<RecurringInput>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(r) = db::get(&conn, &id).map_err(storage)? else {
            return Ok(None);
        };
        let label_ids = db::label_ids(&conn, &id).map_err(storage)?;
        Ok(Some(RecurringInput {
            title: r.title,
            description: r.description,
            priority: r.priority as i32,
            frequency: r.frequency,
            interval: r.interval,
            weekday: r.weekday,
            day_of_month: r.day_of_month,
            starts_on: chrono::Local::now().date_naive().format("%Y-%m-%d").to_string(),
            starts_on_moved: false,
            time_zone: r.time_zone,
            assignee_id: r.assignee_id,
            project_id: r.project_id,
            lane_id: r.lane_id,
            label_ids,
        }))
    }

    /// A team's Lanes in board order, for the form's Lane picker (`laneId`).
    /// Empty for an unknown team. Re-run on Lane change events.
    pub fn team_lanes(&self, team_id: String) -> Result<Vec<LaneOption>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        Ok(jait_data::db::queries::lanes_for_team(&conn, &team_id)
            .map_err(storage)?
            .into_iter()
            .map(|l| LaneOption { id: l.id, name: l.name, color: l.color })
            .collect())
    }

    /// Create a Recurring issue on `team_id`. Active, with no next run until the
    /// server answers (its row shows "pending").
    pub fn create_recurring_issue(
        &self,
        team_id: String,
        input: RecurringInput,
    ) -> Result<RecurringSaveOutcome, CoreError> {
        let c = match check(&input) {
            Ok(c) => c,
            Err(errors) => return Ok(RecurringSaveOutcome::Invalid { errors }),
        };
        let new = NewRecurringIssue {
            title: c.title,
            description: c.description,
            priority: Priority::from_i32(input.priority),
            frequency: input.frequency,
            interval: c.interval,
            weekday: c.weekday,
            day_of_month: c.day_of_month,
            starts_on: input.starts_on.trim().to_string(),
            assignee_id: input.assignee_id,
            project_id: input.project_id,
            lane_id: input.lane_id,
            time_zone: input.time_zone,
            label_ids: input.label_ids,
        };
        let id = self.local_write(Vec::new(), |conn| db::create(conn, &team_id, &new))?;
        self.announce(change(&id));
        Ok(RecurringSaveOutcome::Saved { id })
    }

    /// Save an edit; pushes only the fields that changed.
    pub fn update_recurring_issue(
        &self,
        id: String,
        input: RecurringInput,
    ) -> Result<RecurringSaveOutcome, CoreError> {
        let c = match check(&input) {
            Ok(c) => c,
            Err(errors) => return Ok(RecurringSaveOutcome::Invalid { errors }),
        };
        let edit = RecurringEdit {
            title: c.title,
            description: c.description,
            priority: Priority::from_i32(input.priority),
            assignee_id: input.assignee_id,
            project_id: input.project_id,
            lane_id: input.lane_id,
            time_zone: input.time_zone,
            label_ids: input.label_ids,
            schedule: ScheduleEdit {
                frequency: input.frequency,
                interval: c.interval,
                weekday: c.weekday,
                day_of_month: c.day_of_month,
                starts_on: input.starts_on.trim().to_string(),
                starts_on_moved: input.starts_on_moved,
            },
        };
        let queued = self.local_write(Vec::new(), |conn| db::update_content(conn, &id, &edit))?;
        Ok(match queued {
            Some(_) => {
                self.announce(change(&id));
                RecurringSaveOutcome::Saved { id }
            }
            None => RecurringSaveOutcome::Unchanged,
        })
    }

    /// Pause (`false`) or resume (`true`). A missing row is a no-op.
    pub fn set_recurring_issue_active(&self, id: String, active: bool) -> Result<(), CoreError> {
        let queued = self.local_write(Vec::new(), |conn| db::set_active(conn, &id, active))?;
        if queued.is_some() {
            self.announce(change(&id));
        }
        Ok(())
    }

    /// Delete a Recurring issue (the app asks to confirm first). A missing row
    /// is a no-op.
    pub fn delete_recurring_issue(&self, id: String) -> Result<(), CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let existed = db::get(&conn, &id).map_err(storage)?.is_some();
        drop(conn);
        self.local_write(Vec::new(), |conn| db::delete_local(conn, &id))?;
        if existed {
            self.announce(change(&id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeListener;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::{json, Value};
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn row_json(id: i64, title: &str, active: bool, next: Option<&str>) -> Value {
        json!({
            "id": id, "title": title, "description": null, "priority": "medium",
            "frequency": "weekly", "interval": 2, "weekday": 3, "day_of_month": null,
            "time_zone": "Eastern Time (US & Canada)", "active": active, "next_run_on": next,
            "last_run_at": null, "assignee": null, "project": null, "lane": null,
            "label_ids": [], "creator": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]));
        rails.json("GET", "/api/v1/teams/5/recurring_issues", json!([row_json(70, "Weekly report", true, Some("2026-11-06"))]));
        rails.on("POST", "/api/v1/teams/5/recurring_issues", |req| {
            let t = req.body.as_ref().unwrap()["recurring_issue"]["title"].as_str().unwrap().to_string();
            Reply::ok(row_json(71, &t, true, Some("2026-12-01")))
        });
        rails.on("PATCH", "/api/v1/teams/5/recurring_issues/70", |req| {
            let b = &req.body.as_ref().unwrap()["recurring_issue"];
            let active = b["active"].as_bool().unwrap_or(true);
            let title = b["title"].as_str().unwrap_or("Weekly report");
            Reply::ok(row_json(70, title, active, Some("2026-11-06")))
        });
        rails.on("DELETE", "/api/v1/teams/5/recurring_issues/70", |_| Reply::ok(json!({})));
        rails
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// A core that has pulled the team and its one recurring issue.
    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-recurring-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        // Listener first, and wait for the cycle's event before stop_sync:
        // stopping aborts the cycle and loses its event (flaky-ffi note).
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        core.start_sync().unwrap();
        wait_for(|| {
            core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM recurring_issues", [], |r| r.get::<_, i64>(0)).unwrap() == 1
        });
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let evs = rx.recv_timeout(left).expect("no change event from the sync cycle");
            if evs.iter().any(|c| c.kind == EntityKind::RecurringIssue) {
                break;
            }
        }
        core.stop_sync();
        std::thread::sleep(Duration::from_millis(200));
        while rx.try_recv().is_ok() {}
        let team = core.team_list().unwrap().remove(0).id;
        let row = core.recurring_issues(team.clone()).unwrap().remove(0).id;
        (core, rx, team, row)
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    fn drain_queue(core: &JaitCore) {
        core.start_sync().unwrap();
        wait_for(|| queue_len(core) == 0);
        core.stop_sync();
    }

    fn input(title: &str) -> RecurringInput {
        RecurringInput {
            title: title.into(),
            description: None,
            priority: 2,
            frequency: "monthly".into(),
            interval: 1,
            weekday: None,
            day_of_month: Some(1),
            starts_on: "2026-12-01".into(),
            starts_on_moved: false,
            time_zone: None,
            assignee_id: None,
            project_id: None,
            lane_id: None,
            label_ids: vec![],
        }
    }

    fn changed(id: &str) -> Vec<EntityChange> {
        vec![EntityChange { kind: EntityKind::RecurringIssue, ids: vec![id.to_string()] }]
    }

    #[test]
    fn the_list_reads_like_desktops() {
        let rails = rails();
        let (core, _events, team, row) = synced(&rails, "list");
        let items = core.recurring_issues(team.clone()).unwrap();
        assert_eq!(
            items,
            vec![RecurringIssueItem {
                id: row,
                title: "Weekly report".into(),
                schedule: "Every 2 weeks on Wednesday".into(),
                next_run: "2026-11-06 ET".into(),
                active: true,
                state: "Active".into(),
                assignee: None,
                project: None,
                lane: "First lane".into(),
                labels: vec![],
            }]
        );
        // The same rows desktop's list reads.
        let conn = core.storage().open().unwrap();
        let desk = db::list_rows(&conn, &team).unwrap();
        assert_eq!(desk.len(), items.len());
        assert_eq!(desk[0].schedule, items[0].schedule);
    }

    #[test]
    fn create_shows_pending_at_once_then_pushes_and_learns_the_next_run() {
        let rails = rails();
        let (core, events, team, _row) = synced(&rails, "create");
        let RecurringSaveOutcome::Saved { id } = core.create_recurring_issue(team.clone(), input("Monthly close")).unwrap() else {
            panic!("expected Saved");
        };
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), changed(&id));
        let item = core.recurring_issues(team.clone()).unwrap().into_iter().find(|i| i.id == id).unwrap();
        assert_eq!((item.schedule.as_str(), item.next_run.as_str(), item.active), ("Every month on the 1st", "pending", true));
        assert_eq!(queue_len(&core), 1);
        drain_queue(&core);
        let pushed = rails.requests_to("POST", "/api/v1/teams/5/recurring_issues");
        assert_eq!(pushed.len(), 1);
        let body = &pushed[0].body.as_ref().unwrap()["recurring_issue"];
        assert_eq!((body["title"].as_str(), body["starts_on"].as_str()), (Some("Monthly close"), Some("2026-12-01")));
        let item = core.recurring_issues(team).unwrap().into_iter().find(|i| i.id == id).unwrap();
        assert_eq!(item.next_run, "2026-12-01 ET");
    }

    #[test]
    fn an_invalid_form_writes_nothing() {
        let rails = rails();
        let (core, events, team, _row) = synced(&rails, "invalid");
        let mut bad = input("  ");
        bad.interval = 0;
        bad.starts_on = "nope".into();
        let RecurringSaveOutcome::Invalid { errors } = core.create_recurring_issue(team.clone(), bad).unwrap() else {
            panic!("expected Invalid");
        };
        assert_eq!(errors.title.as_deref(), Some("Title can't be blank"));
        assert!(errors.interval.is_some() && errors.starts_on.is_some() && errors.weekday.is_none());
        let mut weekly = input("x");
        weekly.frequency = "weekly".into();
        weekly.weekday = None;
        assert!(matches!(
            core.create_recurring_issue(team.clone(), weekly).unwrap(),
            RecurringSaveOutcome::Invalid { errors } if errors.weekday.is_some()
        ));
        assert_eq!(queue_len(&core), 0);
        assert_eq!(core.recurring_issues(team).unwrap().len(), 1);
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn edit_updates_at_once_and_pushes_only_what_changed() {
        let rails = rails();
        let (core, events, team, row) = synced(&rails, "edit");
        let mut edit = input("Renamed");
        edit.frequency = "weekly".into();
        edit.interval = 2;
        edit.weekday = Some(3);
        edit.day_of_month = None;
        edit.time_zone = Some("Eastern Time (US & Canada)".into());
        assert_eq!(core.update_recurring_issue(row.clone(), edit.clone()).unwrap(), RecurringSaveOutcome::Saved { id: row.clone() });
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), changed(&row));
        assert_eq!(core.recurring_issues(team.clone()).unwrap()[0].title, "Renamed");
        // Nothing left to change.
        assert_eq!(core.update_recurring_issue(row.clone(), edit).unwrap(), RecurringSaveOutcome::Unchanged);
        drain_queue(&core);
        let sent = rails.requests_to("PATCH", "/api/v1/teams/5/recurring_issues/70");
        assert_eq!(sent.len(), 1);
        let body = sent[0].body.as_ref().unwrap()["recurring_issue"].as_object().unwrap().clone();
        assert_eq!(body.get("title"), Some(&json!("Renamed")));
        assert!(!body.contains_key("starts_on") && !body.contains_key("frequency"));
    }

    #[test]
    fn pause_and_resume_flip_at_once_and_push() {
        let rails = rails();
        let (core, events, team, row) = synced(&rails, "pause");
        core.set_recurring_issue_active(row.clone(), false).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), changed(&row));
        let item = &core.recurring_issues(team.clone()).unwrap()[0];
        assert_eq!((item.active, item.state.as_str()), (false, "Paused"));
        drain_queue(&core);
        let sent = rails.requests_to("PATCH", "/api/v1/teams/5/recurring_issues/70");
        assert_eq!(sent[0].body.as_ref().unwrap()["recurring_issue"]["active"], json!(false));
        core.set_recurring_issue_active(row.clone(), true).unwrap();
        assert_eq!(core.recurring_issues(team).unwrap()[0].state, "Active");
    }

    #[test]
    fn delete_removes_at_once_and_pushes() {
        let rails = rails();
        let (core, events, team, row) = synced(&rails, "delete");
        core.delete_recurring_issue(row.clone()).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), changed(&row));
        assert!(core.recurring_issues(team).unwrap().is_empty());
        drain_queue(&core);
        assert_eq!(rails.requests_to("DELETE", "/api/v1/teams/5/recurring_issues/70").len(), 1);
        // Gone already: no event, no error.
        core.delete_recurring_issue(row).unwrap();
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn the_form_prefills_from_the_stored_row() {
        let rails = rails();
        let (core, _events, team, row) = synced(&rails, "prefill");
        let got = core.recurring_issue_input(row.clone()).unwrap().expect("input");
        assert_eq!(
            got,
            RecurringInput {
                title: "Weekly report".into(),
                description: None,
                priority: 2,
                frequency: "weekly".into(),
                interval: 2,
                weekday: Some(3),
                day_of_month: None,
                starts_on: got.starts_on.clone(),
                starts_on_moved: false,
                time_zone: Some("Eastern Time (US & Canada)".into()),
                assignee_id: None,
                project_id: None,
                lane_id: None,
                label_ids: vec![],
            }
        );
        assert!(NaiveDate::parse_from_str(&got.starts_on, "%Y-%m-%d").is_ok());
        // Saving the prefilled form back changes nothing.
        assert_eq!(core.update_recurring_issue(row, got).unwrap(), RecurringSaveOutcome::Unchanged);
        assert_eq!(core.recurring_issues(team).unwrap().len(), 1);
        assert_eq!(core.recurring_issue_input("nope".into()).unwrap(), None);
    }

    #[test]
    fn team_lanes_are_in_board_order_and_team_remote_id_is_railss() {
        let rails = rails();
        let (core, _events, team, _row) = synced(&rails, "lanes");
        let lanes = core.team_lanes(team.clone()).unwrap();
        assert_eq!(lanes.len(), 1);
        assert_eq!((lanes[0].name.as_str(), lanes[0].color.as_deref()), ("Backlog", Some("#6B7280")));
        assert!(core.team_lanes("nope".into()).unwrap().is_empty());
        assert_eq!(core.team_remote_id(team).unwrap(), Some(5));
        assert_eq!(core.team_remote_id("nope".into()).unwrap(), None);
    }
}
