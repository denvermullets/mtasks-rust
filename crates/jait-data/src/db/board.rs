//! The board screen query: a team's issues grouped, ordered, filtered and
//! formatted for a screen, using `jait_core::display` (the same evaluation the
//! desktop board runs, so phone and desktop agree). Kotlin never re-groups or
//! re-sorts; it pages through `Board::groups`.
//!
//! The source (`BoardData`) is separate from the rendering so later screens
//! reuse it: My Issues loads every team and merges lanes by name, a project's
//! board loads that project's issues (JRAN-51, JRAN-102).

use std::collections::{HashMap, HashSet};

use chrono::{Local, NaiveDate};
use jait_core::display::{
    self, CardProperty, CompletedWithin, Data, DisplayOptions, Filters, GroupBy, OrderBy,
};
use jait_core::lane_icon::LaneIcon;
use jait_core::models::{Issue, Label, Lane, Member, Priority, Project, Team};
use jait_core::search_match;
use rusqlite::Connection;

use super::queries;

/// The display options a board starts with on the phone: by lane, in the
/// database's order, completed and canceled issues hidden, and the card
/// properties a phone card has room for. Sub-groups, view mode, empty groups and
/// the dependency overlay have no phone equivalent (ADR 0018) and keep their
/// defaults.
pub fn default_options() -> DisplayOptions {
    DisplayOptions {
        group_by: GroupBy::Status,
        order_by: OrderBy::Manual,
        show_completed: false,
        completed_within: CompletedWithin::Nothing,
        properties: vec![
            CardProperty::Id,
            CardProperty::Priority,
            CardProperty::Labels,
            CardProperty::Assignee,
            CardProperty::DueDate,
        ],
        ..DisplayOptions::default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardLabel {
    pub name: String,
    pub color: Option<String>,
}

/// One card, formatted. Optional pieces are `None`/empty when the display options
/// hide that property (or the issue has none of it).
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// Local issue id (what change events and commands use).
    pub id: String,
    /// The issue's team key, e.g. "COR". Always set; My Issues shows it.
    pub team_key: String,
    /// "COR-12"; `None` when the Id property is off or the issue has no number yet.
    pub key: Option<String>,
    pub title: String,
    pub priority: Option<i32>,
    pub priority_label: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<CardLabel>,
    pub project: Option<String>,
    /// "Jul 6".
    pub due: Option<String>,
    pub due_overdue: bool,
    /// The lane's name.
    pub status: Option<String>,
    pub estimate: Option<f64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// Has an edit queued that hasn't reached the server yet.
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Stable id of the group: a lane id, a priority number, a member, project
    /// or label id, or "" for the none bucket. What "Move to" (B3) is keyed on.
    pub key: String,
    pub title: String,
    pub icon: Option<LaneIcon>,
    pub count: usize,
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub groups: Vec<Group>,
}

/// Everything a board is built from, owned. `data()` borrows it for `display`.
pub struct BoardData {
    pub team: Option<Team>,
    pub teams: Vec<Team>,
    pub merge_lanes_by_name: bool,
    pub lanes: Vec<Lane>,
    pub issues: Vec<Issue>,
    pub members: Vec<Member>,
    pub projects: Vec<Project>,
    pub labels: Vec<Label>,
    pub issue_labels: HashMap<String, Vec<Label>>,
    /// Issues with an unpushed edit.
    pub pending: HashSet<String>,
}

/// Every issue with an unpushed edit: the Pending mark on cards, Dashboard
/// rows and Inbox entries.
pub fn pending_issue_ids(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT q.entity_id FROM sync_queue q
         JOIN issues i ON i.id = q.entity_id
         WHERE q.entity_type = 'issue' AND q.synced_at IS NULL",
    )?;
    let ids = stmt.query_map([], |r| r.get::<_, String>(0))?;
    ids.collect()
}

