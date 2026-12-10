//! Editing a Dashboard (JRAN-108, ADR 0021): create, edit, reorder and delete a
//! Dashboard group, set its Sources, rename the Dashboard, and the option query
//! behind the Source picker. Every command is desktop's own write
//! (`jait_data::db::dashboards`), so it lands in the shared sync queue and
//! Rails receives the same pushes. Each announces `EntityKind::Dashboard` with
//! the Dashboard's local id; the `dashboard` query is current at once.

use jait_core::dashboard::SourceType;
use jait_data::db::dashboards::{self as d, GroupDraft, GroupError, MoveDirection};
use rusqlite::{params, Connection, OptionalExtension};

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DashboardSourceKind {
    Team,
    Project,
    Label,
}

impl DashboardSourceKind {
    fn ty(self) -> SourceType {
        match self {
            Self::Team => SourceType::Team,
            Self::Project => SourceType::Project,
            Self::Label => SourceType::Label,
        }
    }
    fn table(self) -> &'static str {
        match self {
            Self::Team => "teams",
            Self::Project => "projects",
            Self::Label => "labels",
        }
    }
}

/// A Source as the Edit group page shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardSource {
    pub kind: DashboardSourceKind,
    /// Local id of the team, project or label.
    pub id: String,
    pub name: String,
    /// All (true) or Mine (false). Always false for a label, which has no switch.
    pub include_all: bool,
    /// The record is gone locally (deleted, or not synced here): shown as unavailable.
    pub missing: bool,
}

/// What the Source picker offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardSourceOption {
    pub kind: DashboardSourceKind,
    pub id: String,
    pub name: String,
    /// The owning team's name for a project or label; null for a team.
    pub team: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardGroupDetail {
    pub id: String,
    pub dashboard_id: String,
    pub name: String,
    pub description: String,
    /// "#rrggbb".
    pub color: String,
    pub sources: Vec<DashboardSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardSourceInput {
    pub kind: DashboardSourceKind,
    pub id: String,
    pub include_all: bool,
}

/// What the Edit group page saves.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DashboardGroupInput {
    pub name: String,
    pub description: String,
    pub color: String,
    pub sources: Vec<DashboardSourceInput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DashboardGroupMove {
    Up,
    Down,
}

/// What a Dashboard command did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DashboardEditOutcome {
    /// Written locally and queued. `id` is the group written (or created); the
    /// Dashboard's for a rename. A move at an edge writes nothing and is `Done` too.
    Done { id: String },
    /// Not written. `reason` is ready to show.
    Refused { reason: String },
}

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

fn refused(reason: &str) -> DashboardEditOutcome {
    DashboardEditOutcome::Refused { reason: reason.into() }
}

fn remote_of(conn: &Connection, kind: DashboardSourceKind, id: &str) -> rusqlite::Result<Option<i64>> {
    let sql = format!("SELECT remote_id FROM {} WHERE id = ?1", kind.table());
    Ok(conn.query_row(&sql, params![id], |r| r.get::<_, Option<i64>>(0)).optional()?.flatten())
}

/// The draft, or the reason a Source can't be used (not synced yet, unknown).
fn draft(conn: &Connection, input: &DashboardGroupInput) -> Result<Result<GroupDraft, String>, CoreError> {
    let mut d = GroupDraft {
        name: input.name.clone(),
        description: input.description.clone(),
        color: input.color.clone(),
        sources: Vec::new(),
    };
    for s in &input.sources {
        let Some(remote) = remote_of(conn, s.kind, &s.id).map_err(storage)? else {
            return Ok(Err("That source isn't available yet".into()));
        };
        if !d.is_selected(s.kind.ty(), remote) {
            d.toggle_source(s.kind.ty(), remote);
        }
        d.set_include_all(s.kind.ty(), remote, s.include_all);
    }
    Ok(Ok(d))
}

fn group_refusal(e: GroupError) -> Result<DashboardEditOutcome, CoreError> {
    match e {
        GroupError::Name(n) => Ok(refused(n.message())),
        GroupError::NoDashboard => Ok(refused("That Dashboard no longer exists")),
        GroupError::NoGroup => Ok(refused("That group no longer exists")),
        GroupError::Db(e) => Err(storage(e)),
    }
}

fn changed(dashboard_id: &str) -> Vec<EntityChange> {
    vec![EntityChange { kind: EntityKind::Dashboard, ids: vec![dashboard_id.to_string()] }]
}

