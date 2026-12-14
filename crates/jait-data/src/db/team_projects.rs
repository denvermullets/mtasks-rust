//! A team's projects sectioned by Roadmap commitment (JRAN-93, ADR 0021), and
//! the command that changes a project's commitment. Sections, order and the
//! "behind" signal follow desktop's Roadmap (`src/views/roadmap.rs`).

use chrono::{Datelike, NaiveDate};
use jait_core::models::{Project, ProjectStatus, RoadmapCommitment};
use jait_core::progress_chart::behind_schedule;
use rusqlite::Connection;

use super::{queries, sync_queue};

pub struct ProjectRow {
    pub id: String,
    /// "PROJ-360"; `None` until the project has synced (see [`project_key`]).
    pub key: Option<String>,
    pub name: String,
    /// `backlog`, `started`, `paused` or `cancelled`; `None` when Rails sent no status.
    pub status: Option<String>,
    /// "Started", or "No status".
    pub status_label: String,
    /// `YYYY-MM-DD`.
    pub target_date: Option<String>,
    /// "Jul 6", or "Jul 6, 2027" in another year.
    pub target_label: Option<String>,
    /// 0-100.
    pub progress: u8,
    /// Past its pace (worked out locally, as desktop does).
    pub behind: bool,
    /// A change to this project is still waiting to sync (⏳).
    pub pending: bool,
}

pub struct ProjectSection {
    /// `now`, `next`, `later` or `none`.
    pub key: &'static str,
    pub title: &'static str,
    pub subtitle: Option<&'static str>,
    pub rows: Vec<ProjectRow>,
}

const LANES: [(RoadmapCommitment, &str, &str); 3] = [
    (RoadmapCommitment::Now, "Now", "Shipping in the next ~6 weeks"),
    (RoadmapCommitment::Next, "Next", "Starting once Now slots open"),
    (RoadmapCommitment::Later, "Later", "On the radar, not committed"),
];

/// A project's display ID, "PROJ-360", from its server id; `None` before its first sync.
pub fn project_key(remote_id: Option<i64>) -> Option<String> {
    remote_id.map(|n| format!("PROJ-{n}"))
}

pub fn status_label(status: Option<ProjectStatus>) -> String {
    let Some(status) = status else { return "No status".into() };
    let mut chars = status.as_str().chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub fn target_label(date: &str, today: NaiveDate) -> String {
    match NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(d) if d.year() != today.year() => format!("{} {}, {}", d.format("%b"), d.day(), d.year()),
        Ok(d) => format!("{} {}", d.format("%b"), d.day()),
        Err(_) => date.to_string(),
    }
}

fn cmp_due_nulls_last(a: &Option<String>, b: &Option<String>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let f = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
    match (f(a), f(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// The four sections for `team_id`, always present (possibly empty). Completed
/// projects are hidden, as on desktop's Roadmap. Lanes sort by target date with
/// undated last; "Not on the Roadmap" sorts by name.
pub fn team_projects(conn: &Connection, team_id: &str, today: NaiveDate) -> rusqlite::Result<Vec<ProjectSection>> {
    let projects: Vec<Project> = queries::projects_for_team(conn, team_id)?
        .into_iter()
        .filter(|p| p.status != Some(ProjectStatus::Completed))
        .collect();
    let issues = queries::issues_for_team(conn, team_id)?;
    let row = |p: &Project| -> rusqlite::Result<ProjectRow> {
        Ok(ProjectRow {
            id: p.id.clone(),
            key: project_key(p.remote_id),
            name: p.name.clone(),
            status: p.status.map(|s| s.as_str().to_string()),
            status_label: status_label(p.status),
            target_date: p.due_date.clone().filter(|d| !d.is_empty()),
            target_label: p.due_date.as_deref().filter(|d| !d.is_empty()).map(|d| target_label(d, today)),
            progress: p.progress_percentage.clamp(0, 100) as u8,
            behind: behind_schedule(p, &issues, today),
            pending: sync_queue::has_pending_entry(conn, "project", &p.id)?,
        })
    };
    let mut sections = Vec::new();
    for (c, title, subtitle) in LANES {
        let mut in_lane: Vec<&Project> = projects.iter().filter(|p| p.roadmap_commitment == Some(c)).collect();
        in_lane.sort_by(|a, b| cmp_due_nulls_last(&a.due_date, &b.due_date));
        sections.push(ProjectSection {
            key: c.as_str(),
            title,
            subtitle: Some(subtitle),
            rows: in_lane.into_iter().map(&row).collect::<Result<_, _>>()?,
        });
    }
    let mut off: Vec<&Project> = projects.iter().filter(|p| p.roadmap_commitment.is_none()).collect();
    off.sort_by_key(|p| p.name.to_lowercase());
    sections.push(ProjectSection {
        key: "none",
        title: "Not on the Roadmap",
        subtitle: None,
        rows: off.into_iter().map(&row).collect::<Result<_, _>>()?,
    });
    Ok(sections)
}

/// Put a project in a Roadmap lane, or take it off with `None`: written locally
/// and queued as a `project/update`. Returns false (nothing written) when the
/// project is unknown or already there.
pub fn set_roadmap_commitment(
    conn: &Connection,
    project_id: &str,
    commitment: Option<RoadmapCommitment>,
) -> rusqlite::Result<bool> {
    let Some(mut project) = queries::get_project(conn, project_id)? else { return Ok(false) };
    if project.roadmap_commitment == commitment {
        return Ok(false);
    }
    project.roadmap_commitment = commitment;
    project.updated_at = super::now_iso();
    let payload = serde_json::to_string(&project).ok();
    let tx = conn.unchecked_transaction()?;
    queries::update_project(&tx, &project)?;
    sync_queue::enqueue(&tx, "project", &project.id, "update", payload.as_deref())?;
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_read_like_desktop() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        assert_eq!(target_label("2026-07-06", today), "Jul 6");
        assert_eq!(target_label("2027-01-02", today), "Jan 2, 2027");
        assert_eq!(status_label(Some(ProjectStatus::Started)), "Started");
        assert_eq!(status_label(None), "No status");
    }
}
