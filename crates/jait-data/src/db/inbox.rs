//! The Inbox as a screen sees it (phone and desktop share the rows: this reads
//! the same `notifications::inbox_list` the desktop Inbox shows) and the local
//! mark-read commands addressed by local row id.
//!
//! A rollup ("N issues were created") is one Notification on the server that
//! Rails updates in place; the mirror upserts by remote id, so it is already one
//! entry here and one entry in the list.
use rusqlite::{params, Connection, OptionalExtension, Result};

use super::notifications::{self, Filter, Notification};

/// One Inbox row, ready to draw. The headline is Rails' `message` as-is (it
/// already starts with the actor's name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    /// Local row id; what change events and the mark-read commands use.
    pub id: String,
    pub action: String,
    pub headline: String,
    pub actor_name: Option<String>,
    /// Issue identifier, e.g. "COR-12".
    pub issue_key: Option<String>,
    pub issue_title: Option<String>,
    /// Local id of the issue when the mirror holds it (else open by `issue_remote_id`).
    pub issue_id: Option<String>,
    pub issue_remote_id: Option<i64>,
    /// Local id of the issue's team when known.
    pub team_id: Option<String>,
    pub comment_remote_id: Option<i64>,
    pub created_at: String,
    pub unread: bool,
    /// The issue has an unsynced local edit (the board cards' Pending mark).
    pub pending: bool,
}

/// The Inbox screen: rows newest first, plus the badge number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxScreen {
    pub entries: Vec<InboxEntry>,
    pub unread_count: i64,
}

fn entry(conn: &Connection, n: Notification) -> Result<InboxEntry> {
    let issue_id = match n.issue_remote_id {
        Some(r) => conn
            .query_row("SELECT id FROM issues WHERE remote_id = ?1", params![r], |row| row.get(0))
            .optional()?,
        None => None,
    };
    let team_id = match n.team_remote_id {
        Some(r) => conn
            .query_row("SELECT id FROM teams WHERE remote_id = ?1", params![r], |row| row.get(0))
            .optional()?,
        None => None,
    };
    let pending = match &issue_id {
        Some(id) => conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_queue WHERE entity_type = 'issue' AND entity_id = ?1 AND synced_at IS NULL)",
            params![id],
            |row| row.get(0),
        )?,
        None => false,
    };
    Ok(InboxEntry {
        unread: n.is_unread(),
        id: n.id,
        action: n.action,
        headline: n.message,
        actor_name: n.actor_name,
        issue_key: n.issue_identifier,
        issue_title: n.issue_title,
        issue_id,
        issue_remote_id: n.issue_remote_id,
        team_id,
        comment_remote_id: n.comment_remote_id,
        created_at: n.created_at,
        pending,
    })
}

/// The Inbox under a filter, newest first.
pub fn inbox_screen(conn: &Connection, filter: Filter) -> Result<InboxScreen> {
    let entries = notifications::inbox_list(conn, filter)?
        .into_iter()
        .map(|n| entry(conn, n))
        .collect::<Result<Vec<_>>>()?;
    Ok(InboxScreen { entries, unread_count: notifications::unread_count(conn)? })
}

