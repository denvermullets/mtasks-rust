//! Create and delete issue commands (JRAN-70). Each writes locally and queues
//! for sync exactly like desktop (`issue/create`, `issue/delete`), so the issue
//! shows on its board at once and Rails catches up later.
//!
//! A created issue has no number until Rails assigns one: its board card has a
//! `key` of `None` (show `team_key` as the placeholder) and `issue().key` is
//! the bare team key. Once the create is accepted the real key (e.g. "COR-4")
//! replaces it and a change event names the issue.

use jait_core::models::Issue;
use jait_data::db::queries;
use uuid::Uuid;

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// What to create. Everything but `team_id` and `title` is optional.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct NewIssue {
    pub team_id: String,
    pub title: String,
    pub body: Option<String>,
    /// Local lane id; the team's first lane (by position) when omitted.
    pub lane_id: Option<String>,
    /// 0 Urgent .. 3 Low, 4 No priority; No priority when omitted.
    pub priority: Option<i32>,
    pub assignee_id: Option<String>,
    pub project_id: Option<String>,
    pub label_ids: Vec<String>,
    pub estimate: Option<f64>,
    /// "YYYY-MM-DD".
    pub due_date: Option<String>,
    /// Local id of the parent issue (creates it as a Sub-issue).
    pub parent_id: Option<String>,
}

/// What `create_issue` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CreateOutcome {
    /// Created locally and queued; `issue_id` is its local id.
    Created { issue_id: String },
    /// Nothing written. `reason` is ready to show, e.g. "Title can't be blank".
    Refused { reason: String },
}

/// What `delete_issue` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DeleteOutcome {
    /// Gone from every query; the delete is queued if Rails knew the issue.
    Deleted,
    /// There was no such issue (already deleted): nothing to do.
    NotFound,
}

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

fn issue_change(mut ids: Vec<String>) -> Vec<EntityChange> {
    ids.sort();
    ids.dedup();
    vec![EntityChange { kind: EntityKind::Issue, ids }]
}

#[uniffi::export]
impl JaitCore {
    /// Create an issue in `new.team_id`. Needs a live (not archived) team and a
    /// non-blank title; anything else returns `CreateOutcome::Refused` with
    /// nothing written. Fires `Issue` for the new issue and its parent.
    pub fn create_issue(&self, new: NewIssue) -> Result<CreateOutcome, CoreError> {
        let refuse = |reason: &str| Ok(CreateOutcome::Refused { reason: reason.into() });
        let title = new.title.trim().to_string();
        if title.is_empty() {
            return refuse("Title can't be blank");
        }
        let conn = self.storage().open().map_err(storage)?;
        let team_live = queries::all_teams(&conn)
            .map_err(storage)?
            .iter()
            .any(|t| t.id == new.team_id && t.archived_at.is_none());
        if !team_live {
            return refuse("That team isn't available");
        }
        let lane_id = match &new.lane_id {
            Some(l) => l.clone(),
            None => match queries::lanes_for_team(&conn, &new.team_id).map_err(storage)?.into_iter().next() {
                Some(l) => l.id,
                None => return refuse("That team has no lanes yet"),
            },
        };
        if let Some(parent) = &new.parent_id {
            if queries::get_issue(&conn, parent).map_err(storage)?.is_none() {
                return refuse("Parent issue not found");
            }
        }
        let body = new.body.as_deref().map(str::trim_end).filter(|b| !b.trim().is_empty()).map(str::to_string);
        let now = jait_data::db::now_iso();
        let issue = Issue {
            id: Uuid::new_v4().to_string(),
            title,
            description: body,
            priority: new.priority.unwrap_or(4),
            team_number: None,
            due_date: new.due_date.clone(),
            estimate: new.estimate,
            started_at: None,
            completed_at: None,
            canceled_at: None,
            lane_id,
            team_id: new.team_id.clone(),
            project_id: new.project_id.clone(),
            parent_issue_id: new.parent_id.clone(),
            assignee_id: new.assignee_id.clone(),
            creator_id: None,
            remote_id: None,
            created_at: now.clone(),
            updated_at: now,
        };
        let payload = serde_json::to_string(&issue).ok();
        let touched = std::iter::once(issue.id.clone()).chain(new.parent_id.clone()).collect();
        self.local_write(issue_change(touched), |c| {
            queries::edit_issue_queued(c, &issue.id, "create", payload.as_deref(), |c| {
                queries::insert_issue(c, &issue)?;
                queries::set_issue_labels(c, &issue.id, &new.label_ids)
            })
            .map(|_| ())
        })?;
        Ok(CreateOutcome::Created { issue_id: issue.id })
    }

