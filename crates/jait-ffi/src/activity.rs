//! The Activity screen query and the comment command (JRAN-63, ADR 0019). The
//! logic is in `jait_data::db::activity_view`; this is the UniFFI surface.

use jait_data::db::activity_view as view;
use rusqlite::OptionalExtension;

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// Which entries the Activity page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActivityFilter {
    All,
    Comments,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActivityEntryKind {
    Comment,
    Change,
}

/// One entry of the timeline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ActivityEntry {
    /// Stable per entry; use it as the list key.
    pub key: String,
    pub kind: ActivityEntryKind,
    /// A member's name, "You" for your own Pending entry, or `None`.
    pub actor: Option<String>,
    /// UTC ISO 8601; Kotlin formats it relative to now.
    pub at: String,
    /// Comment: Markdown source. Change: a line like "moved it to Done".
    pub text: String,
    /// Not synced yet (show the ⏳ badge).
    pub pending: bool,
    /// Comments only: the local comment id.
    pub comment_id: Option<String>,
    /// Comments only: the parent comment's id when this is a reply.
    pub parent_id: Option<String>,
    /// Reply depth, 0 for top-level comments and for changes.
    pub depth: u32,
}

impl From<ActivityFilter> for view::Filter {
    fn from(f: ActivityFilter) -> Self {
        match f {
            ActivityFilter::All => view::Filter::All,
            ActivityFilter::Comments => view::Filter::Comments,
            ActivityFilter::Changes => view::Filter::Changes,
        }
    }
}

