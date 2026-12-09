//! The Home page (JRAN-111, ADR 0021): what the user's Home page is, resolved
//! against the local mirror, and the commands that set it. The Home page is
//! shared with the web: setting it queues the same `PUT /me/home_page` desktop
//! pushes, and a change made elsewhere arrives with the next `/me` read.

use jait_data::db::{dashboards, home_page, queries, saved_views};

use crate::changes::{EntityChange, EntityKind};
use crate::{CoreError, JaitCore};

/// What the first Tab's root shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum HomePage {
    /// A Dashboard (`DrawerDashboard.id`).
    Dashboard { id: String, name: String },
    /// A team's board (`DrawerTeam.id`). Also what a user with no usable Home
    /// page gets: their first non-archived team.
    Team { id: String, name: String },
    /// A Saved view, which the phone can't open yet (ADR 0018): show its
    /// team's board, with a notice naming `view_name`.
    SavedView { view_id: String, view_name: String, team_id: String, team_name: String },
    /// No Home page and no team to fall back to (before the first sync).
    None,
}

fn storage(e: rusqlite::Error) -> CoreError {
    CoreError::Storage(e.to_string())
}

#[uniffi::export]
impl JaitCore {
    /// The user's Home page. A Home page that points at something no longer
    /// mirrored (deleted, or not synced yet) falls back to the first
    /// non-archived team, as desktop's launch does.
    ///
    /// Synchronous SQLite read: call off the main thread. Re-run it on a
    /// change event naming `EntityKind.Home` (also fired when the web changes
    /// it), or `Team` / `Dashboard` (the target may have gone).
    pub fn home_page(&self) -> Result<HomePage, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let home = home_page::get(&conn).map_err(storage)?;
        let teams = queries::all_teams(&conn).map_err(storage)?;
        let views = saved_views::grouped_by_team(&conn).map_err(storage)?;
        let dash = dashboards::list(&conn).map_err(storage)?;
        let team_named = |id: &str| teams.iter().find(|t| t.id == id).map(|t| t.name.clone()).unwrap_or_default();
        Ok(match home_page::launch_target(home.as_ref(), &teams, &views, &dash) {
            home_page::LaunchTarget::Team(id) => HomePage::Team { name: team_named(&id), id },
            home_page::LaunchTarget::Dashboard(id) => {
                let name = dash.iter().find(|d| d.id == id).map(|d| d.name.clone()).unwrap_or_default();
                HomePage::Dashboard { id, name }
            }
            home_page::LaunchTarget::View { view_id, team_id } => {
                let view_name = views.values().flatten().find(|v| v.id == view_id).map(|v| v.name.clone()).unwrap_or_default();
                HomePage::SavedView { view_id, view_name, team_name: team_named(&team_id), team_id }
            }
            home_page::LaunchTarget::Default => match teams.iter().find(|t| t.archived_at.is_none()) {
                Some(t) => HomePage::Team { id: t.id.clone(), name: t.name.clone() },
                None => HomePage::None,
            },
        })
    }

    /// Make a Dashboard (`DrawerDashboard.id`) the Home page, for every app.
    /// Applies locally at once and queues the push; works offline. Unknown id:
    /// `CoreException.Storage`, nothing written.
    pub fn set_home_page_dashboard(&self, dashboard_id: String) -> Result<(), CoreError> {
        self.local_command(|conn| {
            let d = dashboards::get(conn, &dashboard_id)
                .map_err(storage)?
                .ok_or_else(|| CoreError::Storage(format!("no dashboard {dashboard_id}")))?;
            home_page::set_dashboard_local(conn, &d.id, d.remote_id).map_err(storage)?;
            Ok(Some(home_changed()))
        })
    }

    /// Make a team's board (`DrawerTeam.id`) the Home page, for every app.
    /// Applies locally at once and queues the push; works offline. Unknown or
    /// not-yet-pushed team: `CoreException.Storage`, nothing written.
    pub fn set_home_page_team(&self, team_id: String) -> Result<(), CoreError> {
        self.local_command(|conn| {
            let remote = queries::all_teams(conn)
                .map_err(storage)?
                .into_iter()
                .find(|t| t.id == team_id)
                .and_then(|t| t.remote_id)
                .ok_or_else(|| CoreError::Storage(format!("no team {team_id}")))?;
            home_page::set_local(conn, "team", remote).map_err(storage)?;
            Ok(Some(home_changed()))
        })
    }
}