/// Mark one Notification (by local id) read and queue it. `Ok(false)` when the
/// id is unknown or already read; nothing changes then.
pub fn mark_read_by_id(conn: &Connection, id: &str, now: &str) -> Result<bool> {
    let remote: Option<i64> = conn
        .query_row("SELECT remote_id FROM notifications WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?;
    match remote {
        Some(remote_id) => notifications::mark_read(conn, remote_id, now),
        None => Ok(false),
    }
}

/// Mark everything read and queue it. Returns the local ids that flipped to read.
pub fn mark_all_read_ids(conn: &Connection, now: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT id FROM notifications WHERE read_at IS NULL ORDER BY id")?;
    let ids = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>>>()?;
    drop(stmt);
    notifications::mark_all_read(conn, now)?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrations;
    use crate::db::notifications::{apply_poll, ActorIn, Envelope, IssueIn, MetaIn, NotificationIn};

    const NOW: &str = "2026-10-31T12:00:00.000Z";

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn, &[]).unwrap();
        conn
    }

    fn n(id: i64, created: &str, read: Option<&str>) -> NotificationIn {
        NotificationIn {
            id,
            action: "mentioned".into(),
            message: format!("Ann mentioned you on COR-{id}"),
            read_at: read.map(String::from),
            created_at: created.into(),
            updated_at: created.into(),
            actor: Some(ActorIn { id: 1, name: "Ann".into() }),
            issue: Some(IssueIn { id: 100 + id, identifier: format!("COR-{id}"), title: "T".into(), team_id: Some(5) }),
            comment_id: None,
        }
    }

    fn seed(conn: &Connection, items: Vec<NotificationIn>) {
        let unread = items.iter().filter(|i| i.read_at.is_none()).count() as i64;
        let env = Envelope { notifications: items, meta: MetaIn { unread_count: unread, server_time: NOW.into() } };
        apply_poll(conn, &env, NOW).unwrap();
    }

    #[test]
    fn the_screen_lists_the_same_rows_in_the_same_order_as_the_desktop_inbox() {
        let conn = mem();
        seed(&conn, vec![
            n(1, "2026-10-31T08:00:00.000Z", None),
            n(2, "2026-10-31T10:00:00.000Z", Some("2026-10-31T11:00:00.000Z")),
            n(3, "2026-10-31T09:00:00.000Z", None),
        ]);
        for f in [Filter::Unread, Filter::All] {
            let desktop: Vec<_> = notifications::inbox_list(&conn, f).unwrap().into_iter().map(|x| x.id).collect();
            let screen: Vec<_> = inbox_screen(&conn, f).unwrap().entries.into_iter().map(|e| e.id).collect();
            assert_eq!(screen, desktop);
        }
        assert_eq!(inbox_screen(&conn, Filter::All).unwrap().entries.len(), 3);
        assert_eq!(inbox_screen(&conn, Filter::Unread).unwrap().unread_count, 2);
    }

    #[test]
    fn an_entry_links_to_its_local_issue_and_team_when_mirrored() {
        let conn = mem();
        conn.execute_batch(
            "INSERT INTO teams (id, name, identifier, remote_id, created_at, updated_at) VALUES ('t1','T','COR',5,'x','x');
             INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1','B',0,'t1','x','x');
             INSERT INTO issues (id, title, priority, lane_id, team_id, remote_id, created_at, updated_at)
               VALUES ('i1','Issue',0,'l1','t1',101,'x','x');",
        )
        .unwrap();
        seed(&conn, vec![n(1, "2026-10-31T08:00:00.000Z", None), n(2, "2026-10-31T07:00:00.000Z", None)]);
        let e = inbox_screen(&conn, Filter::All).unwrap().entries;
        assert_eq!((e[0].issue_id.as_deref(), e[0].team_id.as_deref()), (Some("i1"), Some("t1")));
        assert_eq!(e[0].issue_key.as_deref(), Some("COR-1"));
        assert_eq!(e[1].issue_id, None);
    }

    #[test]
    fn marking_one_read_flips_it_lowers_the_badge_and_queues_it() {
        let conn = mem();
        seed(&conn, vec![n(1, "2026-10-31T08:00:00.000Z", None), n(2, "2026-10-31T09:00:00.000Z", None)]);
        let id = inbox_screen(&conn, Filter::All).unwrap().entries[0].id.clone();
        assert!(mark_read_by_id(&conn, &id, NOW).unwrap());
        assert!(!mark_read_by_id(&conn, &id, NOW).unwrap());
        assert!(!mark_read_by_id(&conn, "nope", NOW).unwrap());
        let s = inbox_screen(&conn, Filter::All).unwrap();
        assert_eq!(s.unread_count, 1);
        assert!(!s.entries[0].unread);
        assert_eq!(crate::db::sync_queue::pending_entries(&conn).unwrap().len(), 1);
    }

    #[test]
    fn marking_all_read_returns_the_flipped_ids_and_zeroes_the_badge() {
        let conn = mem();
        seed(&conn, vec![n(1, "2026-10-31T08:00:00.000Z", None), n(2, "2026-10-31T09:00:00.000Z", Some(NOW)), n(3, "2026-10-31T10:00:00.000Z", None)]);
        assert_eq!(mark_all_read_ids(&conn, NOW).unwrap().len(), 2);
        let s = inbox_screen(&conn, Filter::Unread).unwrap();
        assert!(s.entries.is_empty());
        assert_eq!(s.unread_count, 0);
    }
}
