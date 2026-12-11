//! The project menu every "pick a project for this issue" control shares
//! (web `projects/_options` + `project-levels`): the issue form's Project
//! chip, and the issue page's sidebar field and `p` popover.
//!
//! The first level is "No project", the issue's home team's projects and
//! "Other teams ›"; drilling in lists the other teams, then one team's
//! projects. A search filters the level as you type; on the first level it
//! matches every team's projects, so another team's is found without
//! drilling in. Completed and cancelled projects aren't offered, except the
//! issue's current one.

use jait_core::models::{Project, ProjectStatus, Team};

/// Where the menu is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ProjectLevel {
    #[default]
    Root,
    Teams,
    /// One other team's projects, by local team id.
    Team(String),
}

/// One row of the menu, for the control to turn into its own row type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// "No project".
    NoProject,
    Project { id: String, label: String },
    /// A row that moves the menu: "Other teams ›", "‹ Back", a team.
    Level { to: ProjectLevel, label: String },
}

/// One pickable project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub team_id: String,
    /// `KEY · Name` for another team's, the name on the home team.
    pub label: String,
}

/// The projects one issue can be put in, and the other teams that own some.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// Pickable projects, the home team's first.
    pub projects: Vec<Entry>,
    /// The issue's team: its projects make the first level.
    pub home_team_id: String,
    /// The other teams with a project in `projects`, by name, as
    /// `(team id, "KEY · Name")`.
    pub other_teams: Vec<(String, String)>,
}

impl Scope {
    /// The open projects of `all` (every synced team's,
    /// `queries::pickable_projects`) for an issue on `home_team_id` whose
    /// project is `current`.
    pub fn new(all: &[Project], teams: &[Team], home_team_id: &str, current: Option<&str>) -> Self {
        let mut projects: Vec<Entry> = all
            .iter()
            .filter(|p| {
                !matches!(p.status, Some(ProjectStatus::Completed | ProjectStatus::Cancelled))
                    || current == Some(p.id.as_str())
            })
            .map(|p| Entry {
                id: p.id.clone(),
                team_id: p.team_id.clone(),
                label: jait_core::display::project_label(p, home_team_id, teams),
            })
            .collect();
        // Home team's first; the query's team/name order is kept.
        projects.sort_by_key(|e| e.team_id != home_team_id);
        let mut other: Vec<&Team> = teams
            .iter()
            .filter(|t| t.id != home_team_id && projects.iter().any(|e| e.team_id == t.id))
            .collect();
        other.sort_by_key(|t| t.name.to_lowercase());
        let other_teams =
            other.into_iter().map(|t| (t.id.clone(), format!("{} \u{b7} {}", t.identifier, t.name))).collect();
        Self { projects, home_team_id: home_team_id.to_string(), other_teams }
    }

    /// `KEY · Name` (or the name, on the home team) of project `id`.
    pub fn label(&self, id: &str) -> Option<&str> {
        self.projects.iter().find(|e| e.id == id).map(|e| e.label.as_str())
    }

