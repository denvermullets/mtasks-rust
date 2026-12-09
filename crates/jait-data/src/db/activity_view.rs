//! The Activity screen's query and the comment command (ADR 0019): one issue's
//! timeline, oldest first, filtered All, Comments or Changes, each entry ready
//! to show and flagged Pending while its edit is still in the sync queue.
//! Pure over a `rusqlite::Connection`.

use rusqlite::{params, Connection, OptionalExtension, Result};

use super::activity::{self, ItemOrigin, TimelineItem};
use super::{queries, sync_queue};
use jait_core::models::Comment;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Comments,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Comment,
    Change,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Stable per entry (a comment's local id, or the change line's key).
    pub key: String,
    pub kind: EntryKind,
    /// Who did it: a member's name, "You" for your own Pending change, or `None`.
    pub actor: Option<String>,
    /// UTC ISO 8601.
    pub at: String,
    /// A comment's Markdown body, or a change line ("moved it to Done").
    pub text: String,
    /// Not synced yet (the Pending badge).
    pub pending: bool,
    /// Comments only: the local comment id and its parent, if a reply.
    pub comment_id: Option<String>,
    pub parent_id: Option<String>,
    /// Reply depth (0 for top-level comments and every change).
    pub depth: usize,
}

/// The issue's Activity entries for `filter`; empty for an unknown issue.
pub fn activity_entries(conn: &Connection, issue_id: &str, filter: Filter) -> Result<Vec<Entry>> {
    let items = activity::activity_for_issue(conn, issue_id)?;
    let comments = queries::comments_for_issue(conn, issue_id)?;
    let mut out = Vec::new();
    for slot in activity::timeline(&items, &comments) {
        match slot {
            TimelineItem::Activity(i) if filter != Filter::Comments => out.push(Entry {
                key: i.key.clone(),
                kind: EntryKind::Change,
                actor: i.actor.name.clone(),
                at: i.at.clone(),
                text: i.text.clone(),
                pending: i.origin == ItemOrigin::Pending,
                comment_id: None,
                parent_id: None,
                depth: 0,
            }),
            TimelineItem::Activity(_) => {}
            TimelineItem::Thread(thread) if filter != Filter::Changes => {
                for (depth, c) in thread {
                    let pending = sync_queue::has_pending_entry(conn, "comment", &c.id)?;
                    let author: Option<String> = match &c.author_id {
                        Some(id) => conn
                            .query_row("SELECT name FROM members WHERE id = ?1", params![id], |r| r.get(0))
                            .optional()?,
                        None => None,
                    };
                    out.push(Entry {
                        key: c.id.clone(),
                        kind: EntryKind::Comment,
                        actor: author.or_else(|| pending.then(|| "You".to_string())),
                        at: c.created_at.clone(),
                        text: c.body.clone(),
                        pending,
                        comment_id: Some(c.id.clone()),
                        parent_id: c.parent_id.clone(),
                        depth,
                    });
                }
            }
            TimelineItem::Thread(_) => {}
        }
    }
    Ok(out)
}

