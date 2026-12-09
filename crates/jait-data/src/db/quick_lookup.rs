//! Quick lookups for the Reference preview (ADR 0019): the small summary the
//! desktop's Hover card shows for an issue key or an @mention. Cheap on purpose:
//! no comments, labels or activity. An unknown reference is `None`, never an error.

use rusqlite::{params, Connection, OptionalExtension, Result};

use jait_core::models::Priority;

/// What the Reference preview shows for an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueSummary {
    /// Local row id, for Open here / Open in new Tab.
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    /// `#RRGGBB` when the team set one.
    pub lane_color: Option<String>,
    pub assignee_name: Option<String>,
    /// "Urgent", "High", "Medium", "Low" or "No priority".
    pub priority_label: String,
}

/// What the Reference preview shows for an @mention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSummary {
    pub id: String,
    pub name: String,
    /// The text written after the @ (a member is mentioned by name).
    pub handle: String,
}

/// The issue with key `IDENT-123` (case-insensitive, a leading `#` tolerated).
pub fn issue_summary_by_key(conn: &Connection, key: &str) -> Result<Option<IssueSummary>> {
    let key = key.trim().trim_start_matches('#');
    let Some((ident, num)) = key.rsplit_once('-') else { return Ok(None) };
    let Ok(number) = num.parse::<i64>() else { return Ok(None) };
    conn.query_row(
        "SELECT i.id, t.identifier, i.team_number, i.title, i.priority,
                COALESCE(l.name, ''), l.color, m.name
         FROM issues i
         JOIN teams t ON t.id = i.team_id
         LEFT JOIN lanes l ON l.id = i.lane_id
         LEFT JOIN members m ON m.id = i.assignee_id
         WHERE t.identifier = ?1 COLLATE NOCASE AND i.team_number = ?2
         ORDER BY i.id LIMIT 1",
        params![ident, number],
        |r| {
            let team_key: String = r.get(1)?;
            let n: i64 = r.get(2)?;
            Ok(IssueSummary {
                id: r.get(0)?,
                key: format!("{team_key}-{n}"),
                title: r.get(3)?,
                priority_label: Priority::from_i32(r.get(4)?).label().to_string(),
                lane_name: r.get(5)?,
                lane_color: r.get(6)?,
                assignee_name: r.get(7)?,
            })
        },
    )
    .optional()
}

/// The member mentioned as `@handle` (name, case-insensitive; the `@` is optional).
pub fn member_summary_by_handle(conn: &Connection, handle: &str) -> Result<Option<MemberSummary>> {
    let handle = handle.trim().trim_start_matches('@').trim();
    if handle.is_empty() {
        return Ok(None);
    }
    conn.query_row(
        "SELECT id, name FROM members WHERE name = ?1 COLLATE NOCASE ORDER BY id LIMIT 1",
        params![handle],
        |r| {
            let name: String = r.get(1)?;
            Ok(MemberSummary { id: r.get(0)?, handle: name.clone(), name })
        },
    )
    .optional()
}