impl BoardData {
    /// One team's board. `None` when the team is unknown.
    pub fn for_team(conn: &Connection, team_id: &str) -> rusqlite::Result<Option<BoardData>> {
        let teams = queries::all_teams(conn)?;
        let Some(team) = teams.iter().find(|t| t.id == team_id).cloned() else {
            return Ok(None);
        };
        let mut projects = queries::projects_for_team(conn, team_id)?;
        // Other teams' projects holding this team's issues: named on cards.
        projects.extend(queries::other_team_projects_for_team(conn, team_id)?);
        let mut issue_labels: HashMap<String, Vec<Label>> = HashMap::new();
        for (issue_id, label) in queries::issue_labels_for_team(conn, team_id)? {
            issue_labels.entry(issue_id).or_default().push(label);
        }
        let pending = {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT q.entity_id FROM sync_queue q
                 JOIN issues i ON i.id = q.entity_id
                 WHERE q.entity_type = 'issue' AND q.synced_at IS NULL AND i.team_id = ?1",
            )?;
            let ids = stmt.query_map([team_id], |r| r.get::<_, String>(0))?;
            ids.collect::<rusqlite::Result<HashSet<String>>>()?
        };
        Ok(Some(BoardData {
            team: Some(team),
            teams,
            merge_lanes_by_name: false,
            lanes: queries::lanes_for_team(conn, team_id)?,
            issues: queries::issues_for_team(conn, team_id)?,
            members: queries::members_for_team(conn, team_id)?,
            projects,
            labels: queries::labels_for_team(conn, team_id)?,
            issue_labels,
            pending,
        }))
    }

    /// One project's board: its issues from every team (cross-team ones too),
    /// with those teams' lanes, labels and members. `None` when the project is
    /// unknown. Same-named lanes of different teams merge into one group, and a
    /// card's key names its own team. Reuses `for_team` for the project's home
    /// team and layers the other teams on, as the desktop's project page does.
    pub fn for_project(conn: &Connection, project_id: &str) -> rusqlite::Result<Option<BoardData>> {
        let Some(project) = queries::get_project(conn, project_id)? else {
            return Ok(None);
        };
        let Some(mut d) = Self::for_team(conn, &project.team_id)? else {
            return Ok(None);
        };
        d.issues.retain(|i| i.project_id.as_deref() == Some(project_id));
        let extra = queries::cross_team_issues_for_project(conn, project_id)?;
        let mut others: Vec<String> = extra.iter().map(|i| i.team_id.clone()).collect();
        others.sort();
        others.dedup();
        for team_id in &others {
            d.lanes.extend(queries::lanes_for_team(conn, team_id)?);
            d.labels.extend(queries::labels_for_team(conn, team_id)?);
            for m in queries::members_for_team(conn, team_id)? {
                if !d.members.iter().any(|x| x.id == m.id) {
                    d.members.push(m);
                }
            }
            for (issue_id, label) in queries::issue_labels_for_team(conn, team_id)? {
                d.issue_labels.entry(issue_id).or_default().push(label);
            }
        }
        if !others.is_empty() {
            d.team = None;
            d.merge_lanes_by_name = true;
            let ids: Vec<&str> = extra.iter().map(|i| i.id.as_str()).collect();
            if !ids.is_empty() {
                let json = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into());
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT q.entity_id FROM sync_queue q
                     WHERE q.entity_type = 'issue' AND q.synced_at IS NULL
                       AND q.entity_id IN (SELECT value FROM json_each(?1))",
                )?;
                let rows = stmt.query_map([json], |r| r.get::<_, String>(0))?;
                for id in rows {
                    d.pending.insert(id?);
                }
            }
        }
        d.issues.extend(extra);
        // Cards name the project's own team's projects; make sure this one is known.
        if !d.projects.iter().any(|p| p.id == project.id) {
            d.projects.push(project);
        }
        Ok(Some(d))
    }

    /// Every non-archived team's data in one source, for My Issues: lanes of
    /// all teams (the board merges same-named ones), every issue, and members
    /// de-duplicated (a person on several teams is one row).
    pub fn for_all_teams(conn: &Connection) -> rusqlite::Result<BoardData> {
        let teams = queries::all_teams(conn)?;
        let mut out = BoardData {
            team: None,
            teams: teams.clone(),
            merge_lanes_by_name: true,
            lanes: Vec::new(),
            issues: Vec::new(),
            members: Vec::new(),
            projects: Vec::new(),
            labels: Vec::new(),
            issue_labels: HashMap::new(),
            pending: HashSet::new(),
        };
        let mut seen_members = HashSet::new();
        let mut seen_projects = HashSet::new();
        for team in teams.iter().filter(|t| t.archived_at.is_none()) {
            let id = team.id.as_str();
            out.lanes.extend(queries::lanes_for_team(conn, id)?);
            out.issues.extend(queries::issues_for_team(conn, id)?);
            out.labels.extend(queries::labels_for_team(conn, id)?);
            out.members.extend(
                queries::members_for_team(conn, id)?.into_iter().filter(|m| seen_members.insert(m.id.clone())),
            );
            let mut projects = queries::projects_for_team(conn, id)?;
            projects.extend(queries::other_team_projects_for_team(conn, id)?);
            out.projects.extend(projects.into_iter().filter(|p| seen_projects.insert(p.id.clone())));
            for (issue_id, label) in queries::issue_labels_for_team(conn, id)? {
                out.issue_labels.entry(issue_id).or_default().push(label);
            }
        }
        out.pending = pending_issue_ids(conn)?;
        Ok(out)
    }

    pub fn data(&self) -> Data<'_> {
        Data {
            team: self.team.as_ref(),
            teams: &self.teams,
            merge_lanes_by_name: self.merge_lanes_by_name,
            lanes: &self.lanes,
            issues: &self.issues,
            members: &self.members,
            projects: &self.projects,
            labels: &self.labels,
            issue_labels: &self.issue_labels,
        }
    }
}

/// A team's board under `opts`, `filters` and the search text `search`.
/// `None` when the team is unknown.
pub fn team_board(
    conn: &Connection,
    team_id: &str,
    opts: &DisplayOptions,
    filters: &Filters,
    search: &str,
) -> rusqlite::Result<Option<Board>> {
    Ok(BoardData::for_team(conn, team_id)?
        .map(|d| render(&d, opts, filters, search, Local::now().date_naive())))
}