    /// Delete an issue: it leaves every query at once and the delete is pushed
    /// (an issue Rails never saw just disappears, and its queued create is
    /// dropped). Its Sub-issues are detached on the next pull.
    pub fn delete_issue(&self, issue_id: String) -> Result<DeleteOutcome, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(issue) = queries::get_issue(&conn, &issue_id).map_err(storage)? else {
            return Ok(DeleteOutcome::NotFound);
        };
        let payload = match issue.remote_id {
            Some(remote_id) => queries::remote_id_for(&conn, "teams", &issue.team_id)
                .map_err(storage)?
                .map(|team_remote_id| {
                    serde_json::json!({ "remote_id": remote_id, "team_remote_id": team_remote_id }).to_string()
                }),
            None => None,
        };
        let touched = std::iter::once(issue_id.clone()).chain(issue.parent_issue_id.clone()).collect();
        self.local_write(issue_change(touched), |c| match &payload {
            Some(p) => queries::edit_issue_queued(c, &issue_id, "delete", Some(p), |c| queries::delete_issue(c, &issue_id))
                .map(|_| ()),
            None => queries::delete_issue(c, &issue_id),
        })?;
        Ok(DeleteOutcome::Deleted)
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

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn issue_json(id: i64, n: i64, title: &str) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("COR-{n}"), "title": title, "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
            "assignee": null, "creator": null, "project": null, "labels": [],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    /// Team COR with Backlog and Doing, and issues COR-1 and COR-2. A POST makes COR-3.
    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([
            { "id": 12, "name": "Doing", "color": "#3B82F6", "position": 1 },
            { "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }
        ]));
        // Once Rails has accepted the POST its list carries the new issue too.
        let created = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = created.clone();
        rails.on("GET", "/api/v1/teams/5/issues", move |_| {
            let mut all = vec![issue_json(1, 1, "One"), issue_json(2, 2, "Two")];
            if seen.load(std::sync::atomic::Ordering::SeqCst) {
                all.push(issue_json(3, 3, "Fresh"));
            }
            Reply::ok(json!(all))
        });
        rails.on("POST", "/api/v1/teams/5/issues", move |_| {
            created.store(true, std::sync::atomic::Ordering::SeqCst);
            Reply::ok(issue_json(3, 3, "Fresh"))
        });
        rails.on("DELETE", "/api/v1/teams/5/issues/1", |_| Reply::ok(json!({})));
        rails
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-issuecmd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(dir.join("jait.db").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        wait_for(|| core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issues", [], |r| r.get::<_, i64>(0)).unwrap() == 2);
        core.stop_sync();
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        let team: String = core.storage().open().unwrap().query_row("SELECT id FROM teams", [], |r| r.get(0)).unwrap();
        // The cycle that pulled reports its changes a moment after it ends.
        while rx.recv_timeout(Duration::from_millis(400)).is_ok() {}
        (core, rx, team)
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    fn drain_queue(core: &JaitCore) {
        core.start_sync().unwrap();
        wait_for(|| queue_len(core) == 0);
        core.stop_sync();
    }

    fn cards(core: &JaitCore, team: &str) -> Vec<(String, Option<String>, String)> {
        core.team_board(team.into(), crate::board::BoardOptions::default(), String::new()).unwrap().unwrap().groups.into_iter()
            .flat_map(|g| g.cards).map(|c| (c.id, c.key, c.title)).collect()
    }

    fn created(o: CreateOutcome) -> String {
        match o {
            CreateOutcome::Created { issue_id } => issue_id,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    #[test]
    fn created_issue_is_on_its_board_at_once_with_a_placeholder_key_then_gets_the_real_one() {
        let rails = rails();
        let (core, events, team) = synced(&rails, "create");
        let new = NewIssue { team_id: team.clone(), title: "  Fresh ".into(), body: Some("details\n".into()), ..Default::default() };
        let id = created(core.create_issue(new).unwrap());

        // At once: on the board, no number yet, in the first lane by position.
        let card = cards(&core, &team).into_iter().find(|c| c.0 == id).expect("on the board");
        assert_eq!((card.1, card.2.as_str()), (None, "Fresh"));
        let screen = core.issue(id.clone()).unwrap().unwrap();
        assert_eq!((screen.key.as_str(), screen.body.as_str()), ("COR", "details"));
        assert_eq!(screen.lane.name, "Backlog");
        assert!(screen.has_unsynced_changes);
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), vec![EntityChange { kind: EntityKind::Issue, ids: vec![id.clone()] }]);
        assert_eq!(queue_len(&core), 1);

        // Rails accepts it: the real key replaces the placeholder, and the
        // change is announced so the screens re-run.
        core.start_sync().unwrap();
        wait_for(|| queue_len(&core) == 0);
        let end = Instant::now() + Duration::from_secs(10);
        let mut announced = false;
        while !announced && Instant::now() < end {
            announced = events
                .recv_timeout(Duration::from_millis(100))
                .is_ok_and(|cs| cs.iter().any(|c| c.kind == EntityKind::Issue && c.ids.contains(&id)));
        }
        core.stop_sync();
        assert!(announced, "no Issue change event for the new key");
        let posts = rails.requests_to("POST", "/api/v1/teams/5/issues");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].body.as_ref().unwrap()["issue"]["title"], "Fresh");
        let card = cards(&core, &team).into_iter().find(|c| c.0 == id).unwrap();
        assert_eq!(card.1.as_deref(), Some("COR-3"));
        assert_eq!(core.issue(id).unwrap().unwrap().key, "COR-3");
    }