    /// The rows at `level`, filtered by `query`, for an issue whose project
    /// is `current`. "New Project" is the control's own, after these.
    pub fn rows(&self, level: &ProjectLevel, query: &str, current: Option<&str>) -> Vec<Row> {
        let query = query.trim().to_lowercase();
        let matches = |label: &str| query.is_empty() || label.to_lowercase().contains(&query);
        let project = |e: &Entry| Row::Project { id: e.id.clone(), label: e.label.clone() };
        let home = |e: &&Entry| e.team_id == self.home_team_id;
        let team_rows = || {
            self.other_teams.iter().filter(|(_, label)| matches(label)).map(|(id, label)| Row::Level {
                to: ProjectLevel::Team(id.clone()),
                label: format!("{label} \u{203a}"),
            })
        };
        let back = |to| Row::Level { to, label: "\u{2039} Back".to_string() };

        if !query.is_empty() {
            return match level {
                ProjectLevel::Root => self.projects.iter().filter(|e| matches(&e.label)).map(project).collect(),
                ProjectLevel::Teams => team_rows().collect(),
                ProjectLevel::Team(team) => self
                    .projects
                    .iter()
                    .filter(|e| e.team_id == *team && matches(&e.label))
                    .map(project)
                    .collect(),
            };
        }
        match level {
            ProjectLevel::Root => {
                let mut rows = vec![Row::NoProject];
                // The current project when it is another team's: pinned here
                // so it can be seen (and unpicked) without drilling in.
                rows.extend(
                    self.projects.iter().filter(|e| !home(e) && current == Some(e.id.as_str())).map(project),
                );
                rows.extend(self.projects.iter().filter(home).map(project));
                if !self.other_teams.is_empty() {
                    rows.push(Row::Level { to: ProjectLevel::Teams, label: "Other teams \u{203a}".to_string() });
                }
                rows
            }
            ProjectLevel::Teams => std::iter::once(back(ProjectLevel::Root)).chain(team_rows()).collect(),
            ProjectLevel::Team(team) => std::iter::once(back(ProjectLevel::Teams))
                .chain(self.projects.iter().filter(|e| e.team_id == *team).map(project))
                .collect(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn project(id: &str, team: &str, status: Option<ProjectStatus>) -> Project {
        Project {
            id: id.into(),
            remote_id: Some(1),
            team_id: team.into(),
            name: id.into(),
            description: None,
            status,
            priority: 0,
            lead_id: None,
            start_date: None,
            due_date: None,
            roadmap_commitment: None,
            velocity_score: 0,
            completed_issues_count: 0,
            total_issues_count: 0,
            progress_percentage: 0,
            behind_schedule: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn team(id: &str, ident: &str, name: &str) -> Team {
        Team {
            id: id.into(),
            name: name.into(),
            identifier: ident.into(),
            remote_id: None,
            archived_at: None,
            role: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// Home team `h` (alpha, beta, done: completed, gone: cancelled), plus
    /// `z` (Zed, ZED: zeta) and `o` (Ops, OPS: ops-board, old: completed).
    pub fn fixture() -> (Vec<Project>, Vec<Team>) {
        let projects = vec![
            project("alpha", "h", Some(ProjectStatus::Started)),
            project("beta", "h", None),
            project("done", "h", Some(ProjectStatus::Completed)),
            project("gone", "h", Some(ProjectStatus::Cancelled)),
            project("ops-board", "o", Some(ProjectStatus::Backlog)),
            project("old", "o", Some(ProjectStatus::Completed)),
            project("zeta", "z", None),
        ];
        let teams = vec![team("h", "HOM", "Home"), team("z", "ZED", "Zed"), team("o", "OPS", "Ops")];
        (projects, teams)
    }

    fn labels(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::NoProject => "No project".to_string(),
                Row::Project { label, .. } | Row::Level { label, .. } => label.clone(),
            })
            .collect()
    }

    #[test]
    fn the_first_level_offers_open_home_projects_then_other_teams() {
        let (ps, ts) = fixture();
        let scope = Scope::new(&ps, &ts, "h", None);
        let rows = scope.rows(&ProjectLevel::Root, "", None);
        assert_eq!(labels(&rows), ["No project", "alpha", "beta", "Other teams \u{203a}"]);
        assert!(matches!(&rows[3], Row::Level { to: ProjectLevel::Teams, .. }));
        // Teams by name, each leading to its open projects.
        assert_eq!(scope.other_teams, [("o".into(), "OPS \u{b7} Ops".into()), ("z".into(), "ZED \u{b7} Zed".into())]);
    }

    #[test]
    fn drilling_in_lists_the_teams_then_one_teams_open_projects() {
        let (ps, ts) = fixture();
        let scope = Scope::new(&ps, &ts, "h", None);
        let rows = scope.rows(&ProjectLevel::Teams, "", None);
        assert_eq!(labels(&rows), ["\u{2039} Back", "OPS \u{b7} Ops \u{203a}", "ZED \u{b7} Zed \u{203a}"]);
        assert!(matches!(&rows[0], Row::Level { to: ProjectLevel::Root, .. }));
        let rows = scope.rows(&ProjectLevel::Team("o".into()), "", None);
        assert_eq!(labels(&rows), ["\u{2039} Back", "OPS \u{b7} ops-board"]);
        assert!(matches!(&rows[1], Row::Project { id, .. } if id == "ops-board"));
    }

    #[test]
    fn a_completed_current_project_stays_and_another_teams_is_pinned_first() {
        let (ps, ts) = fixture();
        let scope = Scope::new(&ps, &ts, "h", Some("done"));
        assert_eq!(labels(&scope.rows(&ProjectLevel::Root, "", Some("done")))[1..4], ["alpha", "beta", "done"]);
        let scope = Scope::new(&ps, &ts, "h", Some("zeta"));
        assert_eq!(labels(&scope.rows(&ProjectLevel::Root, "", Some("zeta")))[..2], ["No project", "ZED \u{b7} zeta"]);
    }

    #[test]
    fn typing_filters_every_teams_projects_from_the_first_level() {
        let (ps, ts) = fixture();
        let scope = Scope::new(&ps, &ts, "h", None);
        let at = |level: ProjectLevel, q: &str| labels(&scope.rows(&level, q, None));
        assert_eq!(at(ProjectLevel::Root, "ZE"), ["ZED \u{b7} zeta"]);
        // The team key matches too, and a miss leaves nothing to pick.
        assert_eq!(at(ProjectLevel::Root, "ops"), ["OPS \u{b7} ops-board"]);
        assert!(at(ProjectLevel::Root, "done").is_empty());
        // Inside a level, only that level's rows.
        assert_eq!(at(ProjectLevel::Teams, "zed"), ["ZED \u{b7} Zed \u{203a}"]);
        assert_eq!(at(ProjectLevel::Team("h".into()), "a"), ["alpha", "beta"]);
    }

    #[test]
    fn no_other_teams_means_no_drill_in() {
        let (ps, ts) = fixture();
        let home: Vec<Project> = ps.into_iter().filter(|p| p.team_id == "h").collect();
        let scope = Scope::new(&home, &ts, "h", None);
        assert_eq!(labels(&scope.rows(&ProjectLevel::Root, "", None)), ["No project", "alpha", "beta"]);
    }
}
