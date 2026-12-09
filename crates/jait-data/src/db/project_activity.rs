//! A project's Activity lines (JRAN-100, ADR 0021): the server's field-change
//! versions cached in `project_activity_entries`, a derived "created" line, and
//! a Pending line while a local edit of the project is still in the sync queue.
//! Same `ActivityItem` shape as an issue's, so `activity::timeline` and the
//! Activity view treat both alike.

use rusqlite::{params, Connection, Result};
use serde_json::Value;

use super::activity::{
    self, resolve_actor, strip_html, ActivityItem, ActorSlot, ItemOrigin, StoredEntry,
};
use crate::api::activity::ActivityEntry;

/// Upsert fetched entries for `project_id` by entry cursor, so entries
/// re-delivered at a cursor overlap replace themselves. Only `version` entries
/// exist on a project; anything else is skipped.
pub fn store_entries(conn: &Connection, project_id: &str, entries: &[ActivityEntry]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO project_activity_entries
                (project_id, entry_cursor, created_at, actor_remote_id, actor_name, payload, description)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (project_id, entry_cursor) DO UPDATE SET
                created_at = excluded.created_at,
                actor_remote_id = excluded.actor_remote_id,
                actor_name = excluded.actor_name,
                payload = excluded.payload,
                description = excluded.description",
        )?;
        for entry in entries.iter().filter(|e| matches!(e, ActivityEntry::Version(_))) {
            let row = activity::to_row(entry);
            stmt.execute(params![
                project_id,
                row.cursor,
                row.created_at,
                row.actor_remote_id,
                row.actor_name,
                row.payload.to_string(),
                row.description,
            ])?;
        }
    }
    tx.commit()
}

fn stored(conn: &Connection, project_id: &str) -> Result<Vec<StoredEntry>> {
    let mut stmt = conn.prepare(
        "SELECT entry_cursor, created_at, actor_remote_id, actor_name, payload, description
         FROM project_activity_entries WHERE project_id = ?1 ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map(params![project_id], |r| {
        let payload: String = r.get(4)?;
        Ok(StoredEntry {
            cursor: r.get(0)?,
            entry_type: "version".into(),
            created_at: r.get(1)?,
            actor_remote_id: r.get(2)?,
            actor_name: r.get(3)?,
            payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
            description: r.get(5)?,
        })
    })?;
    rows.collect()
}

/// The project's lines, oldest first; empty for an unknown project.
pub fn items_for_project(conn: &Connection, project_id: &str) -> Result<Vec<ActivityItem>> {
    let created: Option<String> = conn
        .query_row("SELECT created_at FROM projects WHERE id = ?1", params![project_id], |r| r.get(0))
        .map(Some)
        .or_else(|e| if e == rusqlite::Error::QueryReturnedNoRows { Ok(None) } else { Err(e) })?;
    let Some(created) = created else { return Ok(Vec::new()) };
    let mut items = vec![ActivityItem {
        key: "created#0".into(),
        at: activity::normalise_time(&created),
        actor: ActorSlot { remote_id: None, name: None },
        text: "created the project".into(),
        origin: ItemOrigin::Server,
        source_issue_id: None,
        toggle: None,
    }];
    for entry in stored(conn, project_id)? {
        let actor = resolve_actor(conn, entry.actor_remote_id, entry.actor_name.as_deref())?;
        for (i, text) in lines(&entry).into_iter().enumerate() {
            items.push(ActivityItem {
                key: format!("{}#{i}", entry.cursor),
                at: entry.created_at.clone(),
                actor: actor.clone(),
                text,
                origin: ItemOrigin::Server,
                source_issue_id: None,
                toggle: None,
            });
        }
    }
    // An unsynced edit of the project: one Pending line (the queue keeps no
    // per-field record), after every line not later than the edit.
    let queued: Option<String> = conn.query_row(
        "SELECT MAX(created_at) FROM sync_queue
         WHERE entity_type = 'project' AND entity_id = ?1 AND synced_at IS NULL",
        params![project_id],
        |r| r.get(0),
    )?;
    if let Some(at) = queued {
        let pos = items.iter().rposition(|i| i.at <= at).map_or(0, |p| p + 1);
        items.insert(
            pos,
            ActivityItem {
                key: "pending:project#0".into(),
                at,
                actor: ActorSlot { remote_id: None, name: Some("You".into()) },
                text: "updated the project".into(),
                origin: ItemOrigin::Pending,
                source_issue_id: None,
                toggle: None,
            },
        );
    }
    Ok(items)
}

/// One line per changed field; the server's own description when the entry has
/// no field we know.
fn lines(entry: &StoredEntry) -> Vec<String> {
    let lines: Vec<String> = entry.payload["changes"]
        .as_array()
        .map(|cs| cs.iter().filter_map(change_line).collect())
        .unwrap_or_default();
    if !lines.is_empty() {
        return lines;
    }
    let text = strip_html(&entry.description);
    vec![if text.is_empty() { "updated the project".into() } else { text }]
}

fn change_line(c: &Value) -> Option<String> {
    let field = c["field"].as_str()?;
    let label = match field {
        "lead_id" => "lead",
        "start_date" => "start date",
        "due_date" => "due date",
        "roadmap_commitment" => "roadmap commitment",
        other => other,
    };
    let value = |v: &Value| -> Option<String> {
        match v {
            Value::Null => None,
            Value::Object(o) => o.get("name").and_then(Value::as_str).map(String::from),
            Value::String(s) if field == "priority" => Some(activity::priority_name_label(s)),
            Value::String(s) if field == "status" => Some(capitalise(s)),
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    };
    let (from, to) = (value(&c["from"]), value(&c["to"]));
    Some(match (field, from, to) {
        ("description", _, _) => "changed the description".into(),
        ("name", Some(f), Some(t)) => format!("renamed the project from {f} to {t}"),
        (_, Some(f), Some(t)) => format!("changed the {label} from {f} to {t}"),
        (_, None, Some(t)) => format!("set the {label} to {t}"),
        (_, Some(f), None) => format!("cleared the {label} (was {f})"),
        (_, None, None) => format!("cleared the {label}"),
    })
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}
