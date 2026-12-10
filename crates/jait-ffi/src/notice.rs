//! The Notification poll result (JRAN-79, ADR 0015): one poll of the Inbox feed,
//! answered with what the phone should do to its System notifications.
//!
//! The core records what it has raised (`raised_notifications`) and the newest
//! Notification it has raised (`notification_raise_state`), so the app stays
//! stateless: it raises, replaces and clears exactly what a result says. Every
//! notice is built from the local mirror after the fetch, never from the wire.
//! The very first poll on a fresh database only sets the baseline (the feed's
//! backfill is not raised, as on desktop).

use jait_data::db::inbox as data;
use jait_data::db::migrations::Migration;
use jait_data::db::notifications::Filter;
use jait_data::sync::notif_poll::{self, PollOutcome};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// Android migration 2001: what the phone has raised, and the newest raised.
pub(crate) const MIGRATION_2001: Migration = Migration {
    version: 2001,
    name: "notification_raise_state",
    up: "CREATE TABLE IF NOT EXISTS raised_notifications (
            remote_id INTEGER PRIMARY KEY,
            updated_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS notification_raise_state (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            last_raised_remote_id INTEGER NOT NULL
         );",
};

/// One System notification to raise. Post it with `tag`; if one with that tag is
/// showing it is replaced, not stacked.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoticeToRaise {
    /// Stable identity for the Android notification tag. A rollup keeps it as it
    /// grows ("2 issues were created" becomes "5 issues were created").
    pub tag: String,
    /// True when a notice with this tag was raised by an earlier poll.
    pub replaces: bool,
    /// Local Notification id (what `markNotificationRead` takes).
    pub id: String,
    /// Kind of Notification, e.g. "mentioned", "assigned".
    pub action: String,
    /// Rails' message, already starting with the actor's name.
    pub headline: String,
    pub actor_name: Option<String>,
    /// e.g. "COR-12".
    pub issue_key: Option<String>,
    pub issue_title: Option<String>,
    pub issue_id: Option<String>,
    pub issue_remote_id: Option<i64>,
    pub team_id: Option<String>,
    pub comment_remote_id: Option<i64>,
    /// ISO-8601 UTC.
    pub created_at: String,
}

/// What one Notification poll found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum NotificationPoll {
    /// The fetch worked. Raise (oldest first) and clear as listed.
    Polled {
        raise: Vec<NoticeToRaise>,
        /// Tags of notices raised earlier whose Notification is now read (or gone).
        clear: Vec<String>,
    },
    /// The fetch failed (offline, server error). Raise nothing; the app shows
    /// the fallback "New activity in Inbox" notice.
    Failed { message: String },
    /// The server rejected the token (401): sync is stopped, nothing to raise.
    SignedOut,
}

pub(crate) fn tag_for(remote_id: i64) -> String {
    format!("notification-{remote_id}")
}

fn storage_err(e: impl ToString) -> CoreError {
    CoreError::Storage(e.to_string())
}