/// Add a top-level comment on `issue_id`: written locally and queued for sync.
/// `author_remote_id` is the signed-in user's Rails id, for immediate local
/// display (Rails sets the author from the token anyway). Returns the new
/// comment's local id, or `None` when `body` is blank or the issue is unknown;
/// nothing is written or queued then.
pub fn add_comment(
    conn: &Connection,
    issue_id: &str,
    body: &str,
    author_remote_id: Option<i64>,
) -> Result<Option<String>> {
    if body.trim().is_empty() || queries::get_issue(conn, issue_id)?.is_none() {
        return Ok(None);
    }
    let author_id = match author_remote_id {
        Some(rid) => queries::find_member_by_remote_id(conn, rid)?.map(|m| m.id),
        None => None,
    };
    let now = super::now_iso();
    let comment = Comment {
        id: uuid::Uuid::new_v4().to_string(),
        remote_id: None,
        issue_id: Some(issue_id.to_string()),
        project_id: None,
        author_id,
        body: body.to_string(),
        parent_id: None,
        created_at: now.clone(),
        updated_at: now,
    };
    let tx = conn.unchecked_transaction()?;
    queries::insert_comment(&tx, &comment)?;
    sync_queue::enqueue(&tx, super::attachments::COMMENT_ENTITY, &comment.id, "create", None)?;
    tx.commit()?;
    Ok(Some(comment.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::activity::ActivityEntry as ApiEntry;
    use crate::db::migrations;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn, &[]).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, remote_id, created_at, updated_at) VALUES ('t1','Core','COR',4,?1,?1)", params![now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, remote_id, created_at, updated_at) VALUES ('l1','Doing',0,'t1',10,?1,?1)", params![now]).unwrap();
        conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, team_number, remote_id, created_at, updated_at) VALUES ('i1','i',4,'l1','t1',7,70,?1,?1)", params![now]).unwrap();
        conn.execute("INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m1','t1','Ann','a@x',5,?1,?1)", params![now]).unwrap();
        conn
    }

    fn server_comment(conn: &Connection, id: &str, parent: Option<&str>, at: &str) {
        queries::insert_comment(
            conn,
            &Comment {
                id: id.into(),
                remote_id: None,
                issue_id: Some("i1".into()),
                project_id: None,
                author_id: Some("m1".into()),
                body: format!("body {id}"),
                parent_id: parent.map(Into::into),
                created_at: at.into(),
                updated_at: at.into(),
            },
        )
        .unwrap();
    }

    fn server_change(conn: &Connection, at: &str) {
        let body = format!(
            r#"[{{"type":"version","id":1,"cursor":"version:1","created_at":"{at}","actor":{{"id":5,"name":"Ann"}},"event":"update","description":"","changes":[{{"field":"priority","from":"low","to":"high"}}]}}]"#
        );
        let entries: Vec<ApiEntry> = serde_json::from_str(&body).unwrap();
        activity::store_batch(conn, "i1", &entries, None, false).unwrap();
    }

    fn keys(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.key.as_str()).collect()
    }

    #[test]
    fn filters_return_their_entries_in_time_order() {
        let conn = mem();
        server_comment(&conn, "c1", None, "2026-02-01T00:00:00.000Z");
        server_change(&conn, "2026-03-01T00:00:00.000Z");
        server_comment(&conn, "c2", None, "2026-04-01T00:00:00.000Z");
        server_comment(&conn, "c1a", Some("c1"), "2026-05-01T00:00:00.000Z");
        let all = activity_entries(&conn, "i1", Filter::All).unwrap();
        // The thread c1 (with its reply) sits at c1's time; the change falls before c2.
        assert_eq!(keys(&all), ["created#0", "c1", "c1a", "version:1#0", "c2"]);
        let comments = activity_entries(&conn, "i1", Filter::Comments).unwrap();
        assert_eq!(keys(&comments), ["c1", "c1a", "c2"]);
        assert!(comments.iter().all(|e| e.kind == EntryKind::Comment));
        assert_eq!(comments[1].depth, 1);
        assert_eq!(comments[1].parent_id.as_deref(), Some("c1"));
        assert_eq!(comments[0].actor.as_deref(), Some("Ann"));
        assert_eq!(comments[0].text, "body c1");
        let changes = activity_entries(&conn, "i1", Filter::Changes).unwrap();
        assert_eq!(keys(&changes), ["created#0", "version:1#0"]);
        assert!(changes.iter().all(|e| e.kind == EntryKind::Change && !e.pending));
    }

    #[test]
    fn a_new_comment_is_pending_until_its_queue_entry_goes() {
        let conn = mem();
        let id = add_comment(&conn, "i1", "hello **there**", Some(5)).unwrap().unwrap();
        let got = activity_entries(&conn, "i1", Filter::Comments).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].comment_id.as_deref(), Some(id.as_str()));
        assert_eq!(got[0].text, "hello **there**");
        assert!(got[0].pending);
        assert_eq!(got[0].actor.as_deref(), Some("Ann"));
        assert_eq!(sync_queue::pending_count(&conn).unwrap(), 1);
        let entry = sync_queue::pending_entries(&conn).unwrap().remove(0);
        assert_eq!((entry.entity_type.as_str(), entry.entity_id.as_str(), entry.action.as_str()), ("comment", id.as_str(), "create"));
        sync_queue::mark_synced(&conn, entry.id.unwrap()).unwrap();
        assert!(!activity_entries(&conn, "i1", Filter::All).unwrap().iter().any(|e| e.pending));
    }

    #[test]
    fn an_unknown_author_shows_as_you_while_pending() {
        let conn = mem();
        add_comment(&conn, "i1", "hi", None).unwrap().unwrap();
        let got = activity_entries(&conn, "i1", Filter::Comments).unwrap();
        assert_eq!(got[0].actor.as_deref(), Some("You"));
    }

    #[test]
    fn blank_bodies_and_unknown_issues_write_nothing() {
        let conn = mem();
        assert_eq!(add_comment(&conn, "i1", " \n ", None).unwrap(), None);
        assert_eq!(add_comment(&conn, "nope", "hi", None).unwrap(), None);
        assert_eq!(sync_queue::pending_count(&conn).unwrap(), 0);
        assert!(activity_entries(&conn, "i1", Filter::Comments).unwrap().is_empty());
    }
}
