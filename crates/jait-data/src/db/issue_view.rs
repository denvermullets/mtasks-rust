//! The issue screen's query (ADR 0019): one issue with every field already
//! formatted for display, so a phone never re-derives anything. Pure over a
//! `rusqlite::Connection`; the `today` it compares due dates against is passed in.

use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension, Result};

use super::activity::{self, ItemOrigin};
use super::{queries, sync_queue};
use jait_core::models::Priority;

/// The issue's Lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneValue {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriorityValue {
    /// 0 urgent .. 4 no priority (what a picker writes back).
    pub value: i32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssigneeValue {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelValue {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EstimateValue {
    pub points: f64,
    /// "3pt" / "2.5pt".
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueValue {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// "Jul 6".
    pub label: String,
    /// Past due and not finished.
    pub overdue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectValue {
    pub id: String,
    pub name: String,
}

/// The newest thing that happened to the issue: a change line or a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestEvent {
    /// "Ann moved it to Done", "Ann commented", "You changed priority ...".
    pub text: String,
    /// Timestamp as stored (UTC, ISO 8601); the screen formats it relative.
    pub at: String,
    /// Not yet synced (a Pending change).
    pub pending: bool,
}

/// The Relations row's cheap summary (ADR 0020).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RelationsSummary {
    /// The issue has a parent, Sub-issues or any link (the row shows at all).
    pub has_any: bool,
    pub parent: Option<ParentValue>,
    pub sub_issues_done: usize,
    pub sub_issues_total: usize,
    /// Issues blocking this one that are not finished.
    pub blocked_by_open: usize,
    /// Issues this one blocks.
    pub blocks: usize,
    /// Relates-to and duplicate links, either direction.
    pub related: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentValue {
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
}

/// SQL: the issue row `i` (with its lane joined as `l`) is finished.
const FINISHED: &str = "(i.completed_at IS NOT NULL OR i.canceled_at IS NOT NULL OR COALESCE(l.category, '') IN ('completed','canceled'))";

fn count(conn: &Connection, sql: &str, id: &str) -> Result<usize> {
    conn.query_row(sql, params![id], |r| r.get::<_, i64>(0)).map(|n| n as usize)
}

fn relations_summary(conn: &Connection, issue_id: &str, parent_id: Option<&str>) -> Result<RelationsSummary> {
    let parent = match parent_id {
        Some(pid) => queries::get_issue(conn, pid)?.map(|p| {
            let team_key: String = conn
                .query_row("SELECT identifier FROM teams WHERE id = ?1", params![p.team_id], |r| r.get(0))
                .unwrap_or_default();
            let key = match p.team_number {
                Some(n) => format!("{team_key}-{n}"),
                None => team_key,
            };
            ParentValue { id: p.id, key, title: p.title }
        }),
        None => None,
    };
    let sub_issues_total = count(conn, "SELECT COUNT(*) FROM issues WHERE parent_issue_id = ?1", issue_id)?;
    let sub_issues_done = count(
        conn,
        &format!(
            "SELECT COUNT(*) FROM issues i LEFT JOIN lanes l ON l.id = i.lane_id
             WHERE i.parent_issue_id = ?1 AND {FINISHED}"
        ),
        issue_id,
    )?;
    let blocked_by_open = count(
        conn,
        &format!(
            "SELECT COUNT(*) FROM issue_dependencies d
             JOIN issues i ON i.id = d.blocking_issue_id LEFT JOIN lanes l ON l.id = i.lane_id
             WHERE d.blocked_issue_id = ?1 AND d.kind = 'blocks' AND NOT {FINISHED}"
        ),
        issue_id,
    )?;
    let blocks = count(
        conn,
        "SELECT COUNT(*) FROM issue_dependencies WHERE blocking_issue_id = ?1 AND kind = 'blocks'",
        issue_id,
    )?;
    let related = count(
        conn,
        "SELECT COUNT(*) FROM issue_dependencies
         WHERE (blocking_issue_id = ?1 OR blocked_issue_id = ?1) AND kind IN ('relates','duplicates')",
        issue_id,
    )?;
    let any_blocker = count(
        conn,
        "SELECT COUNT(*) FROM issue_dependencies WHERE blocked_issue_id = ?1 AND kind = 'blocks'",
        issue_id,
    )?;
    Ok(RelationsSummary {
        has_any: parent.is_some() || sub_issues_total > 0 || any_blocker > 0 || blocks > 0 || related > 0,
        parent,
        sub_issues_done,
        sub_issues_total,
        blocked_by_open,
        blocks,
        related,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueView {
    pub id: String,
    pub team_id: String,
    /// "COR-12"; just the team key for an issue with no number yet.
    pub key: String,
    pub title: String,
    /// Markdown source; empty when there is no description.
    pub body: String,
    pub lane: LaneValue,
    pub priority: PriorityValue,
    pub assignee: Option<AssigneeValue>,
    /// By name, ignoring case.
    pub labels: Vec<LabelValue>,
    pub estimate: Option<EstimateValue>,
    pub due: Option<DueValue>,
    pub project: Option<ProjectValue>,
    /// Comments including replies.
    pub comment_count: usize,
    pub latest_event: Option<LatestEvent>,
    /// The issue (or a comment on it) has a local change still in the sync queue.
    pub has_unsynced_changes: bool,
    pub relations: RelationsSummary,
}

/// "3pt" / "2.5pt", as desktop shows an estimate.
pub fn estimate_label(e: f64) -> String {
    if e.fract() == 0.0 {
        format!("{}pt", e as i64)
    } else {
        format!("{e:.1}pt")
    }
}

/// `YYYY-MM-DD` (or an RFC 3339 timestamp) as "Jul 6".
pub fn due_label(raw: &str) -> Option<String> {
    Some(parse_day(raw)?.format("%b %-d").to_string())
}

fn parse_day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// The issue screen for `issue_id`, or `None` if there is no such live issue.
pub fn issue_view(conn: &Connection, issue_id: &str, today: NaiveDate) -> Result<Option<IssueView>> {
    let Some(issue) = queries::get_issue(conn, issue_id)? else {
        return Ok(None);
    };
    let team_key: String = conn
        .query_row("SELECT identifier FROM teams WHERE id = ?1", params![issue.team_id], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    let key = match issue.team_number {
        Some(n) => format!("{team_key}-{n}"),
        None => team_key,
    };

    let (lane, category) = conn
        .query_row(
            "SELECT id, name, color, category FROM lanes WHERE id = ?1",
            params![issue.lane_id],
            |r| {
                Ok((
                    LaneValue { id: r.get(0)?, name: r.get(1)?, color: r.get(2)? },
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?
        .unwrap_or_else(|| (LaneValue { id: issue.lane_id.clone(), name: String::new(), color: None }, None));
    let finished = issue.completed_at.is_some()
        || issue.canceled_at.is_some()
        || matches!(category.as_deref(), Some("completed" | "canceled"));

    let assignee = match &issue.assignee_id {
        Some(id) => conn
            .query_row("SELECT id, name FROM members WHERE id = ?1", params![id], |r| {
                Ok(AssigneeValue { id: r.get(0)?, name: r.get(1)? })
            })
            .optional()?,
        None => None,
    };

    let mut labels = Vec::new();
    for id in queries::label_ids_for_issue(conn, issue_id)? {
        if let Some(l) = queries::get_label(conn, &id)? {
            labels.push(LabelValue { id: l.id, name: l.name, color: l.color });
        }
    }
    labels.sort_by_cached_key(|l| (l.name.to_lowercase(), l.id.clone()));

    let project = match &issue.project_id {
        Some(id) => queries::get_project(conn, id)?.map(|p| ProjectValue { id: p.id, name: p.name }),
        None => None,
    };

    let due = issue.due_date.as_deref().and_then(|raw| {
        let day = parse_day(raw)?;
        Some(DueValue {
            date: day.format("%Y-%m-%d").to_string(),
            label: day.format("%b %-d").to_string(),
            overdue: day < today && !finished,
        })
    });

    let comments = queries::comments_for_issue(conn, issue_id)?;
    let latest_event = latest_event(conn, issue_id, &comments)?;
    let comment_pending = comments
        .iter()
        .map(|c| sync_queue::has_pending_entry(conn, "comment", &c.id))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .any(|p| p);
    let has_unsynced_changes = comment_pending || sync_queue::has_pending_entry(conn, "issue", issue_id)?;

    let relations = relations_summary(conn, issue_id, issue.parent_issue_id.as_deref())?;

    Ok(Some(IssueView {
        id: issue.id,
        team_id: issue.team_id,
        key,
        title: issue.title,
        body: issue.description.unwrap_or_default(),
        lane,
        priority: PriorityValue { value: issue.priority, label: Priority::from_i32(issue.priority).label().to_string() },
        assignee,
        labels,
        estimate: issue.estimate.map(|points| EstimateValue { points, label: estimate_label(points) }),
        due,
        project,
        comment_count: comments.len(),
        latest_event,
        has_unsynced_changes,
        relations,
    }))
}

/// The newest of the Activity lines and the comments (a line wins a tie).
fn latest_event(
    conn: &Connection,
    issue_id: &str,
    comments: &[jait_core::models::Comment],
) -> Result<Option<LatestEvent>> {
    let line = activity::activity_for_issue(conn, issue_id)?.into_iter().last();
    let comment = comments.iter().max_by(|a, b| a.created_at.cmp(&b.created_at));
    let from_line = |l: activity::ActivityItem| LatestEvent {
        text: match &l.actor.name {
            Some(n) => format!("{n} {}", l.text),
            None => l.text,
        },
        at: l.at,
        pending: l.origin == ItemOrigin::Pending,
    };
    let comment_event = match comment {
        None => None,
        Some(c) => {
            let author: Option<String> = match &c.author_id {
                Some(id) => conn
                    .query_row("SELECT name FROM members WHERE id = ?1", params![id], |r| r.get(0))
                    .optional()?,
                None => None,
            };
            Some(LatestEvent {
                text: match author {
                    Some(n) => format!("{n} commented"),
                    None => "New comment".to_string(),
                },
                pending: sync_queue::has_pending_entry(conn, "comment", &c.id)?,
                at: c.created_at.clone(),
            })
        }
    };
    let line_event = line.map(from_line);
    Ok(match (line_event, comment_event) {
        (Some(l), Some(c)) => Some(if c.at > l.at { c } else { l }),
        (l, c) => l.or(c),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_and_due_dates_read_like_desktop() {
        assert_eq!(estimate_label(3.0), "3pt");
        assert_eq!(estimate_label(2.5), "2.5pt");
        assert_eq!(due_label("2026-07-06"), Some("Jul 6".into()));
        assert_eq!(due_label("2026-07-06T10:00:00Z"), Some("Jul 6".into()));
        assert_eq!(due_label("junk"), None);
    }
}
