//! The team Members page query (M1, JRAN-120). Read-only, the same list
//! desktop's Members modal shows (`queries::members_for_team`).

use jait_data::db::queries;

use crate::{CoreError, JaitCore};

/// One row of the Members page. The local mirror holds a name and an email
/// per member, which is all desktop's Members modal shows; Rails' member
/// list carries no handle or role.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamMember {
    /// Local row id (what `EntityChange.ids` carries for `EntityKind.Member`).
    pub id: String,
    pub name: String,
    pub email: String,
}

#[uniffi::export]
impl JaitCore {
    /// The members of the local team `team_id`, in desktop's order (by name, as
    /// the database sorts). Empty for a team with no members or an unknown id.
    /// Synchronous SQLite read: call it off the main thread, and re-run it when
    /// a change event names `EntityKind.Member` or `EntityKind.Team`.
    pub fn team_members(&self, team_id: String) -> Result<Vec<TeamMember>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        queries::members_for_team(&conn, &team_id)
            .map(|ms| ms.into_iter().map(|m| TeamMember { id: m.id, name: m.name, email: m.email }).collect())
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use crate::{ChangeListener, EntityChange, JaitCore};
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Recorder(Mutex<Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([
            {"id": 1, "name": "Alpha", "identifier": "ALP", "role": "owner"},
            {"id": 2, "name": "Beta", "identifier": "BET", "role": "member"},
            {"id": 3, "name": "Empty", "identifier": "EMP", "role": "member"},
        ]));
        // Desktop lists by name in the database's own order: "Ada" < "Cy" < "bob".
        rails.json("GET", "/api/v1/teams/1/members", json!([
            {"id": 11, "name": "bob", "email": "bob@example.com"},
            {"id": 12, "name": "Cy", "email": "cy@example.com"},
            {"id": 13, "name": "Ada", "email": "ada@example.com"},
        ]));
        rails.json("GET", "/api/v1/teams/2/members", json!([
            {"id": 13, "name": "Ada", "email": "ada@example.com"},
            {"id": 14, "name": "Zed", "email": "zed@example.com"},
        ]));
        rails.json("GET", "/api/v1/teams/3/members", json!([]));
        rails
    }

    fn synced_core(rails: &FakeRails, tag: &str) -> Arc<JaitCore> {
        let dir = std::env::temp_dir().join(format!("jait-ffi-members-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let (tx, rx): (_, Receiver<Vec<EntityChange>>) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        core.start_sync().unwrap();
        rx.recv_timeout(Duration::from_secs(10)).expect("a change event");
        core.stop_sync();
        core
    }

    fn team_id(core: &JaitCore, key: &str) -> String {
        core.team_list().unwrap().into_iter().find(|t| t.key == key).unwrap().id
    }

    #[test]
    fn a_team_lists_its_members_in_desktops_order() {
        let rails = rails();
        let core = synced_core(&rails, "order");
        let members = core.team_members(team_id(&core, "ALP")).unwrap();
        let rows: Vec<_> = members.iter().map(|m| (m.name.as_str(), m.email.as_str())).collect();
        assert_eq!(
            rows,
            [("Ada", "ada@example.com"), ("Cy", "cy@example.com"), ("bob", "bob@example.com")]
        );
    }

    #[test]
    fn a_member_on_several_teams_shows_on_each_and_only_that_teams_members_appear() {
        let rails = rails();
        let core = synced_core(&rails, "shared");
        let beta: Vec<_> = core.team_members(team_id(&core, "BET")).unwrap().into_iter().map(|m| m.name).collect();
        assert_eq!(beta, ["Ada", "Zed"]);
    }

    #[test]
    fn a_team_with_no_members_and_an_unknown_team_come_back_empty() {
        let rails = rails();
        let core = synced_core(&rails, "empty");
        assert!(core.team_members(team_id(&core, "EMP")).unwrap().is_empty());
        assert!(core.team_members("nope".into()).unwrap().is_empty());
    }
}