/// A project's board under `opts`, `filters` and the search text `search`.
/// `None` when the project is unknown.
pub fn project_board(
    conn: &Connection,
    project_id: &str,
    opts: &DisplayOptions,
    filters: &Filters,
    search: &str,
) -> rusqlite::Result<Option<Board>> {
    Ok(BoardData::for_project(conn, project_id)?
        .map(|d| render(&d, opts, filters, search, Local::now().date_naive())))
}

/// My Issues: the issues assigned to the user with Rails id `me`, across all
/// teams, with same-named lanes merged. `me` unknown (the phone isn't signed in
/// yet) matches nothing. Filters are the board's, with a status filter widened to
/// every team's lane of that name.
pub fn my_issues(
    conn: &Connection,
    me: Option<i64>,
    opts: &DisplayOptions,
    filters: &Filters,
    search: &str,
) -> rusqlite::Result<Board> {
    let src = BoardData::for_all_teams(conn)?;
    let ids = display::my_member_ids(&src.members, me);
    let filters = display::my_issues_filters(filters, &ids, &src.lanes);
    Ok(render(&src, opts, &filters, search, Local::now().date_naive()))
}

/// Group, filter, order and format. `today` decides which due dates are overdue.
pub fn render(
    src: &BoardData,
    opts: &DisplayOptions,
    filters: &Filters,
    search: &str,
    today: NaiveDate,
) -> Board {
    let data = src.data();
    let needle = search_match::needle(search);
    let columns = display::build_board(&data, opts, filters, &needle);
    let lane_name: HashMap<&str, &str> =
        src.lanes.iter().map(|l| (l.id.as_str(), l.name.as_str())).collect();
    let member_name: HashMap<&str, &str> =
        src.members.iter().map(|m| (m.id.as_str(), m.name.as_str())).collect();
    let project_name: HashMap<&str, &str> =
        src.projects.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
    let shows = |p| opts.shows(p);
    let card = |issue: &Issue| -> Card {
        let team_key = data.team_of(issue).map(|t| t.identifier.clone()).unwrap_or_default();
        let due = issue.due_date.as_deref().and_then(due_label);
        let overdue = shows(CardProperty::DueDate)
            && !display::is_completed(issue)
            && issue.due_date.as_deref().and_then(parse_day).is_some_and(|d| d < today);
        Card {
            id: issue.id.clone(),
            key: match issue.team_number {
                Some(n) if shows(CardProperty::Id) && !team_key.is_empty() => {
                    Some(format!("{team_key}-{n}"))
                }
                _ => None,
            },
            team_key,
            title: issue.title.clone(),
            priority: shows(CardProperty::Priority).then_some(issue.priority),
            priority_label: shows(CardProperty::Priority)
                .then(|| Priority::from_i32(issue.priority).label().to_string()),
            assignee: issue
                .assignee_id
                .as_deref()
                .filter(|_| shows(CardProperty::Assignee))
                .and_then(|id| member_name.get(id))
                .map(|s| s.to_string()),
            labels: if shows(CardProperty::Labels) {
                src.issue_labels
                    .get(&issue.id)
                    .map(|ls| {
                        ls.iter()
                            .map(|l| CardLabel { name: l.name.clone(), color: l.color.clone() })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            },
            project: issue
                .project_id
                .as_deref()
                .filter(|_| shows(CardProperty::Project))
                .and_then(|id| project_name.get(id))
                .map(|s| s.to_string()),
            due: due.filter(|_| shows(CardProperty::DueDate)),
            due_overdue: overdue,
            status: lane_name
                .get(issue.lane_id.as_str())
                .filter(|_| shows(CardProperty::Status))
                .map(|s| s.to_string()),
            estimate: issue.estimate.filter(|_| shows(CardProperty::Estimate)),
            created_at: shows(CardProperty::Created).then(|| issue.created_at.clone()),
            updated_at: shows(CardProperty::Updated).then(|| issue.updated_at.clone()),
            pending: src.pending.contains(&issue.id),
        }
    };
    Board {
        groups: columns
            .into_iter()
            .map(|c| Group {
                count: c.issues.len(),
                cards: c.issues.iter().map(|i| card(i)).collect(),
                key: c.key,
                title: c.title,
                icon: c.lane_icon,
            })
            .collect(),
    }
}

fn parse_day(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.get(..10)?, "%Y-%m-%d").ok()
}

/// `2026-07-06` (or an RFC 3339 timestamp) as `Jul 6`, as the desktop card shows it.
fn due_label(raw: &str) -> Option<String> {
    Some(parse_day(raw)?.format("%b %-d").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_labels_read_like_the_desktop() {
        assert_eq!(due_label("2026-07-06").as_deref(), Some("Jul 6"));
        assert_eq!(due_label("2026-07-06T10:00:00Z").as_deref(), Some("Jul 6"));
        assert_eq!(due_label("junk"), None);
    }

    #[test]
    fn the_phone_default_groups_by_lane_and_hides_completed() {
        let o = default_options();
        assert_eq!(o.group_by, GroupBy::Status);
        assert_eq!(o.completed_filter(), display::CompletedFilter::Hide);
    }
}