impl From<view::Entry> for ActivityEntry {
    fn from(e: view::Entry) -> Self {
        Self {
            key: e.key,
            kind: match e.kind {
                view::EntryKind::Comment => ActivityEntryKind::Comment,
                view::EntryKind::Change => ActivityEntryKind::Change,
            },
            actor: e.actor,
            at: e.at,
            text: e.text,
            pending: e.pending,
            comment_id: e.comment_id,
            parent_id: e.parent_id,
            depth: e.depth as u32,
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The Activity timeline of the local issue `issue_id`, oldest first (a
    /// comment thread sits where its first comment falls), for `filter`. Empty
    /// for an unknown issue. A local edit or comment shows at once with
    /// `pending` true until it syncs. Synchronous SQLite read: call it off the
    /// main thread, and re-run it when a change event names `EntityKind.Issue`
    /// or `EntityKind.Comment` (or Member/Lane/Label, which feed the lines).
    pub fn activity(&self, issue_id: String, filter: ActivityFilter) -> Result<Vec<ActivityEntry>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        view::activity_entries(&conn, &issue_id, filter.into())
            .map(|v| v.into_iter().map(ActivityEntry::from).collect())
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    /// The Activity timeline of the local project `project_id` (JRAN-100): the
    /// same entries, `filter` and Pending marks as `activity`, for a project's
    /// field changes (the server's history, fetched by `refresh_project_activity`)
    /// and its comments. Starts with a "created the project" line. Empty for an
    /// unknown project. Synchronous SQLite read: call it off the main thread, and
    /// re-run it when a change event names `EntityKind.Project` or
    /// `EntityKind.Comment` (or Member, which feeds the lead names).
    pub fn project_activity(&self, project_id: String, filter: ActivityFilter) -> Result<Vec<ActivityEntry>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        view::project_activity_entries(&conn, &project_id, filter.into())
            .map(|v| v.into_iter().map(ActivityEntry::from).collect())
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    /// Fetch the project's server history into the local cache, then announce
    /// `Project` when it stored anything. Blocks on the network (one request per
    /// page): call it off the main thread, never from a callback. A project not
    /// on the server yet is a no-op. Errors: `Unauthorized`, `Network`
    /// (nothing is stored then), `Storage`.
    pub fn refresh_project_activity(&self, project_id: String) -> Result<(), CoreError> {
        let Some(client) = self.client() else { return Err(CoreError::Unauthorized) };
        let client = client.map_err(|e| CoreError::Setup(e.to_string()))?;
        let outcome = self.runtime().block_on(jait_data::sync::project_activity::fetch(&client, self.storage(), &project_id));
        match outcome {
            jait_data::sync::activity::FetchOutcome::Fetched { stored } => {
                if stored > 0 {
                    self.emitter.emit(vec![EntityChange { kind: EntityKind::Project, ids: vec![project_id] }]);
                }
                Ok(())
            }
            jait_data::sync::activity::FetchOutcome::Skipped => Ok(()),
            jait_data::sync::activity::FetchOutcome::Failed(e) if e.contains("unauthorized") => Err(CoreError::Unauthorized),
            jait_data::sync::activity::FetchOutcome::Failed(e) => Err(CoreError::Network(e)),
        }
    }

    /// Add a comment (Markdown) to the project (JRAN-100). Written locally and
    /// queued for sync; it shows in `project_activity` at once, `pending`.
    /// Returns the new comment's id, or `None` (nothing written) when `body` is
    /// blank or the project is unknown. Announces `Comment`.
    pub fn add_project_comment(&self, project_id: String, body: String) -> Result<Option<String>, CoreError> {
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let me: Option<i64> = conn
            .query_row("SELECT user_id FROM session_owner WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(storage)?;
        drop(conn);
        let mut created = None;
        self.local_write(Vec::new(), |c| {
            created = view::add_project_comment(c, &project_id, &body, me)?;
            Ok(())
        })?;
        if let Some(id) = &created {
            self.emitter.emit(vec![EntityChange { kind: EntityKind::Comment, ids: vec![id.clone()] }]);
        }
        Ok(created)
    }

    /// Fetch the issue's server history into the local cache, then announce
    /// `Issue` when it stored anything (`activity` shows server-side changes only
    /// after this). Blocks on the network (one request per page): call it off the
    /// main thread, never from a callback. A local-only issue is a no-op. Errors:
    /// `Unauthorized`, `Network` (nothing is stored then), `Storage`.
    pub fn refresh_issue_activity(&self, issue_id: String) -> Result<(), CoreError> {
        let Some(client) = self.client() else { return Err(CoreError::Unauthorized) };
        let client = client.map_err(|e| CoreError::Setup(e.to_string()))?;
        let outcome = self.runtime().block_on(jait_data::sync::activity::fetch(&client, self.storage(), &issue_id));
        match outcome {
            jait_data::sync::activity::FetchOutcome::Fetched { stored } => {
                if stored > 0 {
                    self.emitter.emit(vec![EntityChange { kind: EntityKind::Issue, ids: vec![issue_id] }]);
                }
                Ok(())
            }
            jait_data::sync::activity::FetchOutcome::Skipped => Ok(()),
            jait_data::sync::activity::FetchOutcome::Failed(e) if e.contains("unauthorized") => Err(CoreError::Unauthorized),
            jait_data::sync::activity::FetchOutcome::Failed(e) => Err(CoreError::Network(e)),
        }
    }

    /// Add a comment (Markdown) to the issue. Written locally and queued for
    /// sync; it shows in `activity` at once, `pending`. Returns the new comment's
    /// id, or `None` (nothing written) when `body` is blank or the issue is
    /// unknown. Announces `Comment` and `Issue` (the comment count changed).
    pub fn add_comment(&self, issue_id: String, body: String) -> Result<Option<String>, CoreError> {
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        // The signed-in user's Rails id (None before a sign in), to show them as author.
        let me: Option<i64> = conn
            .query_row("SELECT user_id FROM session_owner WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(storage)?;
        drop(conn);
        let mut created = None;
        // The comment's id exists only after the write, so announce after it.
        self.local_write(Vec::new(), |c| {
            created = view::add_comment(c, &issue_id, &body, me)?;
            Ok(())
        })?;
        if let Some(id) = &created {
            self.emitter.emit(vec![
                EntityChange { kind: EntityKind::Comment, ids: vec![id.clone()] },
                EntityChange { kind: EntityKind::Issue, ids: vec![issue_id] },
            ]);
        }
        Ok(created)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, LinkKind};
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

    fn issue_json(id: i64) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("COR-{id}"), "title": format!("Issue {id}"), "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
            "assignee": null, "creator": null, "project": null, "labels": [], "parent_issue_id": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([issue_json(1), issue_json(2)]));
        rails.on("POST", "/api/v1/teams/5/issues/1/comments", |_| {
            Reply::ok(json!({
                "id": 301, "body": "hello", "parent_id": null, "user": null,
                "created_at": "2026-12-09T10:00:00.000Z", "updated_at": "2026-12-09T10:00:00.000Z"
            }))
        });
        rails.on("POST", "/api/v1/teams/5/issues/1/issue_dependencies", |_| {
            Reply::ok(json!({
                "id": 900, "kind": "relates", "direction": "outgoing",
                "blocking_issue": {"id": 1, "identifier": "COR-1", "title": "x"},
                "blocked_issue": {"id": 2, "identifier": "COR-2", "title": "x"},
                "created_at": "2026-01-01T00:00:00.000Z"
            }))
        });
        rails
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, [String; 2]) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-activity-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        core.start_sync().unwrap();
        // A cycle reports its changes once, when it is finished: wait for that event, not for
        // the rows (which land mid-cycle, leaving the event to arrive after the drain).
        loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == crate::EntityKind::Issue) {
                break;
            }
        }
        core.stop_sync();
        let conn = core.storage().open().unwrap();
        let id = |n: i64| -> String { conn.query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap() };
        let ids = [id(1), id(2)];
        while rx.try_recv().is_ok() {}
        (core, rx, ids)
    }

