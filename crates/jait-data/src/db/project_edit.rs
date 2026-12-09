//! Local project edits (JRAN-98, ADR 0021): each writes the project row and
//! queues a `project/update` in one transaction, so the project query shows the
//! change at once and sync pushes it later. `edit` is the one shape they share.

use chrono::NaiveDate;
use jait_core::models::{Priority, Project, ProjectStatus};
use rusqlite::Connection;

use super::{now_iso, queries, sync_queue};

/// Apply `f` to the project and queue the update. `f` returns false to refuse
/// (nothing written). Returns whether anything was written; an unknown project
/// is `false`.
pub fn edit(conn: &Connection, project_id: &str, f: impl FnOnce(&mut Project) -> bool) -> rusqlite::Result<bool> {
    let Some(mut project) = queries::get_project(conn, project_id)? else { return Ok(false) };
    if !f(&mut project) {
        return Ok(false);
    }
    project.updated_at = now_iso();
    let payload = serde_json::to_string(&project).ok();
    let tx = conn.unchecked_transaction()?;
    queries::update_project(&tx, &project)?;
    sync_queue::enqueue(&tx, "project", &project.id, "update", payload.as_deref())?;
    tx.commit()?;
    Ok(true)
}

/// Trimmed; a blank title is refused.
pub fn set_title(conn: &Connection, project_id: &str, title: &str) -> rusqlite::Result<bool> {
    let title = title.trim();
    edit(conn, project_id, |p| {
        if title.is_empty() || p.name == title {
            return false;
        }
        p.name = title.to_string();
        true
    })
}

/// Markdown source. Clearing stores an empty string, which is what gets pushed.
pub fn set_description(conn: &Connection, project_id: &str, text: &str) -> rusqlite::Result<bool> {
    edit(conn, project_id, |p| {
        if p.description.as_deref().unwrap_or("") == text {
            return false;
        }
        p.description = Some(text.to_string());
        true
    })
}

pub fn set_status(conn: &Connection, project_id: &str, status: ProjectStatus) -> rusqlite::Result<bool> {
    edit(conn, project_id, |p| {
        if p.status == Some(status) {
            return false;
        }
        p.status = Some(status);
        true
    })
}

pub fn set_priority(conn: &Connection, project_id: &str, priority: Priority) -> rusqlite::Result<bool> {
    edit(conn, project_id, |p| {
        if p.priority == priority.to_i32() {
            return false;
        }
        p.priority = priority.to_i32();
        true
    })
}

/// `None` clears the lead. A member who is not on the project's team is refused.
pub fn set_lead(conn: &Connection, project_id: &str, lead: Option<&str>) -> rusqlite::Result<bool> {
    let Some(project) = queries::get_project(conn, project_id)? else { return Ok(false) };
    if let Some(id) = lead {
        if !queries::members_for_team(conn, &project.team_id)?.iter().any(|m| m.id == id) {
            return Ok(false);
        }
    }
    edit(conn, project_id, |p| {
        if p.lead_id.as_deref() == lead {
            return false;
        }
        p.lead_id = lead.map(str::to_string);
        true
    })
}

fn valid_date(date: &Option<&str>) -> bool {
    date.map_or(true, |d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
}

/// `YYYY-MM-DD`, or `None` to clear. Anything else is refused.
pub fn set_start_date(conn: &Connection, project_id: &str, date: Option<&str>) -> rusqlite::Result<bool> {
    if !valid_date(&date) {
        return Ok(false);
    }
    edit(conn, project_id, |p| {
        if p.start_date.as_deref() == date {
            return false;
        }
        p.start_date = date.map(str::to_string);
        true
    })
}

pub fn set_target_date(conn: &Connection, project_id: &str, date: Option<&str>) -> rusqlite::Result<bool> {
    if !valid_date(&date) {
        return Ok(false);
    }
    edit(conn, project_id, |p| {
        if p.due_date.as_deref() == date {
            return false;
        }
        p.due_date = date.map(str::to_string);
        true
    })
}

/// The team's members, by name, for the lead picker.
pub fn lead_options(conn: &Connection, project_id: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let Some(project) = queries::get_project(conn, project_id)? else { return Ok(vec![]) };
    let mut members: Vec<(String, String)> =
        queries::members_for_team(conn, &project.team_id)?.into_iter().map(|m| (m.id, m.name)).collect();
    members.sort_by_key(|(_, name)| name.to_lowercase());
    Ok(members)
}