fn home_changed() -> Vec<EntityChange> {
    vec![EntityChange { kind: EntityKind::Home, ids: vec!["home".into()] }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeListener;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::{json, Value};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const PUT: &str = "/api/v1/me/home_page";

    struct Recorder(Mutex<Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, c: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(c);
        }
    }

    /// Teams Core (5) and Ops (6), Dashboard 1 "Mine", Saved view 41 "Bugs" on
    /// Ops. `home` is what `/me` reports.
    fn rails(home: Option<Value>) -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/me", json!({
            "id": 7, "name": "Fake", "email": "f@example.com",
            "token": {"name": "t", "scopes": ["read", "write"]},
            "home_page": home,
        }));
        rails.json("GET", "/api/v1/teams", json!([
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 6, "name": "Ops", "identifier": "OPS", "role": "member"},
        ]));
        for t in [5, 6] {
            rails.json("GET", &format!("/api/v1/teams/{t}/lanes"), json!([]));
            rails.json("GET", &format!("/api/v1/teams/{t}/members"), json!([]));
            rails.json("GET", &format!("/api/v1/teams/{t}/labels"), json!([]));
            rails.json("GET", &format!("/api/v1/teams/{t}/issues"), json!([]));
        }
        rails.json("GET", "/api/v1/dashboards", json!([{
            "id": 1, "name": "Mine", "position": 0, "updated_at": "2026-01-01T00:00:00Z", "groups": [],
        }]));
        rails.json("GET", "/api/v1/saved_views", json!([{
            "id": 41, "team_id": 6, "name": "Bugs", "query": {}, "position": 0,
            "updated_at": "2026-01-01T00:00:00Z",
        }]));
        rails.on("PUT", PUT, |_| Reply::ok(json!({})));
        rails
    }

    /// A core that has finished its first sync cycle, with the cycle's changes
    /// and the listener's receiver.
    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Vec<EntityChange>, Receiver<Vec<EntityChange>>) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-home-{tag}-{}", std::process::id()));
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
        // A cycle reports its changes once, when it is finished: wait for that
        // event before stopping, or stop_sync aborts the cycle and loses it.
        let first = loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == EntityKind::Team) {
                break changes;
            }
        };
        core.stop_sync();
        (core, first, rx)
    }

    fn id_of(core: &JaitCore, table: &str, remote: i64) -> String {
        let conn = core.storage().open().unwrap();
        conn.query_row(&format!("SELECT id FROM {table} WHERE remote_id = ?1"), [remote], |r| r.get(0)).unwrap()
    }

    fn push(core: &JaitCore) {
        let client = core.client().unwrap().unwrap();
        let report = core
            .runtime()
            .block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, core.storage()));
        assert_eq!(report.push.failed, 0, "{report:?}");
    }

    #[test]
    fn no_home_page_falls_back_to_the_first_team() {
        let (core, _, _) = synced(&rails(None), "none");
        assert_eq!(core.home_page().unwrap(), HomePage::Team { id: id_of(&core, "teams", 5), name: "Core".into() });
    }

    #[test]
    fn a_team_home_page_resolves_to_its_board() {
        let (core, first, _) = synced(&rails(Some(json!({"kind": "team", "id": 6}))), "team");
        assert_eq!(core.home_page().unwrap(), HomePage::Team { id: id_of(&core, "teams", 6), name: "Ops".into() });
        assert!(first.iter().any(|c| c.kind == EntityKind::Home), "{first:?}");
    }

    #[test]
    fn a_dashboard_home_page_resolves_to_the_dashboard() {
        let (core, _, _) = synced(&rails(Some(json!({"kind": "dashboard", "id": 1}))), "dash");
        assert_eq!(
            core.home_page().unwrap(),
            HomePage::Dashboard { id: id_of(&core, "dashboards", 1), name: "Mine".into() }
        );
    }

    #[test]
    fn a_saved_view_home_page_resolves_to_its_team_with_the_view_name() {
        let (core, _, _) = synced(&rails(Some(json!({"kind": "view", "id": 41}))), "view");
        assert_eq!(
            core.home_page().unwrap(),
            HomePage::SavedView {
                view_id: id_of(&core, "saved_views", 41),
                view_name: "Bugs".into(),
                team_id: id_of(&core, "teams", 6),
                team_name: "Ops".into(),
            }
        );
    }

    #[test]
    fn a_home_page_that_no_longer_exists_falls_back_to_the_first_team() {
        let (core, _, _) = synced(&rails(Some(json!({"kind": "dashboard", "id": 99}))), "gone");
        assert_eq!(core.home_page().unwrap(), HomePage::Team { id: id_of(&core, "teams", 5), name: "Core".into() });
    }

    #[test]
    fn before_any_sync_there_is_no_home_page() {
        let dir = std::env::temp_dir().join(format!("jait-ffi-home-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        assert_eq!(core.home_page().unwrap(), HomePage::None);
    }

    #[test]
    fn setting_a_dashboard_applies_at_once_fires_an_event_and_pushes_like_desktop() {
        let rails = rails(None);
        let (core, _, rx) = synced(&rails, "set-dash");
        let id = id_of(&core, "dashboards", 1);
        core.set_home_page_dashboard(id.clone()).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(60)).unwrap(),
            vec![EntityChange { kind: EntityKind::Home, ids: vec!["home".into()] }]
        );
        assert_eq!(core.home_page().unwrap(), HomePage::Dashboard { id, name: "Mine".into() });
        push(&core);
        let sent = rails.requests_to("PUT", PUT);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body, Some(json!({"kind": "dashboard", "id": 1})));
    }

    #[test]
    fn setting_a_team_applies_at_once_and_pushes_like_desktop() {
        let rails = rails(Some(json!({"kind": "dashboard", "id": 1})));
        let (core, _, rx) = synced(&rails, "set-team");
        let ops = id_of(&core, "teams", 6);
        core.set_home_page_team(ops.clone()).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(60)).unwrap()[0].kind, EntityKind::Home);
        assert_eq!(core.home_page().unwrap(), HomePage::Team { id: ops, name: "Ops".into() });
        push(&core);
        assert_eq!(rails.requests_to("PUT", PUT)[0].body, Some(json!({"kind": "team", "id": 6})));
    }

    #[test]
    fn an_unknown_target_is_refused_and_writes_nothing() {
        let rails = rails(None);
        let (core, _, rx) = synced(&rails, "refuse");
        assert!(core.set_home_page_dashboard("nope".into()).is_err());
        assert!(core.set_home_page_team("nope".into()).is_err());
        assert!(rx.try_recv().is_err());
        push(&core);
        assert!(rails.requests_to("PUT", PUT).is_empty());
    }
}