fn source_view(conn: &Connection, s: &jait_core::dashboard::GroupSource) -> rusqlite::Result<DashboardSource> {
    let kind = match s.source_type {
        SourceType::Team => DashboardSourceKind::Team,
        SourceType::Project => DashboardSourceKind::Project,
        SourceType::Label => DashboardSourceKind::Label,
    };
    let sql = format!("SELECT id, name FROM {} WHERE remote_id = ?1 ORDER BY id LIMIT 1", kind.table());
    let found: Option<(String, String)> =
        conn.query_row(&sql, params![s.remote_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(match found {
        Some((id, name)) => DashboardSource {
            kind,
            id,
            name,
            include_all: s.include_all && kind != DashboardSourceKind::Label,
            missing: false,
        },
        None => DashboardSource {
            kind,
            id: String::new(),
            name: String::new(),
            include_all: s.include_all && kind != DashboardSourceKind::Label,
            missing: true,
        },
    })
}

#[uniffi::export]
impl JaitCore {
    /// A group as the Edit group page opens it, sources in stored order. Null if
    /// the group is gone. Synchronous blocking read: call off the main thread.
    pub fn dashboard_group(&self, group_id: String) -> Result<Option<DashboardGroupDetail>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(g) = d::get_group(&conn, &group_id).map_err(storage)? else { return Ok(None) };
        let sources = d::sources_for(&conn, &g.id)
            .map_err(storage)?
            .iter()
            .map(|s| source_view(&conn, s))
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        Ok(Some(DashboardGroupDetail {
            id: g.id,
            dashboard_id: g.dashboard_id,
            name: g.name,
            description: g.description,
            color: g.color,
            sources,
        }))
    }

    /// Everything the Source picker can add: active teams, then projects, then
    /// labels, each by name (projects and labels name their team). Records not
    /// yet on the server are left out, as a Source points at a server record.
    pub fn dashboard_source_options(&self) -> Result<Vec<DashboardSourceOption>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let mut out = Vec::new();
        let mut run = |kind: DashboardSourceKind, sql: &str| -> rusqlite::Result<()> {
            let mut st = conn.prepare(sql)?;
            let rows = st.query_map([], |r| {
                Ok(DashboardSourceOption { kind, id: r.get(0)?, name: r.get(1)?, team: r.get(2)? })
            })?;
            for r in rows {
                out.push(r?);
            }
            Ok(())
        };
        run(
            DashboardSourceKind::Team,
            "SELECT id, name, NULL FROM teams WHERE remote_id IS NOT NULL AND archived_at IS NULL
             ORDER BY name COLLATE NOCASE",
        )
        .map_err(storage)?;
        run(
            DashboardSourceKind::Project,
            "SELECT p.id, p.name, t.name FROM projects p JOIN teams t ON t.id = p.team_id
             WHERE p.remote_id IS NOT NULL AND t.archived_at IS NULL
             ORDER BY p.name COLLATE NOCASE, t.name COLLATE NOCASE",
        )
        .map_err(storage)?;
        run(
            DashboardSourceKind::Label,
            "SELECT l.id, l.name, t.name FROM labels l JOIN teams t ON t.id = l.team_id
             WHERE l.remote_id IS NOT NULL AND t.archived_at IS NULL
             ORDER BY l.name COLLATE NOCASE, t.name COLLATE NOCASE",
        )
        .map_err(storage)?;
        Ok(out)
    }

    /// The color swatches the Edit group page offers ("#rrggbb"), as desktop's.
    pub fn dashboard_group_colors(&self) -> Vec<String> {
        d::GROUP_SWATCHES.iter().map(|s| s.to_string()).collect()
    }

    /// Add a group, last, to a Dashboard with its Sources.
    pub fn create_dashboard_group(
        &self,
        dashboard_id: String,
        group: DashboardGroupInput,
    ) -> Result<DashboardEditOutcome, CoreError> {
        let mut out = refused("");
        self.local_command(|conn| {
            let draft = match draft(conn, &group)? {
                Ok(d) => d,
                Err(reason) => {
                    out = refused(&reason);
                    return Ok(None);
                }
            };
            match d::create_group_local(conn, &dashboard_id, &draft) {
                Ok(g) => {
                    out = DashboardEditOutcome::Done { id: g.id };
                    Ok(Some(changed(&dashboard_id)))
                }
                Err(e) => {
                    out = group_refusal(e)?;
                    Ok(None)
                }
            }
        })?;
        Ok(out)
    }

    /// Save a group's name, description, color and Sources (replacing the old ones).
    pub fn update_dashboard_group(
        &self,
        group_id: String,
        group: DashboardGroupInput,
    ) -> Result<DashboardEditOutcome, CoreError> {
        let mut out = refused("");
        self.local_command(|conn| {
            let draft = match draft(conn, &group)? {
                Ok(d) => d,
                Err(reason) => {
                    out = refused(&reason);
                    return Ok(None);
                }
            };
            match d::update_group_local(conn, &group_id, &draft) {
                Ok(g) => {
                    out = DashboardEditOutcome::Done { id: g.id };
                    Ok(Some(changed(&g.dashboard_id)))
                }
                Err(e) => {
                    out = group_refusal(e)?;
                    Ok(None)
                }
            }
        })?;
        Ok(out)
    }

    /// Move a group one place. At an edge nothing is written or announced.
    pub fn move_dashboard_group(
        &self,
        group_id: String,
        direction: DashboardGroupMove,
    ) -> Result<DashboardEditOutcome, CoreError> {
        let mut out = refused("That group no longer exists");
        self.local_command(|conn| {
            let Some(g) = d::get_group(conn, &group_id).map_err(storage)? else { return Ok(None) };
            out = DashboardEditOutcome::Done { id: group_id.clone() };
            let dir = match direction {
                DashboardGroupMove::Up => MoveDirection::Up,
                DashboardGroupMove::Down => MoveDirection::Down,
            };
            let moved = d::move_group(conn, &group_id, dir).map_err(storage)?;
            Ok(moved.then(|| changed(&g.dashboard_id)))
        })?;
        Ok(out)
    }

    /// Delete a group. Nothing is sent for a group the server never saw.
    pub fn delete_dashboard_group(&self, group_id: String) -> Result<DashboardEditOutcome, CoreError> {
        let mut out = refused("That group no longer exists");
        self.local_command(|conn| {
            let Some(g) = d::get_group(conn, &group_id).map_err(storage)? else { return Ok(None) };
            d::delete_group(conn, &group_id).map_err(storage)?;
            out = DashboardEditOutcome::Done { id: group_id.clone() };
            Ok(Some(changed(&g.dashboard_id)))
        })?;
        Ok(out)
    }

    /// Rename a Dashboard (its description stays). The name is trimmed and must
    /// be 1 to 80 characters, as Rails requires.
    pub fn rename_dashboard(&self, dashboard_id: String, name: String) -> Result<DashboardEditOutcome, CoreError> {
        let mut out = refused("That Dashboard no longer exists");
        self.local_command(|conn| {
            let Some(cur) = d::get(conn, &dashboard_id).map_err(storage)? else { return Ok(None) };
            match d::update_local(conn, &dashboard_id, &name, &cur.description) {
                Ok(_) => {
                    out = DashboardEditOutcome::Done { id: dashboard_id.clone() };
                    Ok(Some(changed(&dashboard_id)))
                }
                Err(d::CreateError::Name(n)) => {
                    out = refused(n.message());
                    Ok(None)
                }
                Err(d::CreateError::Db(e)) => Err(storage(e)),
            }
        })?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::{DashboardFilter, DashboardSort};
    use crate::ChangeListener;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn group_json(id: i64, name: &str, pos: i64, team_ids: &[i64]) -> serde_json::Value {
        json!({"id": id, "name": name, "description": "", "color": "#3b82f6", "position": pos,
            "team_ids": team_ids, "project_ids": [], "label_ids": [], "all_team_ids": [], "all_project_ids": []})
    }

    fn project(id: i64, name: &str) -> serde_json::Value {
        json!({"id": id, "name": name, "description": null, "status": "started", "priority": "no_priority",
               "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
               "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
               "behind_schedule": false, "roadmap_commitment": null,
               "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"})
    }

    /// Team Core (5) with project Launch (31) and label bug (81); team Ops (6)
    /// with project Ops-only (33). Dashboard 1 "Home" holds groups One (1) and Two (2).
    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 6, "name": "Ops", "identifier": "OPS", "role": "owner"}]));
        for t in [5, 6] {
            rails.json("GET", &format!("/api/v1/teams/{t}/lanes"), json!([
                {"id": 10 + t, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"}]));
            rails.json("GET", &format!("/api/v1/teams/{t}/members"), json!([]));
            rails.json("GET", &format!("/api/v1/teams/{t}/issues"), json!([]));
        }
        rails.json("GET", "/api/v1/teams/5/labels", json!([{"id": 81, "name": "bug", "color": "#EF4444"}]));
        rails.json("GET", "/api/v1/teams/5/projects", json!([project(31, "Launch")]));
        rails.json("GET", "/api/v1/teams/5/projects/31", project(31, "Launch"));
        rails.json("GET", "/api/v1/teams/6/projects", json!([project(33, "Ops-only")]));
        rails.json("GET", "/api/v1/teams/6/projects/33", project(33, "Ops-only"));
        rails.json("GET", "/api/v1/dashboards", json!([{
            "id": 1, "name": "Home", "description": "mine", "position": 0, "updated_at": "2026-01-01T00:00:00Z",
            "groups": [group_json(1, "One", 0, &[5]), group_json(2, "Two", 1, &[])],
        }]));
        rails.on("POST", "/api/v1/dashboards/1/groups", |_| {
            Reply { status: 201, body: group_json(9, "Three", 2, &[5]) }
        });
        rails.on("PATCH", "/api/v1/dashboards/1/groups/1", |_| Reply::ok(group_json(1, "Uno", 0, &[5])));
        rails.json("PATCH", "/api/v1/dashboards/1/groups/reorder", json!([group_json(2, "Two", 0, &[]), group_json(1, "One", 1, &[5])]));
        rails.json("DELETE", "/api/v1/dashboards/1/groups/1", json!({}));
        rails.json("PATCH", "/api/v1/dashboards/1", json!({"id": 1, "name": "Work", "description": "mine", "position": 0,
            "updated_at": "2026-01-02T00:00:00Z", "groups": []}));
        rails
    }

    /// A core that has finished its first sync cycle (the listener is installed
    /// first and the cycle's Dashboard event awaited before `stop_sync`), the
    /// Dashboard's local id, and the event receiver (drained).
    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-dashedit-{tag}-{}", std::process::id()));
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
        core.start_sync().unwrap();
        loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == EntityKind::Dashboard) {
                break;
            }
        }
        core.stop_sync();
        while rx.try_recv().is_ok() {}
        let id = d::list(&core.storage().open().unwrap()).unwrap()[0].id.clone();
        (core, rx, id)
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    /// Run the sync cycle that pushes the queue; return once Rails has it all.
    fn push(core: &JaitCore) {
        core.start_sync().unwrap();
        let end = Instant::now() + Duration::from_secs(60);
        while queue_len(core) != 0 {
            assert!(Instant::now() < end, "queue never drained");
            std::thread::sleep(Duration::from_millis(25));
        }
        core.stop_sync();
    }

    fn group_names(core: &JaitCore, id: &str) -> Vec<String> {
        let opts = core.default_dashboard_options();
        let s = core.dashboard(id.to_string(), crate::DashboardOptions { filter: DashboardFilter::AllOpen, sort: DashboardSort::DueDate, ..opts }).unwrap().unwrap();
        s.groups.into_iter().map(|g| g.name).collect()
    }

    fn local_id(core: &JaitCore, table: &str, remote: i64) -> String {
        core.storage().open().unwrap()
            .query_row(&format!("SELECT id FROM {table} WHERE remote_id = ?1"), [remote], |r| r.get(0)).unwrap()
    }

    fn group_id(core: &JaitCore, dash: &str, name: &str) -> String {
        d::groups_for(&core.storage().open().unwrap(), dash).unwrap().into_iter().find(|g| g.name == name).unwrap().id
    }

    fn input(name: &str, sources: Vec<DashboardSourceInput>) -> DashboardGroupInput {
        DashboardGroupInput { name: name.into(), description: "d".into(), color: "#ec4899".into(), sources }
    }

    fn event_for(rx: &Receiver<Vec<EntityChange>>, dash: &str) {
        let c = rx.recv_timeout(Duration::from_secs(60)).expect("a change event");
        assert_eq!(c, vec![EntityChange { kind: EntityKind::Dashboard, ids: vec![dash.to_string()] }]);
    }

    #[test]
    fn source_options_list_teams_projects_and_labels_with_their_team() {
        let (core, _e, _) = synced(&rails(), "options");
        let o = core.dashboard_source_options().unwrap();
        let view = |k| o.iter().filter(|x| x.kind == k).map(|x| (x.name.as_str(), x.team.as_deref())).collect::<Vec<_>>();
        assert_eq!(view(DashboardSourceKind::Team), [("Core", None), ("Ops", None)]);
        assert_eq!(view(DashboardSourceKind::Project), [("Launch", Some("Core")), ("Ops-only", Some("Ops"))]);
        assert_eq!(view(DashboardSourceKind::Label), [("bug", Some("Core"))]);
        assert_eq!(core.dashboard_group_colors().len(), 9);
    }

    #[test]
    fn creating_a_group_shows_last_at_once_and_pushes_what_desktop_pushes() {
        let rails = rails();
        let (core, events, dash) = synced(&rails, "create");
        let team = local_id(&core, "teams", 5);
        let proj = local_id(&core, "projects", 31);
        let label = local_id(&core, "labels", 81);
        let out = core.create_dashboard_group(dash.clone(), input("Three", vec![
            DashboardSourceInput { kind: DashboardSourceKind::Team, id: team.clone(), include_all: true },
            DashboardSourceInput { kind: DashboardSourceKind::Project, id: proj.clone(), include_all: false },
            DashboardSourceInput { kind: DashboardSourceKind::Label, id: label.clone(), include_all: true },
        ])).unwrap();
        let DashboardEditOutcome::Done { id: gid } = out else { panic!("{out:?}") };
        event_for(&events, &dash);
        assert_eq!(group_names(&core, &dash), ["One", "Two", "Three"]);
        let detail = core.dashboard_group(gid).unwrap().unwrap();
        assert_eq!((detail.name.as_str(), detail.color.as_str()), ("Three", "#ec4899"));
        let by_kind = |k| detail.sources.iter().find(|s| s.kind == k).unwrap().clone();
        assert!(by_kind(DashboardSourceKind::Team).include_all);
        assert_eq!(by_kind(DashboardSourceKind::Project).id, proj);
        assert!(!by_kind(DashboardSourceKind::Project).include_all);
        assert!(!by_kind(DashboardSourceKind::Label).include_all, "labels have no All switch");
        assert_eq!(by_kind(DashboardSourceKind::Label).name, "bug");
        assert_eq!(queue_len(&core), 1);
        assert!(rails.requests_to("POST", "/api/v1/dashboards/1/groups").is_empty());

        push(&core);
        let sent = rails.requests_to("POST", "/api/v1/dashboards/1/groups");
        assert_eq!(sent.len(), 1);
        let g = sent[0].body.clone().unwrap()["dashboard_group"].clone();
        assert_eq!(g["name"], "Three");
        assert_eq!(g["team_ids"], json!([5]));
        assert_eq!(g["all_team_ids"], json!([5]));
        assert_eq!(g["project_ids"], json!([31]));
        assert_eq!(g["label_ids"], json!([81]));
    }

    #[test]
    fn editing_a_group_replaces_its_fields_and_sources_and_pushes_a_patch() {
        let rails = rails();
        let (core, events, dash) = synced(&rails, "update");
        let gid = group_id(&core, &dash, "One");
        let ops = local_id(&core, "teams", 6);
        let out = core.update_dashboard_group(gid.clone(), input("Uno", vec![
            DashboardSourceInput { kind: DashboardSourceKind::Team, id: ops, include_all: false },
        ])).unwrap();
        assert_eq!(out, DashboardEditOutcome::Done { id: gid.clone() });
        event_for(&events, &dash);
        assert_eq!(group_names(&core, &dash), ["Uno", "Two"]);
        let detail = core.dashboard_group(gid).unwrap().unwrap();
        assert_eq!(detail.sources.len(), 1);
        assert_eq!(detail.sources[0].name, "Ops");

        push(&core);
        let sent = rails.requests_to("PATCH", "/api/v1/dashboards/1/groups/1");
        assert_eq!(sent.len(), 1);
        let g = sent[0].body.clone().unwrap()["dashboard_group"].clone();
        assert_eq!((g["name"].clone(), g["team_ids"].clone()), (json!("Uno"), json!([6])));
    }

    #[test]
    fn moving_a_group_reorders_at_once_and_pushes_the_new_order() {
        let rails = rails();
        let (core, events, dash) = synced(&rails, "move");
        let one = group_id(&core, &dash, "One");
        let out = core.move_dashboard_group(one.clone(), DashboardGroupMove::Down).unwrap();
        assert_eq!(out, DashboardEditOutcome::Done { id: one.clone() });
        event_for(&events, &dash);
        assert_eq!(group_names(&core, &dash), ["Two", "One"]);
        // At the edge nothing is written or announced.
        core.move_dashboard_group(one, DashboardGroupMove::Down).unwrap();
        assert!(events.try_recv().is_err());
        assert_eq!(queue_len(&core), 1);

        push(&core);
        let sent = rails.requests_to("PATCH", "/api/v1/dashboards/1/groups/reorder");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body.clone().unwrap()["ids"], json!([2, 1]));
    }

    #[test]
    fn deleting_a_group_removes_it_at_once_and_pushes_a_delete() {
        let rails = rails();
        let (core, events, dash) = synced(&rails, "delete");
        let one = group_id(&core, &dash, "One");
        let out = core.delete_dashboard_group(one.clone()).unwrap();
        assert_eq!(out, DashboardEditOutcome::Done { id: one.clone() });
        event_for(&events, &dash);
        assert_eq!(group_names(&core, &dash), ["Two"]);
        assert!(core.dashboard_group(one).unwrap().is_none());

        push(&core);
        assert_eq!(rails.requests_to("DELETE", "/api/v1/dashboards/1/groups/1").len(), 1);
    }

    #[test]
    fn a_group_never_pushed_is_deleted_without_telling_rails() {
        let rails = rails();
        let (core, _e, dash) = synced(&rails, "never-pushed");
        let DashboardEditOutcome::Done { id } = core.create_dashboard_group(dash.clone(), input("Temp", vec![])).unwrap() else {
            panic!()
        };
        core.delete_dashboard_group(id).unwrap();
        assert_eq!(group_names(&core, &dash), ["One", "Two"]);
        assert_eq!(queue_len(&core), 0);
    }

    #[test]
    fn renaming_the_dashboard_shows_at_once_keeps_the_description_and_pushes_a_patch() {
        let rails = rails();
        let (core, events, dash) = synced(&rails, "rename");
        let out = core.rename_dashboard(dash.clone(), "  Work  ".into()).unwrap();
        assert_eq!(out, DashboardEditOutcome::Done { id: dash.clone() });
        event_for(&events, &dash);
        let s = core.dashboard(dash.clone(), core.default_dashboard_options()).unwrap().unwrap();
        assert_eq!(s.name, "Work");

        push(&core);
        let sent = rails.requests_to("PATCH", "/api/v1/dashboards/1");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body.clone().unwrap(), json!({"dashboard": {"name": "Work", "description": "mine"}}));
    }

    #[test]
    fn refusals_write_queue_and_announce_nothing() {
        let (core, events, dash) = synced(&rails(), "refuse");
        let one = group_id(&core, &dash, "One");
        let refusal = |o: DashboardEditOutcome| match o {
            DashboardEditOutcome::Refused { reason } => reason,
            other => panic!("{other:?}"),
        };
        assert_eq!(refusal(core.rename_dashboard(dash.clone(), "   ".into()).unwrap()), "Name can't be blank");
        assert_eq!(
            refusal(core.rename_dashboard(dash.clone(), "x".repeat(81)).unwrap()),
            "Name must be 80 characters or fewer"
        );
        assert!(!refusal(core.create_dashboard_group(dash.clone(), input("", vec![])).unwrap()).is_empty());
        assert!(!refusal(core.update_dashboard_group(one.clone(), input(" ", vec![])).unwrap()).is_empty());
        let bad = vec![DashboardSourceInput { kind: DashboardSourceKind::Team, id: "nope".into(), include_all: false }];
        assert!(!refusal(core.create_dashboard_group(dash.clone(), input("X", bad)).unwrap()).is_empty());
        assert!(!refusal(core.create_dashboard_group("nope".into(), input("X", vec![])).unwrap()).is_empty());
        assert!(!refusal(core.rename_dashboard("nope".into(), "X".into()).unwrap()).is_empty());
        assert!(!refusal(core.delete_dashboard_group("nope".into()).unwrap()).is_empty());
        assert!(!refusal(core.move_dashboard_group("nope".into(), DashboardGroupMove::Up).unwrap()).is_empty());
        assert_eq!(queue_len(&core), 0);
        assert!(events.try_recv().is_err());
        assert_eq!(group_names(&core, &dash), ["One", "Two"]);
    }
}
