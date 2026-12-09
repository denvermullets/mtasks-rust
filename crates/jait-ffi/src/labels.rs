//! Label commands (JRAN-114): create, rename and recolour, delete, and the
//! picker's search. Logic is in `jait_data::db::label_edit`. Each command
//! writes locally, queues the label push and fires `EntityChange{Label, [id]}`
//! (a delete also fires `Issue` for the issues that carried the label); a
//! command that changes nothing fires and queues nothing.

use jait_data::db::label_edit as edit;

use crate::changes::{EntityChange, EntityKind};
use crate::issue_edit::LabelOption;
use crate::{CoreError, JaitCore};

/// The picker's search result for one team.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LabelSearch {
    /// Labels whose name contains the query, most used first, then by name.
    pub labels: Vec<LabelOption>,
    /// The query is not blank and no label is named exactly that: offer
    /// "Create" for it.
    pub can_create: bool,
}

fn refused(e: edit::LabelError) -> CoreError {
    CoreError::Storage(e.to_string())
}

fn label_change(id: &str) -> EntityChange {
    EntityChange { kind: EntityKind::Label, ids: vec![id.to_string()] }
}

#[uniffi::export]
impl JaitCore {
    /// The six colours a label can take, as `#rrggbb`.
    pub fn label_swatches(&self) -> Vec<String> {
        edit::SWATCHES.iter().map(|s| s.to_string()).collect()
    }

