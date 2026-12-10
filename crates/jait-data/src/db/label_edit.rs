//! Label commands (JRAN-114): create, rename and recolour, delete, and the
//! picker's search. Like desktop's label modal they write locally and queue a
//! `label/create`, `label/update` or `label/delete` push (an unsynced label's
//! pending create re-reads the row, so renaming it queues nothing more).

use rusqlite::{Connection, Result};

use super::issue_edit::{label_options, LabelOption};
use super::queries::{self, LabelEditError};
use super::sync_queue;
use jait_core::models::Label;

/// The six swatches a label can take (Rails `Label.random_color`, desktop's modal).
pub const SWATCHES: [&str; 6] = ["#ef4444", "#f59e0b", "#10b981", "#3b82f6", "#8b5cf6", "#ec4899"];

/// Why a label command was refused; nothing was written.
#[derive(Debug, PartialEq, Eq)]
pub enum LabelError {
    UnknownLabel,
    UnknownTeam,
    Blank,
    /// Another label on the team already has the name (ignoring case).
    Duplicate,
    /// Not one of [`SWATCHES`].
    BadColor,
    Db(String),
}

impl From<rusqlite::Error> for LabelError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl std::fmt::Display for LabelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownLabel => write!(f, "Label no longer exists"),
            Self::UnknownTeam => write!(f, "Team not found"),
            Self::Blank => write!(f, "Name can't be blank"),
            Self::Duplicate => write!(f, "A label with that name already exists"),
            Self::BadColor => write!(f, "Pick one of the six colours"),
            Self::Db(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for LabelError {}

/// The swatch for `color` (any case), lowercase.
fn swatch(color: &str) -> Option<String> {
    let c = color.trim().to_lowercase();
    SWATCHES.contains(&c.as_str()).then_some(c)
}

/// What a command touched, for the change event.
#[derive(Debug, PartialEq, Eq)]
pub struct LabelChange {
    pub label_id: String,
    /// Local ids of issues whose label list changed (delete only).
    pub issue_ids: Vec<String>,
}

fn has_name(conn: &Connection, team_id: &str, name: &str, except: Option<&str>) -> Result<bool> {
    let lower = name.to_lowercase();
    Ok(queries::labels_for_team(conn, team_id)?
        .iter()
        .any(|l| Some(l.id.as_str()) != except && l.name.to_lowercase() == lower))
}

/// New label on the team. Returns its local id.
pub fn create(conn: &Connection, team_id: &str, name: &str, color: &str) -> std::result::Result<String, LabelError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LabelError::Blank);
    }
    let color = swatch(color).ok_or(LabelError::BadColor)?;
    if !queries::all_teams(conn)?.iter().any(|t| t.id == team_id) {
        return Err(LabelError::UnknownTeam);
    }
    if has_name(conn, team_id, name, None)? {
        return Err(LabelError::Duplicate);
    }
    let now = super::now_iso();
    let label = Label {
        id: uuid::Uuid::new_v4().to_string(),
        remote_id: None,
        team_id: team_id.to_string(),
        name: name.to_string(),
        color: Some(color),
        created_at: now.clone(),
        updated_at: now,
    };
    let tx = conn.unchecked_transaction()?;
    queries::insert_label(&tx, &label)?;
    sync_queue::enqueue(&tx, "label", &label.id, "create", None)?;
    tx.commit()?;
    Ok(label.id)
}

/// Rename and recolour. Returns whether anything changed (the same name and
/// colour writes and queues nothing). A colour the label already has is kept
/// even if it is off the swatches (labels pulled from Rails may carry any).
pub fn update(conn: &Connection, label_id: &str, name: &str, color: &str) -> std::result::Result<bool, LabelError> {
    let label = queries::get_label(conn, label_id)?.ok_or(LabelError::UnknownLabel)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(LabelError::Blank);
    }
    let same_color = label.color.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(color.trim()));
    let color = if same_color {
        label.color.clone().unwrap_or_default()
    } else {
        swatch(color).ok_or(LabelError::BadColor)?
    };
    if label.name == name && same_color {
        return Ok(false);
    }
    let tx = conn.unchecked_transaction()?;
    let needs_push = queries::edit_label(&tx, label_id, name, &color).map_err(|e| match e {
        LabelEditError::Blank => LabelError::Blank,
        LabelEditError::Duplicate => LabelError::Duplicate,
        LabelEditError::Missing => LabelError::UnknownLabel,
    })?;
    if needs_push {
        sync_queue::enqueue(&tx, "label", label_id, "update", None)?;
    }
    tx.commit()?;
    Ok(true)
}

/// Delete the label, detaching it from issues and projects.
pub fn delete(conn: &Connection, label_id: &str) -> std::result::Result<LabelChange, LabelError> {
    queries::get_label(conn, label_id)?.ok_or(LabelError::UnknownLabel)?;
    let mut stmt = conn.prepare("SELECT issue_id FROM issue_labels WHERE label_id = ?1 ORDER BY issue_id")?;
    let issue_ids = stmt.query_map([label_id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>>>()?;
    drop(stmt);
    // `delete_label` runs its own transaction, like desktop's delete.
    if let Some(payload) = queries::delete_label(conn, label_id)? {
        sync_queue::enqueue(conn, "label", label_id, "delete", Some(&payload))?;
    }
    Ok(LabelChange { label_id: label_id.to_string(), issue_ids })
}

/// The picker's search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelSearch {
    /// Matches, in picker order (most used first, then by name).
    pub labels: Vec<LabelOption>,
    /// The query is non-blank and no label is named exactly that, so the
    /// picker offers "Create \"query\"".
    pub can_create: bool,
}

/// Labels on the team whose name contains `query` (ignoring case); a blank
/// query lists them all.
pub fn search(conn: &Connection, team_id: &str, query: &str) -> Result<LabelSearch> {
    let q = query.trim().to_lowercase();
    let all = label_options(conn, team_id)?;
    let can_create = !q.is_empty() && !all.iter().any(|l| l.name.to_lowercase() == q);
    let labels = all.into_iter().filter(|l| l.name.to_lowercase().contains(&q)).collect();
    Ok(LabelSearch { labels, can_create })
}
