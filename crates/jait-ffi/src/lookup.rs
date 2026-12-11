//! Quick lookups for the Reference preview (JRAN-65, ADR 0019). The logic is in
//! `jait_data::db::quick_lookup`; this is the UniFFI surface over it.

use jait_data::db::quick_lookup as q;

use crate::{CoreError, JaitCore};

/// The summary the Reference preview shows for an issue key.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueSummary {
    /// Local row id (for Open here / Open in new Tab).
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    /// `#RRGGBB` when the team set one.
    pub lane_color: Option<String>,
    pub assignee_name: Option<String>,
    /// "Urgent", "High", "Medium", "Low" or "No priority".
    pub priority_label: String,
}

/// The summary the Reference preview shows for an @mention.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemberSummary {
    pub id: String,
    pub name: String,
    /// What follows the @ when this member is mentioned.
    pub handle: String,
}

#[uniffi::export]
impl JaitCore {
    /// The summary for issue key `key` ("COR-12", case-insensitive, a leading `#`
    /// is fine); `None` when no such issue is stored locally. Synchronous SQLite
    /// read: call it off the main thread.
    pub fn issue_summary(&self, key: String) -> Result<Option<IssueSummary>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        q::issue_summary_by_key(&conn, &key)
            .map(|o| {
                o.map(|s| IssueSummary {
                    id: s.id,
                    key: s.key,
                    title: s.title,
                    lane_name: s.lane_name,
                    lane_color: s.lane_color,
                    assignee_name: s.assignee_name,
                    priority_label: s.priority_label,
                })
            })
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    /// The local id of the issue whose Rails (web) numeric id is `remote_id`, as in
    /// `/teams/:t/issues/:id`; `None` when it is not synced here. Synchronous
    /// SQLite read: call it off the main thread.
    pub fn issue_id_for_remote_id(&self, remote_id: i64) -> Result<Option<String>, CoreError> {
        self.local_id_for_remote_id("issues", remote_id)
    }

    /// Same for a project (`/teams/:t/projects/:id`).
    pub fn project_id_for_remote_id(&self, remote_id: i64) -> Result<Option<String>, CoreError> {
        self.local_id_for_remote_id("projects", remote_id)
    }

    /// The Rails (web) numeric id of the project stored locally as
    /// `project_id`; `None` when it is unknown or not synced yet. Shared ids
    /// are what another device understands (a phone asking the Mac for a Tab
    /// on this project). Synchronous SQLite read: call it off the main thread.
    pub fn project_remote_id(&self, project_id: String) -> Result<Option<i64>, CoreError> {
        use rusqlite::OptionalExtension;
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        conn.query_row("SELECT remote_id FROM projects WHERE id = ?1", [&project_id], |r| r.get::<_, Option<i64>>(0))
            .optional()
            .map(Option::flatten)
            .map_err(|e| CoreError::Storage(e.to_string()))
    }

    /// The summary for the member mentioned as `handle` (case-insensitive, a
    /// leading `@` is fine); `None` when no such member is stored locally.
    pub fn member_summary(&self, handle: String) -> Result<Option<MemberSummary>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        q::member_summary_by_handle(&conn, &handle)
            .map(|o| o.map(|m| MemberSummary { id: m.id, name: m.name, handle: m.handle }))
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}

impl JaitCore {
    /// `table` is one of two literals from this file, never caller input.
    fn local_id_for_remote_id(&self, table: &str, remote_id: i64) -> Result<Option<String>, CoreError> {
        use rusqlite::OptionalExtension;
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        conn.query_row(&format!("SELECT id FROM {table} WHERE remote_id = ?1"), [remote_id], |r| r.get(0))
            .optional()
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, EntityChange, EntityKind};
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{ "id": 11, "name": "Backlog", "color": null, "position": 0 }]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([{
            "id": 41, "identifier": "COR-41", "title": "Forty-one", "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
            "assignee": null, "creator": null, "project": null, "labels": [], "parent_issue_id": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        }]));
        let project = json!({
            "id": 77, "name": "Seventy-seven", "description": null, "status": "started", "priority": "no_priority",
            "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
            "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
            "behind_schedule": false, "roadmap_commitment": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        });
        rails.json("GET", "/api/v1/teams/5/projects", json!([project.clone()]));
        rails.json("GET", "/api/v1/teams/5/projects/77", project);
        rails
    }

    fn synced(rails: &FakeRails) -> Arc<JaitCore> {
        let dir = std::env::temp_dir().join(format!("jait-ffi-lookup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(dir.join("jait.db").to_string_lossy().into(), dir.join("files").to_string_lossy().into()).unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        core.start_sync().unwrap();
        // Wait for the cycle's change event before stopping: stopping aborts the cycle.
        loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == EntityKind::Issue) {
                break;
            }
        }
        core.stop_sync();
        core
    }

    #[test]
    fn a_web_numeric_id_maps_to_the_local_row_and_unknown_ids_to_none() {
        let core = synced(&rails());
        let conn = core.storage().open().unwrap();
        let issue: String = conn.query_row("SELECT id FROM issues WHERE remote_id = 41", [], |r| r.get(0)).unwrap();
        let project: String = conn.query_row("SELECT id FROM projects WHERE remote_id = 77", [], |r| r.get(0)).unwrap();
        assert_eq!(core.issue_id_for_remote_id(41).unwrap(), Some(issue));
        assert_eq!(core.project_id_for_remote_id(77).unwrap(), Some(project));
        // Not synced here, and an id of the other kind.
        assert_eq!(core.issue_id_for_remote_id(999).unwrap(), None);
        assert_eq!(core.issue_id_for_remote_id(77).unwrap(), None);
        assert_eq!(core.project_id_for_remote_id(41).unwrap(), None);
        // And back: the local project row to its web id.
        let local = core.project_id_for_remote_id(77).unwrap().unwrap();
        assert_eq!(core.project_remote_id(local).unwrap(), Some(77));
        assert_eq!(core.project_remote_id("nope".into()).unwrap(), None);
    }
}