    /// Labels of the local team `team_id` matching `query` (ignoring case; blank
    /// lists all) plus whether to offer creating it. Blocking read: call off the
    /// main thread. Re-run on Label change events.
    pub fn search_labels(&self, team_id: String, query: String) -> Result<LabelSearch, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let found = edit::search(&conn, &team_id, &query).map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(LabelSearch { labels: found
                .labels
                .into_iter()
                .map(|l| LabelOption { id: l.id, name: l.name, color: l.color, frequent: l.frequent })
                .collect(), can_create: found.can_create })
    }

    /// New label on the team; `color` is one of `labelSwatches()`. Returns the
    /// label's local id. A blank or duplicate name (ignoring case), an unknown
    /// team or another colour is refused with `CoreException.Storage` and nothing
    /// is written.
    pub fn create_label(&self, team_id: String, name: String, color: String) -> Result<String, CoreError> {
        let mut created = None;
        self.local_command(|conn| {
            let id = edit::create(conn, &team_id, &name, &color).map_err(refused)?;
            let changes = vec![label_change(&id)];
            created = Some(id);
            Ok(Some(changes))
        })?;
        Ok(created.expect("create_label ran"))
    }

    /// Rename and recolour. Refused like `createLabel`; the same name and colour
    /// is a no-op.
    pub fn update_label(&self, label_id: String, name: String, color: String) -> Result<(), CoreError> {
        self.local_command(|conn| {
            Ok(edit::update(conn, &label_id, &name, &color).map_err(refused)?.then(|| vec![label_change(&label_id)]))
        })
    }

    /// Delete the label; it leaves every issue's label list. Announces `Label`
    /// and, if issues carried it, `Issue`.
    pub fn delete_label(&self, label_id: String) -> Result<(), CoreError> {
        self.local_command(|conn| {
            let done = edit::delete(conn, &label_id).map_err(refused)?;
            let mut changes = vec![label_change(&done.label_id)];
            if !done.issue_ids.is_empty() {
                changes.push(EntityChange { kind: EntityKind::Issue, ids: done.issue_ids });
            }
            Ok(Some(changes))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{core_for, listen, rails_with_issue, synced_issue, WAIT};
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::{json, Value};
    use std::sync::Arc;

    const LABELS: &str = "/api/v1/teams/5/labels";

    fn rails() -> FakeRails {
        let rails = rails_with_issue();
        rails.on("POST", LABELS, |_| Reply::ok(json!({ "id": 50, "team_id": 5, "name": "x", "color": "#3b82f6" })));
        rails.on("PATCH", "/api/v1/teams/5/labels/41", |_| Reply::ok(json!({ "id": 41, "team_id": 5, "name": "x", "color": "#3b82f6" })));
        rails.on("DELETE", "/api/v1/teams/5/labels/41", |_| Reply::ok(json!({})));
        rails
    }

    struct Fixture {
        rails: FakeRails,
        core: Arc<JaitCore>,
        issue: String,
        team: String,
        events: std::sync::mpsc::Receiver<(Option<String>, Vec<EntityChange>)>,
    }

    fn fixture(tag: &str) -> Fixture {
        let rails = rails();
        let core = core_for(&rails, tag);
        // One full pull cycle, run directly: no sync loop to race the commands.
        let issue = synced_issue(&core);
        let conn = core.storage().open().unwrap();
        let team = jait_data::db::queries::all_teams(&conn).unwrap().remove(0).id;
        let events = listen(&core);
        Fixture { rails, core, issue, team, events }
    }

    impl Fixture {
        fn label(&self, remote: i64) -> String {
            let conn = self.core.storage().open().unwrap();
            conn.query_row("SELECT id FROM labels WHERE remote_id = ?1", [remote], |r| r.get(0)).unwrap()
        }

        fn names(&self) -> Vec<String> {
            self.core.search_labels(self.team.clone(), "".into()).unwrap().labels.into_iter().map(|l| l.name).collect()
        }

        fn issue_labels(&self) -> Vec<String> {
            self.core.issue(self.issue.clone()).unwrap().unwrap().labels.into_iter().map(|l| l.name).collect()
        }

        fn event(&self) -> Vec<EntityChange> {
            self.events.recv_timeout(WAIT).expect("a change event").1
        }

        fn push(&self) {
            let client = self.core.client().unwrap().unwrap();
            let report = self
                .core
                .runtime()
                .block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, self.core.storage()));
            assert_eq!(report.push.failed, 0, "{report:?}");
        }

        fn queued(&self) -> i32 {
            jait_data::db::sync_queue::pending_count(&self.core.storage().open().unwrap()).unwrap()
        }
    }

    #[test]
    fn there_are_six_swatches() {
        let f = fixture("label-swatches");
        let s = f.core.label_swatches();
        assert_eq!(s.len(), 6);
        assert!(s.contains(&"#3b82f6".to_string()));
    }

    #[test]
    fn a_created_label_is_listed_at_once_announced_and_pushed() {
        let f = fixture("label-create");
        let id = f.core.create_label(f.team.clone(), "  Urgent  ".into(), "#3B82F6".into()).unwrap();
        assert_eq!(f.event(), vec![label_change(&id)]);
        assert_eq!(f.names(), ["Backend", "bug", "Urgent"]);
        let listed = f.core.search_labels(f.team.clone(), "urg".into()).unwrap().labels;
        assert_eq!((listed[0].id.as_str(), listed[0].color.as_deref()), (id.as_str(), Some("#3b82f6")));

        f.push();
        let sent = f.rails.requests_to("POST", LABELS);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body.as_ref().unwrap()["label"], json!({ "name": "Urgent", "color": "#3b82f6" }));
        assert_eq!(f.queued(), 0);
    }

    #[test]
    fn a_duplicate_name_on_the_team_is_refused_ignoring_case_and_writes_nothing() {
        let f = fixture("label-dup");
        assert!(f.core.create_label(f.team.clone(), "BUG".into(), "#ef4444".into()).is_err());
        assert!(f.core.create_label(f.team.clone(), " bug ".into(), "#ef4444".into()).is_err());
        assert_eq!(f.names(), ["Backend", "bug"]);
        assert_eq!(f.queued(), 0);
        assert!(f.events.try_recv().is_err());

        // Renaming onto another label's name is refused too.
        let backend = f.label(42);
        assert!(f.core.update_label(backend.clone(), "Bug".into(), "#ef4444".into()).is_err());
        assert_eq!(f.names(), ["Backend", "bug"]);
        assert!(f.events.try_recv().is_err());
    }

    #[test]
    fn a_blank_name_an_off_swatch_colour_and_an_unknown_team_are_refused() {
        let f = fixture("label-bad");
        assert!(f.core.create_label(f.team.clone(), "  ".into(), "#ef4444".into()).is_err());
        assert!(f.core.create_label(f.team.clone(), "new".into(), "#123456".into()).is_err());
        assert!(f.core.create_label("nope".into(), "new".into(), "#ef4444".into()).is_err());
        assert!(f.core.update_label(f.label(41), "bug".into(), "#123456".into()).is_err());
        assert!(f.core.update_label("nope".into(), "new".into(), "#ef4444".into()).is_err());
        assert!(f.core.delete_label("nope".into()).is_err());
        assert_eq!(f.names(), ["Backend", "bug"]);
        assert_eq!(f.queued(), 0);
        assert!(f.events.try_recv().is_err());
    }

    #[test]
    fn renaming_and_recolouring_updates_the_list_and_issue_at_once_and_is_pushed() {
        let f = fixture("label-update");
        let bug = f.label(41);
        f.core.update_label(bug.clone(), "defect".into(), "#8b5cf6".into()).unwrap();
        assert_eq!(f.event(), vec![label_change(&bug)]);
        assert_eq!(f.names(), ["Backend", "defect"]);
        assert!(f.issue_labels().contains(&"defect".to_string()));

        f.push();
        let sent = f.rails.requests_to("PATCH", "/api/v1/teams/5/labels/41");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body.as_ref().unwrap()["label"], json!({ "name": "defect", "color": "#8b5cf6" }));
    }

    #[test]
    fn keeping_the_name_and_colour_fires_and_queues_nothing() {
        let f = fixture("label-noop");
        // bug is #EF4444 on Rails (upper case): same colour, same name.
        f.core.update_label(f.label(41), "bug".into(), "#ef4444".into()).unwrap();
        assert_eq!(f.queued(), 0);
        assert!(f.events.try_recv().is_err());
    }

    #[test]
    fn deleting_a_label_removes_it_from_issues_announces_both_and_is_pushed() {
        let f = fixture("label-delete");
        let bug = f.label(41);
        f.core.delete_label(bug.clone()).unwrap();
        let changes = f.event();
        assert_eq!(changes[0], label_change(&bug));
        assert_eq!(changes[1], EntityChange { kind: EntityKind::Issue, ids: vec![f.issue.clone()] });
        assert_eq!(f.names(), ["Backend"]);
        assert_eq!(f.issue_labels(), ["Backend"]);

        f.push();
        assert_eq!(f.rails.requests_to("DELETE", "/api/v1/teams/5/labels/41").len(), 1);
        assert_eq!(f.queued(), 0);
    }

    #[test]
    fn an_unsynced_label_that_is_renamed_then_deleted_never_reaches_rails() {
        let f = fixture("label-local");
        let id = f.core.create_label(f.team.clone(), "tmp".into(), "#10b981".into()).unwrap();
        f.core.update_label(id.clone(), "tmp2".into(), "#10b981".into()).unwrap();
        assert_eq!(f.queued(), 1, "the pending create carries the new name");
        f.core.delete_label(id).unwrap();
        assert_eq!(f.queued(), 0);
        f.push();
        assert!(f.rails.requests_to("POST", LABELS).is_empty());
    }

    #[test]
    fn search_matches_by_substring_ignoring_case_and_offers_create_unless_exact() {
        let f = fixture("label-search");
        let all = f.core.search_labels(f.team.clone(), "".into()).unwrap();
        assert_eq!(all.labels.len(), 2);
        assert!(!all.can_create);

        let s = f.core.search_labels(f.team.clone(), "BA".into()).unwrap();
        assert_eq!(s.labels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Backend"]);
        assert!(s.can_create);

        let exact = f.core.search_labels(f.team.clone(), " BUG ".into()).unwrap();
        assert_eq!(exact.labels.len(), 1);
        assert!(!exact.can_create);

        let none = f.core.search_labels(f.team.clone(), "zzz".into()).unwrap();
        assert!(none.labels.is_empty() && none.can_create);
    }

    #[test]
    fn a_pushed_create_body_has_no_extra_keys() {
        let f = fixture("label-body");
        f.core.create_label(f.team.clone(), "solo".into(), "#f59e0b".into()).unwrap();
        f.push();
        let body: Value = f.rails.requests_to("POST", LABELS)[0].body.clone().unwrap();
        assert_eq!(body, json!({ "label": { "name": "solo", "color": "#f59e0b" } }));
    }
}
