//! The Dashboard screen query: a Dashboard's groups evaluated with
//! `jait_core::dashboard_eval` (the code desktop runs) over every non-archived
//! team's mirror, then formatted into rows for a screen. Kotlin never groups,
//! filters or sorts. A group with nothing matching stays, with zero rows.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use jait_core::dashboard_eval::{self, GroupConfig, Header, Input, Mirror};
use jait_core::models::{Issue, Label, Lane, Member, Priority, Project, Team};
use rusqlite::Connection;

use super::{dashboards, queries};

/// One issue row. The team and project columns desktop shows are left out (ADR 0021).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Local issue id.
    pub id: String,
    /// "COR-12"; `None` before the issue has a number.
    pub key: Option<String>,
    pub title: String,
    /// 0 Urgent .. 3 Low, 4 No priority.
    pub priority: i32,
    pub priority_label: String,
    /// The lane's name.
    pub lane: String,
    /// Desktop's due cell: "Today", "Overdue · 3d" or "Tue Jan 5".
    pub due: Option<String>,
    pub due_overdue: bool,
    pub assignee: Option<String>,
    /// The issue has an unsynced local edit (the board cards' Pending mark).
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Local group id.
    pub id: String,
    pub name: String,
    pub description: String,
    /// "#RRGGBB" as stored.
    pub color: String,
    /// Rows after the filter chip and Mine only (equals `rows.len()`).
    pub count: usize,
    pub rows: Vec<Row>,
    /// The group has no sources at all.
    pub no_sources: bool,
    /// Every source was dropped as unreachable.
    pub inaccessible: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub id: String,
    pub name: String,
    pub groups: Vec<Group>,
}

/// Everything a Dashboard is evaluated from, owned: all non-archived teams' data.
pub struct DashboardData {
    pub name: String,
    pub id: String,
    pub groups: Vec<GroupConfig>,
    pub teams: Vec<Team>,
    pub projects: Vec<Project>,
    pub labels: Vec<Label>,
    pub lanes: Vec<Lane>,
    pub members: Vec<Member>,
    pub issues: Vec<Issue>,
    pub issue_labels: HashMap<String, Vec<Label>>,
    /// Issues with an unpushed edit.
    pub pending: HashSet<String>,
}

impl DashboardData {
    /// `None` when the Dashboard is unknown.
    pub fn load(conn: &Connection, dashboard_id: &str) -> rusqlite::Result<Option<Self>> {
        let Some(dashboard) = dashboards::get(conn, dashboard_id)? else { return Ok(None) };
        let mut groups = Vec::new();
        for group in dashboards::groups_for(conn, dashboard_id)? {
            let sources = dashboards::sources_for(conn, &group.id)?;
            groups.push(GroupConfig { group, sources });
        }
        let teams = queries::all_teams(conn)?;
        let mut data = DashboardData {
            name: dashboard.name,
            id: dashboard.id,
            groups,
            projects: Vec::new(),
            labels: Vec::new(),
            lanes: Vec::new(),
            members: Vec::new(),
            issues: Vec::new(),
            issue_labels: HashMap::new(),
            pending: super::board::pending_issue_ids(conn)?,
            teams: Vec::new(),
        };
        for team in teams.iter().filter(|t| t.archived_at.is_none()) {
            let id = &team.id;
            data.lanes.extend(queries::lanes_for_team(conn, id)?);
            data.issues.extend(queries::issues_for_team(conn, id)?);
            data.projects.extend(queries::projects_for_team(conn, id)?);
            data.members.extend(queries::members_for_team(conn, id)?);
            data.labels.extend(queries::labels_for_team(conn, id)?);
            for (issue_id, label) in queries::issue_labels_for_team(conn, id)? {
                data.issue_labels.entry(issue_id).or_default().push(label);
            }
        }
        data.teams = teams;
        Ok(Some(data))
    }
}

/// Evaluate and format. `me` is the signed-in user's Rails id; `today` decides
/// which due dates are overdue.
pub fn render(data: &DashboardData, header: Header, me: Option<i64>, today: NaiveDate) -> Screen {
    let ev = dashboard_eval::evaluate(&Input {
        groups: &data.groups,
        mirror: Mirror {
            teams: &data.teams,
            projects: &data.projects,
            labels: &data.labels,
            lanes: &data.lanes,
            members: &data.members,
            issues: &data.issues,
            issue_labels: &data.issue_labels,
        },
        current_user_remote_id: me,
        today,
        header,
    });
    let team_key: HashMap<&str, &str> = data.teams.iter().map(|t| (t.id.as_str(), t.identifier.as_str())).collect();
    let lane: HashMap<&str, &str> = data.lanes.iter().map(|l| (l.id.as_str(), l.name.as_str())).collect();
    let member: HashMap<&str, &str> = data.members.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect();
    let row = |i: &Issue| {
        let due = dashboard_eval::due_label(i, &data.projects, ev.today);
        Row {
            id: i.id.clone(),
            key: match (team_key.get(i.team_id.as_str()), i.team_number) {
                (Some(k), Some(n)) => Some(format!("{k}-{n}")),
                _ => None,
            },
            title: i.title.clone(),
            priority: i.priority,
            priority_label: Priority::from_i32(i.priority).label().to_string(),
            lane: lane.get(i.lane_id.as_str()).map(|s| s.to_string()).unwrap_or_default(),
            due_overdue: due.as_ref().is_some_and(|d| d.overdue),
            due: due.map(|d| d.text),
            assignee: i.assignee_id.as_deref().and_then(|a| member.get(a)).map(|s| s.to_string()),
            pending: data.pending.contains(&i.id),
        }
    };
    Screen {
        id: data.id.clone(),
        name: data.name.clone(),
        groups: ev
            .groups
            .iter()
            .map(|g| {
                let rows: Vec<Row> = g.issues.iter().map(|i| row(i)).collect();
                Group {
                    id: g.group.id.clone(),
                    name: g.group.name.clone(),
                    description: g.group.description.clone(),
                    color: g.group.color.clone(),
                    count: rows.len(),
                    rows,
                    no_sources: g.no_sources,
                    inaccessible: g.inaccessible,
                }
            })
            .collect(),
    }
}