/// Work out the raise and clear lists from the mirror and record them as done.
fn plan_and_record(conn: &Connection) -> rusqlite::Result<(Vec<NoticeToRaise>, Vec<String>, Vec<String>)> {
    let tx = conn.unchecked_transaction()?;
    let last: Option<i64> = tx
        .query_row("SELECT last_raised_remote_id FROM notification_raise_state WHERE id = 1", [], |r| r.get(0))
        .optional()?;
    let Some(last) = last else {
        let max: i64 =
            tx.query_row("SELECT COALESCE(MAX(remote_id), 0) FROM notifications", [], |r| r.get(0))?;
        tx.execute("INSERT INTO notification_raise_state (id, last_raised_remote_id) VALUES (1, ?1)", [max])?;
        tx.commit()?;
        return Ok((vec![], vec![], vec![]));
    };

    // Raise: unread and newer than the last raised, or already raised and updated since.
    let mut stmt = tx.prepare(
        "SELECT n.id, n.remote_id, n.updated_at, r.remote_id IS NOT NULL AND r.updated_at != n.updated_at
         FROM notifications n LEFT JOIN raised_notifications r ON r.remote_id = n.remote_id
         WHERE n.read_at IS NULL
           AND (n.remote_id > ?1 OR (r.remote_id IS NOT NULL AND r.updated_at != n.updated_at))
         ORDER BY n.remote_id",
    )?;
    let due: Vec<(String, i64, String, bool)> = stmt
        .query_map([last], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);

    let screen = data::inbox_screen(&tx, Filter::All)?;
    let mut raise = Vec::new();
    let mut raised_ids = Vec::new();
    let mut newest = last;
    for (id, remote_id, updated_at, replaces) in due {
        let Some(e) = screen.entries.iter().find(|e| e.id == id) else { continue };
        raise.push(NoticeToRaise {
            tag: tag_for(remote_id),
            replaces,
            id: e.id.clone(),
            action: e.action.clone(),
            headline: e.headline.clone(),
            actor_name: e.actor_name.clone(),
            issue_key: e.issue_key.clone(),
            issue_title: e.issue_title.clone(),
            issue_id: e.issue_id.clone(),
            issue_remote_id: e.issue_remote_id,
            team_id: e.team_id.clone(),
            comment_remote_id: e.comment_remote_id,
            created_at: e.created_at.clone(),
        });
        raised_ids.push(id);
        newest = newest.max(remote_id);
        tx.execute(
            "INSERT INTO raised_notifications (remote_id, updated_at) VALUES (?1, ?2)
             ON CONFLICT(remote_id) DO UPDATE SET updated_at = excluded.updated_at",
            params![remote_id, updated_at],
        )?;
    }

    // Clear: raised earlier, now read or no longer in the mirror.
    let mut stmt = tx.prepare(
        "SELECT r.remote_id FROM raised_notifications r
         LEFT JOIN notifications n ON n.remote_id = r.remote_id
         WHERE n.remote_id IS NULL OR n.read_at IS NOT NULL
         ORDER BY r.remote_id",
    )?;
    let gone: Vec<i64> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    drop(stmt);
    for rid in &gone {
        tx.execute("DELETE FROM raised_notifications WHERE remote_id = ?1", [rid])?;
    }
    tx.execute("UPDATE notification_raise_state SET last_raised_remote_id = ?1 WHERE id = 1", [newest])?;
    tx.commit()?;
    let clear = gone.into_iter().map(tag_for).collect();
    Ok((raise, clear, raised_ids))
}

#[uniffi::export]
impl JaitCore {
    /// One Notification poll: fetch the feed, then say what the phone should do.
    /// Call on app open and from the periodic background job; it needs
    /// credentials but not `start_sync`. A fetch failure is a result
    /// (`Failed`), not an error. Blocking network and SQLite work: call off the
    /// main thread. Fires a Notification change event when the Inbox changed.
    pub fn poll_notifications(&self) -> Result<NotificationPoll, CoreError> {
        let (storage, settings, emitter, session) =
            (self.storage().clone(), self.settings.clone(), self.emitter.clone(), self.session.clone());
        self.runtime().block_on(async move { poll_decision(&storage, &settings, &emitter, &session).await })
    }
}

/// The poll behind `poll_notifications`, over clones of the core's parts so the
/// Live connection's worker can run the very same decisions (JRAN-152).
pub(crate) async fn poll_decision(
    storage: &jait_data::Storage,
    settings: &std::sync::Mutex<crate::CoreSettings>,
    emitter: &crate::changes::Emitter,
    session: &crate::session::Session,
) -> Result<NotificationPoll, CoreError> {
    let s = settings.lock().unwrap().clone();
    let client = match (s.base_url, s.token) {
        (Some(b), Some(t)) => jait_data::api::ApiClient::new(b, t).map_err(|e| CoreError::Network(e.to_string()))?,
        _ => return Err(CoreError::MissingToken),
    };
    match notif_poll::poll(&client, storage).await {
        PollOutcome::AuthFailed => {
            session.token_rejected();
            Ok(NotificationPoll::SignedOut)
        }
        PollOutcome::Failed(message) => Ok(NotificationPoll::Failed { message }),
        PollOutcome::Polled(report) => {
            let conn = storage.open().map_err(storage_err)?;
            let (raise, clear, _) = plan_and_record(&conn).map_err(storage_err)?;
            if report.changed || !raise.is_empty() || !clear.is_empty() {
                let ids: Vec<String> = raise.iter().map(|n| n.id.clone()).collect();
                emitter.emit(vec![EntityChange { kind: EntityKind::Notification, ids }]);
            }
            Ok(NotificationPoll::Polled { raise, clear })
        }
    }
}

