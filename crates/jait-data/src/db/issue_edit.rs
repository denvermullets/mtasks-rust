//! The issue screen's edit commands and picker options (ADR 0019). Every
//! command goes through `queries::edit_issue_queued` like desktop's property
//! pickers, so it writes locally, records a Pending change and queues an
//! `issue/update` push (which always sends the whole field set, so clearing an
//! optional field pushes a clear).

use chrono::NaiveDate;
use rusqlite::{Connection, Result};

use super::queries;
use jait_core::models::{Issue, Priority, Project, Team};

/// The web form's estimate choices, in points (also desktop's issue form).
pub const ESTIMATES: [f64; 6] = [1.0, 2.0, 3.0, 5.0, 8.0, 13.0];

/// Why an edit was refused; nothing was written.
#[derive(Debug)]
pub enum EditError {
    UnknownIssue,
    /// A value the team does not offer, a blank title, a malformed date.
    Invalid(String),
    Db(rusqlite::Error),
}

impl From<rusqlite::Error> for EditError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownIssue => write!(f, "Issue not found"),
            Self::Invalid(m) => write!(f, "{m}"),
            Self::Db(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for EditError {}

/// A project's name for an issue of `home_team_id`: plain at home, `KEY · Name`
/// for another team's (cross-team projects).
pub fn project_label(project: &Project, home_team_id: &str, teams: &[Team]) -> String {
    if project.team_id == home_team_id {
        return project.name.clone();
    }
    match teams.iter().find(|t| t.id == project.team_id) {
        Some(t) => format!("{} · {}", t.identifier, project.name),
        None => project.name.clone(),
    }
}

/// Apply `mutate` to the issue, persist and queue it. Returns whether anything
/// changed (an unchanged value writes and queues nothing). `forget_ext` =
/// (project, assignee) were explicitly chosen, so unresolved cross-team
/// references are dropped.
fn edit(
    conn: &Connection,
    issue_id: &str,
    forget_ext: (bool, bool),
    mutate: impl FnOnce(&mut Issue) -> std::result::Result<(), EditError>,
) -> std::result::Result<bool, EditError> {
    let mut issue = queries::get_issue(conn, issue_id)?.ok_or(EditError::UnknownIssue)?;
    let before = serde_json::to_string(&issue).unwrap_or_default();
    mutate(&mut issue)?;
    if serde_json::to_string(&issue).unwrap_or_default() == before {
        return Ok(false);
    }
    issue.updated_at = super::now_iso();
    let payload = serde_json::to_string(&issue).ok();
    queries::edit_issue_queued(conn, issue_id, "update", payload.as_deref(), |c| {
        if forget_ext.0 || forget_ext.1 {
            queries::forget_issue_ext_refs(c, issue_id, forget_ext.0, forget_ext.1)?;
        }
        queries::update_issue(c, &issue)
    })?;
    Ok(true)
}

fn invalid<T>(msg: &str) -> std::result::Result<T, EditError> {
    Err(EditError::Invalid(msg.to_string()))
}

pub fn set_title(conn: &Connection, issue_id: &str, title: &str) -> std::result::Result<bool, EditError> {
    let title = title.trim().to_string();
    if title.is_empty() {
        return invalid("Title can't be blank");
    }
    edit(conn, issue_id, (false, false), |i| {
        i.title = title;
        Ok(())
    })
}

/// Markdown source; an empty body clears the description.
pub fn set_body(conn: &Connection, issue_id: &str, body: &str) -> std::result::Result<bool, EditError> {
    let body = (!body.trim().is_empty()).then(|| body.to_string());
    edit(conn, issue_id, (false, false), |i| {
        // Empty and absent are the same thing.
        if i.description.as_deref().unwrap_or("") == body.as_deref().unwrap_or("") {
            return Ok(());
        }
        i.description = body;
        Ok(())
    })
}

pub fn set_lane(conn: &Connection, issue_id: &str, lane_id: &str) -> std::result::Result<bool, EditError> {
    edit(conn, issue_id, (false, false), |i| {
        let lanes = queries::lanes_for_team(conn, &i.team_id)?;
        if !lanes.iter().any(|l| l.id == lane_id) {
            return invalid("That Lane isn't on this team");
        }
        i.lane_id = lane_id.to_string();
        Ok(())
    })
}

pub fn set_priority(conn: &Connection, issue_id: &str, priority: i32) -> std::result::Result<bool, EditError> {
    if !(0..=4).contains(&priority) {
        return invalid("Priority must be 0 to 4");
    }
    edit(conn, issue_id, (false, false), |i| {
        i.priority = priority;
        Ok(())
    })
}

/// `None` unassigns.
pub fn set_assignee(conn: &Connection, issue_id: &str, member_id: Option<&str>) -> std::result::Result<bool, EditError> {
    edit(conn, issue_id, (false, true), |i| {
        if let Some(m) = member_id {
            if !queries::members_for_team(conn, &i.team_id)?.iter().any(|x| x.id == m) {
                return invalid("That member isn't on this team");
            }
        }
        i.assignee_id = member_id.map(String::from);
        Ok(())
    })
}

/// Replace the issue's whole label set.
pub fn set_labels(conn: &Connection, issue_id: &str, label_ids: &[String]) -> std::result::Result<bool, EditError> {
    let issue = queries::get_issue(conn, issue_id)?.ok_or(EditError::UnknownIssue)?;
    let team_labels = queries::labels_for_team(conn, &issue.team_id)?;
    let mut wanted: Vec<String> = Vec::new();
    for id in label_ids {
        if !team_labels.iter().any(|l| &l.id == id) {
            return invalid("That label isn't on this team");
        }
        if !wanted.contains(id) {
            wanted.push(id.clone());
        }
    }
    let mut current = queries::label_ids_for_issue(conn, issue_id)?;
    current.sort();
    let mut sorted = wanted.clone();
    sorted.sort();
    if current == sorted {
        return Ok(false);
    }
    queries::edit_issue_queued(conn, issue_id, "update", None, |c| {
        queries::set_issue_labels(c, issue_id, &wanted)
    })?;
    Ok(true)
}

/// `None` clears. Points must be on the estimate scale (or the issue's
/// existing off-scale value).
pub fn set_estimate(conn: &Connection, issue_id: &str, points: Option<f64>) -> std::result::Result<bool, EditError> {
    edit(conn, issue_id, (false, false), |i| {
        if let Some(p) = points {
            if !ESTIMATES.contains(&p) && i.estimate != Some(p) {
                return invalid("That estimate isn't on the scale");
            }
        }
        i.estimate = points;
        Ok(())
    })
}

/// `YYYY-MM-DD`; `None` clears.
pub fn set_due_date(conn: &Connection, issue_id: &str, date: Option<&str>) -> std::result::Result<bool, EditError> {
    if let Some(d) = date {
        if NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err() {
            return invalid("Due date must be YYYY-MM-DD");
        }
    }
    edit(conn, issue_id, (false, false), |i| {
        i.due_date = date.map(String::from);
        Ok(())
    })
}

/// `None` clears.
pub fn set_project(conn: &Connection, issue_id: &str, project_id: Option<&str>) -> std::result::Result<bool, EditError> {
    edit(conn, issue_id, (true, false), |i| {
        if let Some(p) = project_id {
            if !queries::pickable_projects(conn, &i.team_id)?.iter().any(|x| x.id == p) {
                return invalid("That project isn't available to this team");
            }
        }
        i.project_id = project_id.map(String::from);
        Ok(())
    })
}

// ── Picker options ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneOption {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriorityOption {
    pub value: i32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberOption {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelOption {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    /// One of the (up to five) most-used labels: desktop lists these first too.
    pub frequent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectOption {
    pub id: String,
    /// "Launch", or "OPS · Launch" for another team's.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EstimateOption {
    pub points: f64,
    /// "1 point", "3 points".
    pub label: String,
}

/// Everything the seven pickers offer an issue, in desktop order.
#[derive(Debug, Clone, PartialEq)]
pub struct IssueOptions {
    pub lanes: Vec<LaneOption>,
    pub priorities: Vec<PriorityOption>,
    pub members: Vec<MemberOption>,
    pub labels: Vec<LabelOption>,
    pub estimates: Vec<EstimateOption>,
    pub projects: Vec<ProjectOption>,
}

pub fn estimate_option_label(p: f64) -> String {
    if p == 1.0 { "1 point".into() } else { format!("{p} points") }
}

/// Desktop lists No priority first, then Urgent to Low.
pub const PRIORITY_ORDER: [Priority; 5] =
    [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low];

/// The options for a team (lanes by position, members by name, labels by use
/// then name, projects home-first), and the estimate scale; `current_estimate`
/// is added when it is off the scale so editing doesn't lose it.
pub fn options_for_team(
    conn: &Connection,
    team_id: &str,
    current_estimate: Option<f64>,
) -> Result<IssueOptions> {
    let lanes = queries::lanes_for_team(conn, team_id)?
        .into_iter()
        .map(|l| LaneOption { id: l.id, name: l.name, color: l.color })
        .collect();
    let members = queries::members_for_team(conn, team_id)?
        .into_iter()
        .map(|m| MemberOption { id: m.id, name: m.name })
        .collect();

    let mut usage: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (_, label) in queries::issue_labels_for_team(conn, team_id)? {
        *usage.entry(label.id).or_default() += 1;
    }
    let uses = |id: &str| usage.get(id).copied().unwrap_or(0);
    let mut sorted = queries::labels_for_team(conn, team_id)?;
    sorted.sort_by(|a, b| {
        uses(&b.id).cmp(&uses(&a.id)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let mut frequent_left = 5;
    let labels = sorted
        .into_iter()
        .map(|l| {
            let frequent = uses(&l.id) > 0 && frequent_left > 0;
            if frequent {
                frequent_left -= 1;
            }
            LabelOption { id: l.id, name: l.name, color: l.color, frequent }
        })
        .collect();

    let teams = queries::all_teams(conn)?;
    let projects = queries::pickable_projects(conn, team_id)?
        .into_iter()
        .map(|p| ProjectOption { name: project_label(&p, team_id, &teams), id: p.id })
        .collect();

    let mut points: Vec<f64> = ESTIMATES.to_vec();
    if let Some(v) = current_estimate.filter(|v| !ESTIMATES.contains(v)) {
        points.push(v);
    }
    Ok(IssueOptions {
        lanes,
        priorities: PRIORITY_ORDER
            .iter()
            .map(|p| PriorityOption { value: p.to_i32(), label: p.label().to_string() })
            .collect(),
        members,
        labels,
        estimates: points
            .into_iter()
            .map(|p| EstimateOption { points: p, label: estimate_option_label(p) })
            .collect(),
        projects,
    })
}