    #[test]
    fn create_carries_the_optional_fields_and_the_parent() {
        let rails = rails();
        let (core, events, team) = synced(&rails, "fields");
        let conn = core.storage().open().unwrap();
        let parent: String = conn.query_row("SELECT id FROM issues WHERE remote_id = 1", [], |r| r.get(0)).unwrap();
        let doing: String = conn.query_row("SELECT id FROM lanes WHERE remote_id = 12", [], |r| r.get(0)).unwrap();
        let new = NewIssue {
            team_id: team, title: "Child".into(), lane_id: Some(doing.clone()), priority: Some(1),
            estimate: Some(3.0), due_date: Some("2027-02-01".into()), parent_id: Some(parent.clone()), ..Default::default()
        };
        let id = created(core.create_issue(new).unwrap());
        let issue = queries::get_issue(&conn, &id).unwrap().unwrap();
        assert_eq!((issue.lane_id, issue.priority, issue.estimate), (doing, 1, Some(3.0)));
        assert_eq!((issue.due_date.as_deref(), issue.parent_issue_id.as_deref()), (Some("2027-02-01"), Some(parent.as_str())));
        // The parent's screens refresh too.
        let mut want = vec![id, parent];
        want.sort();
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), vec![EntityChange { kind: EntityKind::Issue, ids: want }]);
    }

    #[test]
    fn create_refuses_a_blank_title_a_missing_team_and_a_missing_parent_writing_nothing() {
        let rails = rails();
        let (core, events, team) = synced(&rails, "refuse");
        for new in [
            NewIssue { team_id: team.clone(), title: "   ".into(), ..Default::default() },
            NewIssue { team_id: "nope".into(), title: "x".into(), ..Default::default() },
            NewIssue { team_id: team.clone(), title: "x".into(), parent_id: Some("nope".into()), ..Default::default() },
        ] {
            assert!(matches!(core.create_issue(new).unwrap(), CreateOutcome::Refused { .. }));
        }
        assert_eq!(queue_len(&core), 0);
        assert_eq!(cards(&core, &team).len(), 2);
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn deleted_issue_leaves_every_query_and_is_pushed() {
        let rails = rails();
        let (core, events, team) = synced(&rails, "delete");
        let id: String = core.storage().open().unwrap().query_row("SELECT id FROM issues WHERE remote_id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(core.delete_issue(id.clone()).unwrap(), DeleteOutcome::Deleted);

        assert!(cards(&core, &team).iter().all(|c| c.0 != id));
        assert!(core.issue(id.clone()).unwrap().is_none());
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), vec![EntityChange { kind: EntityKind::Issue, ids: vec![id.clone()] }]);
        assert_eq!(queue_len(&core), 1);

        drain_queue(&core);
        assert_eq!(rails.requests_to("DELETE", "/api/v1/teams/5/issues/1").len(), 1);
        let rows: i64 = core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issues WHERE id = ?1", [&id], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0);
        assert_eq!(core.delete_issue(id).unwrap(), DeleteOutcome::NotFound);
    }

    #[test]
    fn deleting_an_issue_rails_never_saw_pushes_nothing() {
        let rails = rails();
        let (core, _events, team) = synced(&rails, "delete-unsynced");
        let id = created(core.create_issue(NewIssue { team_id: team.clone(), title: "Oops".into(), ..Default::default() }).unwrap());
        assert_eq!(core.delete_issue(id.clone()).unwrap(), DeleteOutcome::Deleted);
        assert!(cards(&core, &team).iter().all(|c| c.0 != id));
        drain_queue(&core);
        assert!(rails.requests_to("POST", "/api/v1/teams/5/issues").is_empty());
        assert!(rails.requests_to("DELETE", "/api/v1/teams/5/issues/3").is_empty());
    }
}