    fn drain_queue(core: &JaitCore) {
        core.start_sync().unwrap();
        wait_for(|| jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap() == 0);
        core.stop_sync();
    }

    #[test]
    fn a_new_comment_shows_at_once_pending_and_clears_after_rails_accepts_it() {
        let rails = rails();
        let (core, events, [a, _]) = synced(&rails, "comment");
        let id = core.add_comment(a.clone(), "hello".into()).unwrap().unwrap();
        let comments = core.activity(a.clone(), ActivityFilter::Comments).unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].comment_id.as_deref(), Some(id.as_str()));
        assert_eq!((comments[0].text.as_str(), comments[0].pending), ("hello", true));
        assert_eq!(comments[0].kind, ActivityEntryKind::Comment);
        // It also shows under All, never under Changes.
        assert!(core.activity(a.clone(), ActivityFilter::All).unwrap().iter().any(|e| e.pending && e.text == "hello"));
        assert!(core.activity(a.clone(), ActivityFilter::Changes).unwrap().iter().all(|e| e.kind == ActivityEntryKind::Change));
        let mut seen = events.recv_timeout(Duration::from_secs(5)).unwrap();
        seen.sort_by_key(|c| c.kind);
        assert_eq!(
            seen,
            vec![
                EntityChange { kind: EntityKind::Issue, ids: vec![a.clone()] },
                EntityChange { kind: EntityKind::Comment, ids: vec![id.clone()] },
            ]
        );
        drain_queue(&core);
        assert_eq!(rails.requests_to("POST", "/api/v1/teams/5/issues/1/comments").len(), 1);
        let after = core.activity(a, ActivityFilter::Comments).unwrap();
        assert_eq!(after.len(), 1, "synced, not duplicated");
        assert!(!after[0].pending);
        assert_eq!(after[0].text, "hello");
    }

    #[test]
    fn a_pending_change_is_marked_and_stays_out_of_comments() {
        let rails = rails();
        let (core, _events, [a, b]) = synced(&rails, "change");
        core.add_link(a.clone(), LinkKind::RelatesTo, b).unwrap();
        let changes = core.activity(a.clone(), ActivityFilter::Changes).unwrap();
        assert!(changes.iter().all(|e| e.kind == ActivityEntryKind::Change));
        assert!(changes.iter().any(|e| e.pending), "{changes:?}");
        assert!(core.activity(a.clone(), ActivityFilter::Comments).unwrap().is_empty());
        core.add_comment(a.clone(), "later".into()).unwrap();
        let all = core.activity(a, ActivityFilter::All).unwrap();
        assert_eq!(all.last().unwrap().text, "later", "oldest first");
    }

    #[test]
    fn a_blank_comment_is_ignored_and_fires_nothing() {
        let rails = rails();
        let (core, events, [a, _]) = synced(&rails, "blank");
        assert_eq!(core.add_comment(a.clone(), "  ".into()).unwrap(), None);
        assert!(core.activity(a, ActivityFilter::Comments).unwrap().is_empty());
        assert!(events.try_recv().is_err());
    }

    fn project_json() -> serde_json::Value {
        json!({
            "id": 90, "name": "Proj", "description": null, "status": "started", "priority": "medium",
            "lead": null, "start_date": null, "due_date": null, "roadmap_commitment": null,
            "velocity_score": 0, "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0, "behind_schedule": false, "files": [],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    fn project_id(core: &JaitCore) -> String {
        core.storage().open().unwrap().query_row("SELECT id FROM projects WHERE remote_id = 90", [], |r| r.get(0)).unwrap()
    }

    fn synced_project(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String) {
        rails.json("GET", "/api/v1/teams/5/projects", json!([project_json()]));
        rails.json("GET", "/api/v1/teams/5/projects/90", project_json());
        let (core, rx, _) = synced(rails, tag);
        core.start_sync().unwrap();
        wait_for(|| core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM projects", [], |r| r.get::<_, i64>(0)).unwrap() == 1);
        core.stop_sync();
        let id = project_id(&core);
        while rx.try_recv().is_ok() {}
        (core, rx, id)
    }

    #[test]
    fn project_activity_shows_fetched_changes_and_comments_under_each_filter() {
        let rails = rails();
        rails.on("GET", "/api/v1/teams/5/projects/90/activity", |_| {
            Reply::ok(json!([{
                "type": "version", "id": 7, "cursor": "version:7", "created_at": "2026-12-01T10:00:00Z",
                "actor": { "id": 3, "name": "Ann" }, "event": "update", "description": "changed status",
                "changes": [{ "field": "status", "from": "backlog", "to": "started" }]
            }]))
        });
        let (core, events, p) = synced_project(&rails, "pact");
        assert_eq!(core.project_activity(p.clone(), ActivityFilter::Changes).unwrap().len(), 1, "only the created line before a fetch");
        core.refresh_project_activity(p.clone()).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), vec![EntityChange { kind: EntityKind::Project, ids: vec![p.clone()] }]);
        let id = core.add_project_comment(p.clone(), "hello".into()).unwrap().unwrap();
        let all = core.project_activity(p.clone(), ActivityFilter::All).unwrap();
        let texts: Vec<&str> = all.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["created the project", "changed the status from Backlog to Started", "hello"]);
        assert_eq!(all[1].actor.as_deref(), Some("Ann"));
        assert!(all[2].pending && all[2].comment_id.as_deref() == Some(id.as_str()));
        assert!(!all[1].pending);
        let comments = core.project_activity(p.clone(), ActivityFilter::Comments).unwrap();
        assert_eq!(comments.len(), 1);
        let changes = core.project_activity(p.clone(), ActivityFilter::Changes).unwrap();
        assert!(changes.iter().all(|e| e.kind == ActivityEntryKind::Change) && changes.len() == 2);
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), vec![EntityChange { kind: EntityKind::Comment, ids: vec![id.clone()] }]);
        // Once Rails accepts the comment, the Pending mark clears and nothing duplicates.
        rails.on("POST", "/api/v1/teams/5/projects/90/comments", |_| {
            Reply::ok(json!({
                "id": 401, "body": "hello", "parent_id": null, "user": null, "project_id": 90,
                "created_at": "2026-12-09T10:00:00.000Z", "updated_at": "2026-12-09T10:00:00.000Z"
            }))
        });
        drain_queue(&core);
        let after = core.project_activity(p, ActivityFilter::Comments).unwrap();
        assert_eq!(after.len(), 1);
        assert!(!after[0].pending);
    }

    #[test]
    fn a_blank_project_comment_is_ignored_and_an_unreachable_server_stores_nothing() {
        let rails = rails();
        let (core, events, p) = synced_project(&rails, "pblank");
        assert_eq!(core.add_project_comment(p.clone(), " ".into()).unwrap(), None);
        assert!(events.try_recv().is_err());
        // Rails fails: the cache stays as it was.
        rails.on("GET", "/api/v1/teams/5/projects/90/activity", |_| Reply { status: 500, body: json!({"error": "boom"}) });
        assert!(core.refresh_project_activity(p.clone()).is_err());
        assert_eq!(core.project_activity(p, ActivityFilter::All).unwrap().len(), 1);
        assert_eq!(core.project_activity("nope".into(), ActivityFilter::All).unwrap(), vec![]);
    }

    #[test]
    fn refresh_issue_activity_mirrors_server_changes_and_announces_once() {
        let rails = rails();
        rails.on("GET", "/api/v1/teams/5/issues/1/activity", |_| {
            Reply::ok(json!([{
                "type": "version", "id": 7, "cursor": "version:7", "created_at": "2026-12-01T10:00:00Z",
                "actor": { "id": 3, "name": "Ann" }, "event": "update", "description": "changed priority",
                "changes": [{ "field": "priority", "from": "low", "to": "high" }]
            }]))
        });
        let (core, events, [a, _]) = synced(&rails, "refresh");
        assert!(core.activity(a.clone(), ActivityFilter::Changes).unwrap().iter().all(|e| e.actor.as_deref() != Some("Ann")));
        core.refresh_issue_activity(a.clone()).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), vec![EntityChange { kind: EntityKind::Issue, ids: vec![a.clone()] }]);
        let changes = core.activity(a.clone(), ActivityFilter::Changes).unwrap();
        assert!(changes.iter().any(|e| e.actor.as_deref() == Some("Ann") && e.text.contains("priority")), "{changes:?}");
        // Nothing new stored: no event. Events reach the listener through the dispatcher thread,
        // so an empty channel proves nothing; a marker comment queues behind any stray event,
        // making the marker the very next one we may receive.
        core.refresh_issue_activity(a.clone()).unwrap();
        let marker = core.add_comment(a, "marker".into()).unwrap().unwrap();
        let next = events.recv_timeout(Duration::from_secs(60)).unwrap();
        assert_eq!(next[0], EntityChange { kind: EntityKind::Comment, ids: vec![marker] }, "a repeat refresh announced {next:?}");
    }

    #[test]
    fn refresh_issue_activity_stores_nothing_when_the_server_fails() {
        let rails = rails();
        rails.on("GET", "/api/v1/teams/5/issues/1/activity", |_| Reply { status: 500, body: json!({"error": "boom"}) });
        let (core, events, [a, _]) = synced(&rails, "refreshfail");
        let before = core.activity(a.clone(), ActivityFilter::All).unwrap();
        assert!(core.refresh_issue_activity(a.clone()).is_err());
        assert_eq!(core.activity(a, ActivityFilter::All).unwrap(), before);
        assert!(events.try_recv().is_err());
    }
}
