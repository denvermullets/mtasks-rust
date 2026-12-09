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
}
