//! The drawer tree (N1, ADR 0016): the desktop sidebar's groups and sections,
//! the teams in each in the user's order, each team's projects, and the
//! Dashboards. Saved views are left out (ADR 0018). Laid out by the same pure
//! function the desktop sidebar uses (`jait_data::sidebar_layout`), so the two
//! agree. Kotlin never re-sorts.

use jait_core::models::Team;
use jait_data::db::{dashboards, queries, sidebar_layout as stored};
use jait_data::sidebar_layout::{sidebar_layout, SectionKind};

use crate::{CoreError, JaitCore};

/// What a drawer section is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DrawerSectionKind {
    /// A user-defined sidebar group (`group_id`, `title` and `collapsed` are set).
    Group,
    /// "Teams you own". Present, possibly empty, when no group holds a team.
    Owned,
    /// "Teams you've joined". Never empty.
    Joined,
    /// Archived teams. Always its own section; the app hides it behind "Show archived".
    Archived,
    /// The server reported no sidebar layout (old server, never pulled): every
    /// live team in one list.
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrawerProject {
    /// Local row id (what `EntityChange.ids` carries for `EntityKind.Project`).
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrawerTeam {
    /// Local row id.
    pub id: String,
    /// Team identifier, e.g. "COR".
    pub key: String,
    pub name: String,
    pub role: Option<String>,
    pub archived: bool,
    /// By name ignoring case.
    pub projects: Vec<DrawerProject>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrawerSection {
    pub kind: DrawerSectionKind,
    /// Rails' group id for `Group`, else null. Key for phone-local collapse state.
    pub group_id: Option<String>,
    /// The group's name, or a ready heading ("Teams you own", "Teams you've joined", "Archived", "Teams").
    pub title: String,
    /// Whether the desktop has the group collapsed (synced). The phone keeps its
    /// own collapse state; use this only as the starting value.
    pub collapsed: bool,
    pub teams: Vec<DrawerTeam>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrawerDashboard {
    /// Local row id.
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrawerTree {
    /// In drawer order: groups, Owned, Joined, then Archived (or All, then Archived).
    pub sections: Vec<DrawerSection>,
    /// In the sidebar's order.
    pub dashboards: Vec<DrawerDashboard>,
}

#[uniffi::export]
impl JaitCore {
    /// The drawer below the fixed entries (Home page, My Issues, Inbox): sidebar
    /// sections, teams, projects and Dashboards. Empty before the first sync.
    /// Synchronous SQLite read: call it off the main thread, and re-run it on a
    /// change event naming `Sidebar`, `Team`, `Project` or `Dashboard`.
    pub fn drawer_tree(&self) -> Result<DrawerTree, CoreError> {
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let teams = queries::all_teams(&conn).map_err(storage)?;
        let layout = stored::load(&conn).map_err(storage)?;

        let mut sections = Vec::new();
        let mut archived: Vec<&Team> = Vec::new();
        for s in sidebar_layout(&teams, layout.as_ref(), true).sections {
            let (kind, group_id, title, collapsed) = match s.kind {
                SectionKind::Group { id, name, collapsed } => {
                    (DrawerSectionKind::Group, Some(id), name, collapsed)
                }
                SectionKind::Owned => (DrawerSectionKind::Owned, None, "Teams you own".into(), false),
                SectionKind::Joined => {
                    (DrawerSectionKind::Joined, None, "Teams you've joined".into(), false)
                }
                SectionKind::Archived => {
                    archived = s.teams;
                    continue;
                }
                // No stored layout: archived teams sit inline; split them out.
                SectionKind::All => {
                    let (gone, live): (Vec<&Team>, Vec<&Team>) =
                        s.teams.into_iter().partition(|t| t.archived_at.is_some());
                    archived = gone;
                    sections.push(self.section(&conn, DrawerSectionKind::All, None, "Teams", false, live)?);
                    continue;
                }
            };
            sections.push(self.section(&conn, kind, group_id, &title, collapsed, s.teams)?);
        }
        if !archived.is_empty() {
            sections.push(self.section(&conn, DrawerSectionKind::Archived, None, "Archived", false, archived)?);
        }

        let dashboards = dashboards::list(&conn)
            .map_err(storage)?
            .into_iter()
            .map(|d| DrawerDashboard { id: d.id, name: d.name })
            .collect();
        Ok(DrawerTree { sections, dashboards })
    }
}

impl JaitCore {
    fn section(
        &self,
        conn: &rusqlite::Connection,
        kind: DrawerSectionKind,
        group_id: Option<String>,
        title: &str,
        collapsed: bool,
        teams: Vec<&Team>,
    ) -> Result<DrawerSection, CoreError> {
        let mut out = Vec::with_capacity(teams.len());
        for t in teams {
            let mut projects = queries::projects_for_team(conn, &t.id)
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            projects.sort_by_cached_key(|p| (p.name.to_lowercase(), p.id.clone()));
            out.push(DrawerTeam {
                id: t.id.clone(),
                key: t.identifier.clone(),
                name: t.name.clone(),
                role: t.role.clone(),
                archived: t.archived_at.is_some(),
                projects: projects.into_iter().map(|p| DrawerProject { id: p.id, name: p.name }).collect(),
            });
        }
        Ok(DrawerSection { kind, group_id, title: title.into(), collapsed, teams: out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, EntityChange, EntityKind};
    use jait_data::fake_rails::FakeRails;
    use serde_json::{json, Value};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    // Failure bound only: every wait returns the moment its event or condition arrives. A full
    // pull is ~45 serial requests, so on an oversubscribed machine 10s was too tight.
    const WAIT: Duration = Duration::from_secs(60);

    struct Recorder(Mutex<Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn me(collapsed: bool) -> Value {
        json!({
            "id": 7, "name": "Fake", "email": "f@example.com",
            "token": {"name": "t", "scopes": ["read", "write"]},
            "sidebar": {
                "groups": [{"id": "g1", "name": "Work", "team_ids": [3, 2], "collapsed": collapsed}],
                "team_order": {"owned": [1], "joined": [4]}
            }
        })
    }

    fn team(id: i64, name: &str, key: &str, role: &str) -> Value {
        json!({"id": id, "name": name, "identifier": key, "role": role})
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/me", me(false));
        // Incoming (name) order differs from the stored order on purpose.
        rails.json(
            "GET",
            "/api/v1/teams",
            json!([
                team(1, "Alpha", "ALP", "owner"),
                team(2, "Beta", "BET", "member"),
                team(3, "Gamma", "GAM", "owner"),
                team(4, "Delta", "DEL", "admin"),
                team(5, "Zeta", "ZET", "member"),
            ]),
        );
        rails.json(
            "GET",
            "/api/v1/dashboards",
            json!([
                {"id": 2, "name": "Second", "position": 1, "updated_at": "2026-01-01T00:00:00Z", "groups": []},
                {"id": 1, "name": "First", "position": 0, "updated_at": "2026-01-01T00:00:00Z", "groups": []},
            ]),
        );
        let project = |id: i64, name: &str| {
            json!({"id": id, "name": name, "description": null, "status": "started", "priority": "no_priority",
                   "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
                   "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
                   "behind_schedule": false, "roadmap_commitment": null, "files": [],
                   "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"})
        };
        rails.json("GET", "/api/v1/teams/3/projects", json!([project(31, "zebra"), project(32, "Apple")]));
        rails.json("GET", "/api/v1/teams/3/projects/31", project(31, "zebra"));
        rails.json("GET", "/api/v1/teams/3/projects/32", project(32, "Apple"));
        // Saved views exist on the server; the drawer must not show them.
        rails.json("GET", "/api/v1/saved_views", json!([{"id": 9, "team_id": 3, "name": "My secret view", "updated_at": "2026-01-01T00:00:00Z"}]));
        rails
    }

    fn core(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-drawer-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        (core, rx)
    }

    /// Run one sync cycle and wait for its events.
    fn sync_once(core: &JaitCore, events: &Receiver<Vec<EntityChange>>) -> Vec<EntityChange> {
        core.stop_sync();
        while events.try_recv().is_ok() {}
        core.start_sync().unwrap();
        let changes = events.recv_timeout(WAIT).expect("a change event");
        core.stop_sync();
        changes
    }

    fn names(s: &DrawerSection) -> Vec<&str> {
        s.teams.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn the_drawer_is_empty_before_any_sync() {
        let rails = rails();
        let (core, _) = core(&rails, "empty");
        let tree = core.drawer_tree().unwrap();
        assert!(tree.sections.is_empty() || tree.sections.iter().all(|s| s.teams.is_empty()));
        assert!(tree.dashboards.is_empty());
    }

    #[test]
    fn groups_and_sections_come_back_in_the_desktop_sidebar_order() {
        let rails = rails();
        let (core, events) = core(&rails, "order");
        sync_once(&core, &events);
        let tree = core.drawer_tree().unwrap();

        let kinds: Vec<_> = tree.sections.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [DrawerSectionKind::Group, DrawerSectionKind::Owned, DrawerSectionKind::Joined]
        );
        let group = &tree.sections[0];
        assert_eq!(group.group_id.as_deref(), Some("g1"));
        assert_eq!(group.title, "Work");
        assert!(!group.collapsed);
        assert_eq!(names(group), ["Gamma", "Beta"]); // stored order, not name order
        assert_eq!(names(&tree.sections[1]), ["Alpha"]);
        // Delta is in the stored joined order, Zeta is not and follows it.
        assert_eq!(names(&tree.sections[2]), ["Delta", "Zeta"]);
        assert_eq!(tree.sections[1].title, "Teams you own");
        assert_eq!(tree.sections[2].title, "Teams you've joined");

        let t = &group.teams[0];
        assert_eq!((t.key.as_str(), t.role.as_deref(), t.archived), ("GAM", Some("owner"), false));
    }

    #[test]
    fn each_team_lists_its_projects_by_name_and_dashboards_follow_the_sidebar_order() {
        let rails = rails();
        let (core, events) = core(&rails, "projects");
        sync_once(&core, &events);
        let tree = core.drawer_tree().unwrap();
        let gamma = &tree.sections[0].teams[0];
        let projects: Vec<_> = gamma.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(projects, ["Apple", "zebra"]);
        assert!(tree.sections[0].teams[1].projects.is_empty());
        let dashboards: Vec<_> = tree.dashboards.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(dashboards, ["First", "Second"]);
    }

    #[test]
    fn archived_teams_come_back_in_their_own_last_section() {
        let rails = rails();
        let (core, events) = core(&rails, "archived");
        sync_once(&core, &events);
        // Rails stops returning teams (an empty list): the next pull archives them locally.
        rails.json("GET", "/api/v1/teams", json!([]));
        sync_once(&core, &events);

        let tree = core.drawer_tree().unwrap();
        let last = tree.sections.last().unwrap();
        assert_eq!(last.kind, DrawerSectionKind::Archived);
        assert_eq!(last.title, "Archived");
        assert!(!last.teams.is_empty() && last.teams.iter().all(|t| t.archived));
        for s in &tree.sections[..tree.sections.len() - 1] {
            assert!(s.teams.iter().all(|t| !t.archived));
        }
    }

    #[test]
    fn with_no_server_layout_live_teams_are_one_list_and_archived_ones_their_own() {
        let rails = rails();
        // An old server: /me has no sidebar.
        rails.json(
            "GET",
            "/api/v1/me",
            json!({"id": 7, "name": "F", "email": "f@e.com", "token": {"name": "t", "scopes": ["read","write"]}}),
        );
        let (core, events) = core(&rails, "nolayout");
        sync_once(&core, &events);
        core.storage()
            .open()
            .unwrap()
            .execute("UPDATE teams SET archived_at = '2026-01-01T00:00:00Z' WHERE identifier = 'ZET'", [])
            .unwrap();
        let tree = core.drawer_tree().unwrap();
        assert_eq!(tree.sections.len(), 2);
        assert_eq!(tree.sections[0].kind, DrawerSectionKind::All);
        assert_eq!(names(&tree.sections[0]), ["Alpha", "Beta", "Delta", "Gamma"]);
        assert_eq!(tree.sections[1].kind, DrawerSectionKind::Archived);
        assert_eq!(names(&tree.sections[1]), ["Zeta"]);
    }

    #[test]
    fn saved_views_never_appear() {
        let rails = rails();
        let (core, events) = core(&rails, "views");
        sync_once(&core, &events);
        let tree = core.drawer_tree().unwrap();
        assert!(!format!("{tree:?}").contains("secret"));
    }

    #[test]
    fn a_sidebar_group_change_on_the_next_pull_fires_a_change_event() {
        let rails = rails();
        let (core, events) = core(&rails, "event");
        let first = sync_once(&core, &events);
        assert!(first.iter().any(|c| c.kind == EntityKind::Sidebar), "first pull reports the sidebar");

        // Nothing changed upstream: no Sidebar event.
        let quiet = sync_once(&core, &events);
        assert!(quiet.iter().all(|c| c.kind != EntityKind::Sidebar), "{quiet:?}");

        // A group is collapsed on desktop.
        rails.json("GET", "/api/v1/me", me(true));
        let changed = sync_once(&core, &events);
        let sidebar = changed.iter().find(|c| c.kind == EntityKind::Sidebar).expect("a Sidebar change");
        assert_eq!(sidebar.ids, ["g1"]);
        assert!(core.drawer_tree().unwrap().sections[0].collapsed);
    }
}
