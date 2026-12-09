//! The project page query (JRAN-95, ADR 0021): title, description, fields,
//! "N open of M", the Progress card's numbers and the burndown series. The
//! series is desktop's (`jait_core::progress_chart`); the numbers are worked
//! out from the project's local issues so they move with the calendar.

use chrono::{Datelike, NaiveDate};
use jait_core::models::{Issue, Priority, Project, ProjectStatus};
use jait_core::progress_chart::{self, ChartData};
use rusqlite::{Connection, Result};

use super::{queries, sync_queue};

fn status_label(status: Option<ProjectStatus>) -> String {
    let Some(status) = status else { return "No status".into() };
    let mut chars = status.as_str().chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// "Jul 6", or "Jul 6, 2027" in another year than `today`'s.
fn target_label(date: &str, today: NaiveDate) -> String {
    match NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(d) if d.year() != today.year() => format!("{} {}, {}", d.format("%b"), d.day(), d.year()),
        Ok(d) => format!("{} {}", d.format("%b"), d.day()),
        Err(_) => date.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DateValue {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// "Jul 6", or "Jul 6, 2027" in another year.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPoint {
    pub date: String,
    pub label: String,
    pub scope: u32,
    pub started: u32,
    pub completed: u32,
    /// The expected-progress line; `None` without a start and a later target date.
    pub expected: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgressCard {
    pub done: u32,
    pub scope: u32,
    /// 0-100.
    pub percent: u8,
    /// Days from today to the target date: negative once past it.
    pub days_left: Option<i64>,
    /// "12 days left", "1 day left", "Due today", "3 days overdue".
    pub days_label: Option<String>,
    pub behind: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectView {
    pub id: String,
    pub team_id: String,
    pub title: String,
    /// Markdown source, empty when there is none.
    pub description: String,
    /// `backlog`, `started`, `paused`, `completed`, `cancelled`; `None` when unset.
    pub status: Option<String>,
    pub status_label: String,
    pub priority: i32,
    pub priority_label: String,
    pub lead: Option<(String, String)>,
    pub start: Option<DateValue>,
    pub target: Option<DateValue>,
    /// `now`, `next`, `later`; `None` is "Not on the Roadmap".
    pub roadmap: Option<String>,
    pub open_issues: u32,
    pub total_issues: u32,
    pub progress: ProgressCard,
    /// Sampled like desktop's chart (at most 60 days).
    pub series: Vec<SeriesPoint>,
    /// The week-by-week table: every 7 days from the first day, plus the last.
    pub weekly: Vec<SeriesPoint>,
    /// The day the numbers were computed for (`YYYY-MM-DD`): the chart's "Today" marker.
    pub today: String,
    /// A change to this project is waiting to sync (⏳).
    pub pending: bool,
}

fn date_value(raw: &Option<String>, today: NaiveDate) -> Option<DateValue> {
    let raw = raw.as_deref().filter(|s| !s.is_empty())?;
    let date = raw.get(..10).unwrap_or(raw).to_string();
    Some(DateValue { label: target_label(&date, today), date })
}

fn points(data: &ChartData, today: NaiveDate) -> Vec<SeriesPoint> {
    data.snapshots
        .iter()
        .enumerate()
        .map(|(i, s)| SeriesPoint {
            date: s.date.format("%Y-%m-%d").to_string(),
            label: target_label(&s.date.format("%Y-%m-%d").to_string(), today),
            scope: s.scope,
            started: s.started,
            completed: s.completed,
            expected: data.expected.as_ref().and_then(|e| e.get(i).copied()),
        })
        .collect()
}

pub fn days_label(days: i64) -> String {
    match days {
        0 => "Due today".into(),
        1 => "1 day left".into(),
        d if d > 1 => format!("{d} days left"),
        -1 => "1 day overdue".into(),
        d => format!("{} days overdue", -d),
    }
}

fn resolved(i: &Issue) -> bool {
    i.completed_at.is_some() || i.canceled_at.is_some()
}

pub fn project_view(conn: &Connection, project_id: &str, today: NaiveDate) -> Result<Option<ProjectView>> {
    let Some(project) = queries::get_project(conn, project_id)? else { return Ok(None) };
    let mut issues: Vec<Issue> = queries::issues_for_team(conn, &project.team_id)?
        .into_iter()
        .filter(|i| i.project_id.as_deref() == Some(project.id.as_str()))
        .collect();
    issues.extend(queries::cross_team_issues_for_project(conn, &project.id)?);
    Ok(Some(build(conn, &project, &issues, today)?))
}

fn build(conn: &Connection, project: &Project, issues: &[Issue], today: NaiveDate) -> Result<ProjectView> {
    let lead = match &project.lead_id {
        Some(id) => queries::members_for_team(conn, &project.team_id)?
            .into_iter()
            .find(|m| &m.id == id)
            .map(|m| (m.id, m.name)),
        None => None,
    };
    // With no local issues, Rails' own counts are all there is.
    let (done, scope) = if issues.is_empty() {
        (project.completed_issues_count.max(0) as u32, project.total_issues_count.max(0) as u32)
    } else {
        (issues.iter().filter(|i| resolved(i)).count() as u32, issues.len() as u32)
    };
    let percent = if scope == 0 { 0 } else { ((done as f64 / scope as f64) * 100.0).round() as u8 };
    let days_left = progress_chart::days_to_target(project, today);
    let series = progress_chart::compute(project, issues, today);
    Ok(ProjectView {
        id: project.id.clone(),
        team_id: project.team_id.clone(),
        title: project.name.clone(),
        description: project.description.clone().unwrap_or_default(),
        status: project.status.map(|s| s.as_str().to_string()),
        status_label: status_label(project.status),
        priority: project.priority,
        priority_label: Priority::from_i32(project.priority).label().to_string(),
        lead,
        start: date_value(&project.start_date, today),
        target: date_value(&project.due_date, today),
        roadmap: project.roadmap_commitment.map(|c| c.as_str().to_string()),
        open_issues: scope - done.min(scope),
        total_issues: scope,
        progress: ProgressCard {
            done,
            scope,
            percent: percent.min(100),
            days_left,
            days_label: days_left.map(days_label),
            behind: progress_chart::behind_schedule(project, issues, today),
        },
        series: points(&series, today),
        weekly: points(&progress_chart::weekly(project, issues, today), today),
        today: today.format("%Y-%m-%d").to_string(),
        pending: sync_queue::has_pending_entry(conn, "project", &project.id)?,
    })
}
