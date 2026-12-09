//! The Inbox screen query and the mark-read commands (JRAN-77, ADR 0015).

use jait_data::db::inbox as data;
use jait_data::db::notifications::Filter;

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// Which rows the Inbox lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InboxFilter {
    Unread,
    All,
}

impl From<InboxFilter> for Filter {
    fn from(f: InboxFilter) -> Self {
        match f {
            InboxFilter::Unread => Filter::Unread,
            InboxFilter::All => Filter::All,
        }
    }
}

/// One Inbox row. A rollup ("N issues were created") is a single entry that
/// Rails updates in place.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InboxEntry {
    /// Local id: what change events carry and `mark_notification_read` takes.
    pub id: String,
    pub action: String,
    /// Rails' message, already starting with the actor's name; show as-is.
    pub headline: String,
    pub actor_name: Option<String>,
    /// e.g. "COR-12".
    pub issue_key: Option<String>,
    pub issue_title: Option<String>,
    /// Local issue id when the phone holds the issue; null otherwise.
    pub issue_id: Option<String>,
    pub issue_remote_id: Option<i64>,
    pub team_id: Option<String>,
    pub comment_remote_id: Option<i64>,
    /// ISO-8601 UTC; format relative time in Kotlin.
    pub created_at: String,
    pub unread: bool,
    /// The issue has an unsynced local edit: show the Pending mark.
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InboxScreen {
    /// Newest first.
    pub entries: Vec<InboxEntry>,
    /// The badge number (server's count, lowered by local reads).
    pub unread_count: i64,
}

impl From<data::InboxEntry> for InboxEntry {
    fn from(e: data::InboxEntry) -> Self {
        Self {
            id: e.id,
            action: e.action,
            headline: e.headline,
            actor_name: e.actor_name,
            issue_key: e.issue_key,
            issue_title: e.issue_title,
            issue_id: e.issue_id,
            issue_remote_id: e.issue_remote_id,
            team_id: e.team_id,
            comment_remote_id: e.comment_remote_id,
            created_at: e.created_at,
            unread: e.unread,
            pending: e.pending,
        }
    }
}

fn storage_err(e: impl ToString) -> CoreError {
    CoreError::Storage(e.to_string())
}

#[uniffi::export]
impl JaitCore {
    /// The Inbox screen, newest first. Same rows and order as desktop's Inbox.
    /// Blocking SQLite read: call off the main thread. Re-run it when a change
    /// event names `EntityKind.Notification`.
    pub fn inbox(&self, filter: InboxFilter) -> Result<InboxScreen, CoreError> {
        let conn = self.storage().open().map_err(storage_err)?;
        let s = data::inbox_screen(&conn, filter.into()).map_err(storage_err)?;
        Ok(InboxScreen {
            entries: s.entries.into_iter().map(Into::into).collect(),
            unread_count: s.unread_count,
        })
    }

    /// Mark one Notification (local id) read: applied at once, queued for Rails.
    /// Returns false (and fires no event) when unknown or already read.
    pub fn mark_notification_read(&self, id: String) -> Result<bool, CoreError> {
        let unread = {
            let conn = self.storage().open().map_err(storage_err)?;
            unread_ids(&conn).map_err(storage_err)?.contains(&id)
        };
        if !unread {
            return Ok(false);
        }
        let now = jait_data::db::now_iso();
        let target = id.clone();
        self.local_write(
            vec![EntityChange { kind: EntityKind::Notification, ids: vec![id] }],
            move |conn| data::mark_read_by_id(conn, &target, &now),
        )
    }

    /// Mark every Notification read: applied at once, queued as one read-all.
    /// Returns how many rows flipped (0 fires no event).
    pub fn mark_all_notifications_read(&self) -> Result<u32, CoreError> {
        let ids = {
            let conn = self.storage().open().map_err(storage_err)?;
            unread_ids(&conn).map_err(storage_err)?
        };
        let now = jait_data::db::now_iso();
        if ids.is_empty() {
            // The server may still hold unread rows the phone has not seen; queue
            // the read-all for them (no local row changes, so no event).
            let conn = self.storage().open().map_err(storage_err)?;
            data::mark_all_read_ids(&conn, &now).map_err(storage_err)?;
            return Ok(0);
        }
        let n = ids.len() as u32;
        self.local_write(
            vec![EntityChange { kind: EntityKind::Notification, ids }],
            move |conn| data::mark_all_read_ids(conn, &now).map(|_| ()),
        )?;
        Ok(n)
    }
}