/// A Notification read elsewhere (the Live connection's `read` / `read_all`
/// event): mark the mirror rows read without queueing a write (the server
/// already has it), then plan, which clears the notices raised for them.
/// `remote_id` of `None` is read-all.
pub(crate) fn apply_read_elsewhere(
    storage: &jait_data::Storage,
    emitter: &crate::changes::Emitter,
    remote_id: Option<i64>,
) -> Result<NotificationPoll, CoreError> {
    let conn = storage.open().map_err(storage_err)?;
    let now = jait_data::db::now_iso();
    let before = jait_data::db::notifications::unread_count(&conn).map_err(storage_err)?;
    let changed = match remote_id {
        Some(id) => conn.execute("UPDATE notifications SET read_at = ?1 WHERE remote_id = ?2 AND read_at IS NULL", params![now, id]),
        None => conn.execute("UPDATE notifications SET read_at = ?1 WHERE read_at IS NULL", params![now]),
    }
    .map_err(storage_err)?;
    let count = if remote_id.is_none() { 0 } else { before - changed as i64 };
    if changed > 0 || remote_id.is_none() {
        jait_data::db::notifications::set_unread_count(&conn, count).map_err(storage_err)?;
    }
    let (raise, clear, _) = plan_and_record(&conn).map_err(storage_err)?;
    if changed > 0 || !clear.is_empty() {
        emitter.emit(vec![EntityChange { kind: EntityKind::Notification, ids: vec![] }]);
    }
    Ok(NotificationPoll::Polled { raise, clear })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::sync::Arc;

    fn tempdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("jait-ffi-notice-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn note(id: i64, updated: &str, read: Option<&str>, message: &str) -> serde_json::Value {
        json!({"id": id, "action": "mentioned", "message": message, "read_at": read,
               "created_at": format!("2026-10-31T0{id}:00:00.000Z"), "updated_at": updated,
               "actor": {"id": 1, "name": "Ann"},
               "issue": {"id": 100 + id, "identifier": format!("COR-{id}"), "title": format!("Title {id}"), "team_id": 5}})
    }

    fn feed(rails: &FakeRails, items: Vec<serde_json::Value>) {
        let unread = items.iter().filter(|i| i["read_at"].is_null()).count();
        rails.json(
            "GET",
            "/api/v1/notifications",
            json!({"notifications": items, "meta": {"unread_count": unread, "server_time": "2026-10-31T12:00:00.000Z"}}),
        );
    }

    fn start(tag: &str) -> (FakeRails, Arc<JaitCore>) {
        let rails = FakeRails::start();
        let dir = tempdir(tag);
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        (rails, core)
    }

    /// A core past its baseline poll of an empty feed.
    fn baselined(tag: &str) -> (FakeRails, Arc<JaitCore>) {
        let (rails, core) = start(tag);
        feed(&rails, vec![]);
        assert_eq!(core.poll_notifications().unwrap(), NotificationPoll::Polled { raise: vec![], clear: vec![] });
        (rails, core)
    }

    fn polled(core: &JaitCore) -> (Vec<NoticeToRaise>, Vec<String>) {
        match core.poll_notifications().unwrap() {
            NotificationPoll::Polled { raise, clear } => (raise, clear),
            other => panic!("expected Polled, got {other:?}"),
        }
    }

    #[test]
    fn a_new_unread_notification_is_raised_with_its_local_data() {
        let (rails, core) = baselined("raise");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "Ann mentioned you on COR-1")]);
        let (raise, clear) = polled(&core);
        assert!(clear.is_empty());
        assert_eq!(raise.len(), 1);
        let n = &raise[0];
        assert_eq!(n.tag, "notification-1");
        assert!(!n.replaces);
        assert_eq!(n.issue_key.as_deref(), Some("COR-1"));
        assert_eq!(n.issue_title.as_deref(), Some("Title 1"));
        assert_eq!(n.actor_name.as_deref(), Some("Ann"));
        assert_eq!(n.action, "mentioned");
        assert_eq!(n.headline, "Ann mentioned you on COR-1");
    }

    #[test]
    fn polling_again_with_nothing_new_raises_and_clears_nothing() {
        let (rails, core) = baselined("again");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "m")]);
        assert_eq!(polled(&core).0.len(), 1);
        assert_eq!(polled(&core), (vec![], vec![]));
    }

    #[test]
    fn the_first_poll_on_a_fresh_database_raises_nothing() {
        let (rails, core) = start("backfill");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "old"), note(2, "2026-10-31T02:00:00.000Z", None, "old")]);
        assert_eq!(polled(&core), (vec![], vec![]));
        feed(&rails, vec![
            note(1, "2026-10-31T01:00:00.000Z", None, "old"),
            note(2, "2026-10-31T02:00:00.000Z", None, "old"),
            note(3, "2026-10-31T03:00:00.000Z", None, "new"),
        ]);
        let (raise, _) = polled(&core);
        assert_eq!(raise.iter().map(|n| n.tag.as_str()).collect::<Vec<_>>(), ["notification-3"]);
    }

    #[test]
    fn read_elsewhere_clears_the_notice_once() {
        let (rails, core) = baselined("clear");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "m")]);
        polled(&core);
        feed(&rails, vec![note(1, "2026-10-31T05:00:00.000Z", Some(&jait_data::db::now_iso()), "m")]);
        assert_eq!(polled(&core), (vec![], vec!["notification-1".to_string()]));
        assert_eq!(polled(&core), (vec![], vec![]));
    }

    #[test]
    fn reading_it_in_the_phones_own_inbox_clears_at_the_next_poll() {
        let (rails, core) = baselined("own");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "m")]);
        let (raise, _) = polled(&core);
        assert!(core.mark_notification_read(raise[0].id.clone()).unwrap());
        assert_eq!(polled(&core), (vec![], vec!["notification-1".to_string()]));
    }

    #[test]
    fn an_updated_rollup_replaces_its_notice_under_the_same_tag() {
        let (rails, core) = baselined("rollup");
        feed(&rails, vec![note(3, "2026-10-31T03:00:00.000Z", None, "Ann created 2 issues")]);
        let first = polled(&core).0;
        feed(&rails, vec![note(3, "2026-10-31T04:00:00.000Z", None, "Ann created 5 issues")]);
        let (raise, clear) = polled(&core);
        assert!(clear.is_empty());
        assert_eq!(raise.len(), 1);
        assert_eq!(raise[0].tag, first[0].tag);
        assert!(raise[0].replaces);
        assert_eq!(raise[0].headline, "Ann created 5 issues");
        assert_eq!(polled(&core), (vec![], vec![]));
    }

    #[test]
    fn several_new_notifications_are_raised_oldest_first() {
        let (rails, core) = baselined("order");
        feed(&rails, vec![
            note(2, "2026-10-31T02:00:00.000Z", None, "b"),
            note(1, "2026-10-31T01:00:00.000Z", None, "a"),
        ]);
        let tags: Vec<_> = polled(&core).0.into_iter().map(|n| n.tag).collect();
        assert_eq!(tags, ["notification-1", "notification-2"]);
    }

    #[test]
    fn a_failed_fetch_is_a_failure_result_and_changes_nothing() {
        let (rails, core) = baselined("fail");
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "m")]);
        polled(&core);
        rails.on("GET", "/api/v1/notifications", |_| Reply { status: 500, body: json!({"error": "boom"}) });
        assert!(matches!(core.poll_notifications().unwrap(), NotificationPoll::Failed { .. }));
        // The failure lost nothing: the notice is still tracked and a recovery poll is quiet.
        feed(&rails, vec![note(1, "2026-10-31T01:00:00.000Z", None, "m")]);
        assert_eq!(polled(&core), (vec![], vec![]));
    }

    #[test]
    fn an_unreachable_server_is_a_failure_result() {
        let (_rails, core) = start("down");
        core.set_credentials("http://127.0.0.1:1".into(), "tok".into()).unwrap();
        assert!(matches!(core.poll_notifications().unwrap(), NotificationPoll::Failed { .. }));
    }

    #[test]
    fn a_rejected_token_signs_out_and_raises_nothing() {
        let (rails, core) = baselined("401");
        rails.on("GET", "/api/v1/notifications", |_| Reply { status: 401, body: json!({"error": "unauthorized"}) });
        assert_eq!(core.poll_notifications().unwrap(), NotificationPoll::SignedOut);
        assert_eq!(core.session_state(), crate::SessionState::SignedOut);
    }

    #[test]
    fn polling_without_credentials_is_an_error() {
        let dir = tempdir("nocreds");
        let core = JaitCore::new(dir.join("j.db").to_string_lossy().into(), dir.join("f").to_string_lossy().into()).unwrap();
        assert!(matches!(core.poll_notifications(), Err(CoreError::MissingToken)));
    }

    #[test]
    fn the_android_list_stays_in_its_range() {
        for m in [&MIGRATION_2001] {
            assert!(m.version >= 2000);
            assert!(jait_data::db::migrations::SHARED.iter().all(|s| s.version != m.version));
        }
    }
}