fn unread_ids(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT id FROM notifications WHERE read_at IS NULL ORDER BY id")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeListener;
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    struct Rec(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Rec {
        fn on_changes(&self, c: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(c);
        }
    }

    fn tempdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("jait-ffi-inbox-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn note(id: i64, created: &str, read: Option<&str>, message: &str) -> serde_json::Value {
        json!({"id": id, "action": "mentioned", "message": message, "read_at": read,
               "created_at": created, "updated_at": created,
               "actor": {"id": 1, "name": "Ann"},
               "issue": {"id": 100 + id, "identifier": format!("COR-{id}"), "title": "T", "team_id": 5}})
    }

    /// A core that has polled the given notifications from the fake Rails.
    fn polled(tag: &str, items: Vec<serde_json::Value>, unread: i64) -> (FakeRails, Arc<JaitCore>) {
        let rails = FakeRails::start();
        rails.json(
            "GET",
            "/api/v1/notifications",
            json!({"notifications": items, "meta": {"unread_count": unread, "server_time": "2026-10-31T12:00:00.000Z"}}),
        );
        let dir = tempdir(tag);
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let client = core.client().unwrap().unwrap();
        core.runtime().block_on(jait_data::sync::notif_poll::poll(&client, core.storage()));
        (rails, core)
    }

    fn listen(core: &JaitCore) -> Receiver<Vec<EntityChange>> {
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Rec(Mutex::new(tx)))));
        rx
    }

    fn wait_for_patch(rails: &FakeRails, path: &str) -> jait_data::fake_rails::Recorded {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(r) = rails.requests_to("PATCH", path).into_iter().next() {
                return r;
            }
            assert!(Instant::now() < end, "no PATCH {path}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn three() -> Vec<serde_json::Value> {
        // Read rows older than 30 days are pruned on poll, so "read" is "just now".
        let now = jait_data::db::now_iso();
        vec![
            note(1, "2026-10-31T08:00:00.000Z", None, "Ann mentioned you on COR-1"),
            note(2, "2026-10-31T10:00:00.000Z", Some(now.as_str()), "Ann commented on COR-2"),
            note(3, "2026-10-31T09:00:00.000Z", None, "Ann created 4 issues"),
        ]
    }

    #[test]
    fn an_entry_is_pending_while_its_issue_has_an_unsynced_edit() {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{"id": 11, "name": "Backlog", "color": "#6B7280", "position": 0}]));
        let issue = |n: i64| json!({
            "id": n, "identifier": format!("COR-{n}"), "title": format!("Issue {n}"), "priority": "medium",
            "estimate": null, "due_date": null, "lane": {"id": 11, "name": "Backlog"},
            "assignee": null, "creator": null, "project": null, "labels": [],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        });
        rails.json("GET", "/api/v1/teams/5/issues", json!([issue(1), issue(2)]));
        let mut n1 = note(1, "2026-10-31T08:00:00.000Z", None, "Ann mentioned you on COR-1");
        n1["issue"]["id"] = json!(1);
        let mut n2 = note(2, "2026-10-31T09:00:00.000Z", None, "Ann commented on COR-2");
        n2["issue"]["id"] = json!(2);
        rails.json(
            "GET",
            "/api/v1/notifications",
            json!({"notifications": [n1, n2], "meta": {"unread_count": 2, "server_time": "2026-10-31T12:00:00.000Z"}}),
        );
        let dir = tempdir("pending");
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let rx = listen(&core);
        core.start_sync().unwrap();
        // A cycle reports its changes once, when it is finished: wait for that event
        // before stopping, not for the rows.
        loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == EntityKind::Issue) {
                break;
            }
        }
        core.stop_sync();
        let client = core.client().unwrap().unwrap();
        core.runtime().block_on(jait_data::sync::notif_poll::poll(&client, core.storage()));

        let entries = core.inbox(InboxFilter::All).unwrap().entries;
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.issue_id.is_some() && !e.pending));
        let target = entries.iter().find(|e| e.issue_key.as_deref() == Some("COR-1")).unwrap().issue_id.clone().unwrap();
        core.set_issue_title(target, "Edited offline".into()).unwrap();
        let after = core.inbox(InboxFilter::All).unwrap().entries;
        let pending: Vec<_> = after.iter().filter(|e| e.pending).map(|e| e.issue_key.clone().unwrap()).collect();
        assert_eq!(pending, ["COR-1"]);
    }

    #[test]
    fn the_inbox_is_empty_before_any_poll() {
        let (_r, core) = polled("empty", vec![], 0);
        let s = core.inbox(InboxFilter::All).unwrap();
        assert!(s.entries.is_empty());
        assert_eq!(s.unread_count, 0);
    }

    #[test]
    fn the_inbox_matches_desktops_for_the_same_data() {
        let (_r, core) = polled("match", three(), 2);
        for (f, df) in [(InboxFilter::Unread, Filter::Unread), (InboxFilter::All, Filter::All)] {
            let conn = core.storage().open().unwrap();
            let desktop: Vec<(String, String, bool)> = jait_data::db::notifications::inbox_list(&conn, df)
                .unwrap()
                .into_iter()
                .map(|n| (n.id, n.message, n.read_at.is_none()))
                .collect();
            let phone: Vec<_> = core
                .inbox(f)
                .unwrap()
                .entries
                .into_iter()
                .map(|e| (e.id, e.headline, e.unread))
                .collect();
            assert_eq!(phone, desktop);
        }
        let all = core.inbox(InboxFilter::All).unwrap();
        let order: Vec<_> = all.entries.iter().map(|e| e.issue_key.clone().unwrap()).collect();
        assert_eq!(order, ["COR-2", "COR-3", "COR-1"], "newest first");
        assert_eq!(all.unread_count, 2);
        assert_eq!(core.inbox(InboxFilter::Unread).unwrap().entries.len(), 2);
    }

    #[test]
    fn a_rollup_is_one_entry_even_after_it_is_updated() {
        let (rails, core) = polled("rollup", vec![note(3, "2026-10-31T09:00:00.000Z", None, "Ann created 2 issues")], 1);
        rails.json(
            "GET",
            "/api/v1/notifications",
            json!({"notifications": [note(3, "2026-10-31T09:00:00.000Z", None, "Ann created 5 issues")],
                   "meta": {"unread_count": 1, "server_time": "2026-10-31T13:00:00.000Z"}}),
        );
        let client = core.client().unwrap().unwrap();
        core.runtime().block_on(jait_data::sync::notif_poll::poll(&client, core.storage()));
        let e = core.inbox(InboxFilter::All).unwrap().entries;
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].headline, "Ann created 5 issues");
    }

    #[test]
    fn marking_one_read_updates_at_once_fires_an_event_and_pushes() {
        let (rails, core) = polled("one", three(), 2);
        rails.json("PATCH", "/api/v1/notifications/1/read", json!({}));
        let events = listen(&core);
        let id = core.inbox(InboxFilter::Unread).unwrap().entries.iter().find(|e| e.issue_key.as_deref() == Some("COR-1")).unwrap().id.clone();

        core.start_sync().unwrap();
        assert!(core.mark_notification_read(id.clone()).unwrap());

        let s = core.inbox(InboxFilter::All).unwrap();
        assert_eq!(s.unread_count, 1);
        assert!(!s.entries.iter().find(|e| e.id == id).unwrap().unread);
        assert_eq!(core.inbox(InboxFilter::Unread).unwrap().entries.len(), 1);

        let mut saw = false;
        while let Ok(c) = events.recv_timeout(Duration::from_secs(10)) {
            if c.contains(&EntityChange { kind: EntityKind::Notification, ids: vec![id.clone()] }) {
                saw = true;
                break;
            }
        }
        assert!(saw, "a Notification change event naming the row");
        wait_for_patch(&rails, "/api/v1/notifications/1/read");
        core.stop_sync();
    }

    #[test]
    fn marking_an_unknown_or_read_notification_is_a_quiet_no_op() {
        let (_r, core) = polled("noop", three(), 2);
        let events = listen(&core);
        assert!(!core.mark_notification_read("missing".into()).unwrap());
        let read = core.inbox(InboxFilter::All).unwrap().entries.into_iter().find(|e| !e.unread).unwrap();
        assert!(!core.mark_notification_read(read.id).unwrap());
        assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(core.inbox(InboxFilter::All).unwrap().unread_count, 2);
    }

    #[test]
    fn marking_all_read_updates_at_once_fires_one_event_and_pushes() {
        let (rails, core) = polled("all", three(), 2);
        rails.json("PATCH", "/api/v1/notifications/read_all", json!({"unread_count": 0}));
        let events = listen(&core);
        core.start_sync().unwrap();
        assert_eq!(core.mark_all_notifications_read().unwrap(), 2);

        let s = core.inbox(InboxFilter::Unread).unwrap();
        assert!(s.entries.is_empty());
        assert_eq!(s.unread_count, 0);

        let mut ids = None;
        while let Ok(c) = events.recv_timeout(Duration::from_secs(10)) {
            if let Some(ch) = c.into_iter().find(|c| c.kind == EntityKind::Notification) {
                ids = Some(ch.ids);
                break;
            }
        }
        assert_eq!(ids.expect("a Notification event").len(), 2);
        let req = wait_for_patch(&rails, "/api/v1/notifications/read_all");
        assert_eq!(req.body.unwrap()["before"], "2026-10-31T10:00:00.000Z");
        core.stop_sync();
        assert_eq!(core.mark_all_notifications_read().unwrap(), 0);
    }
}
