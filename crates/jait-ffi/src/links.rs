//! Link and Sub-issue commands (JRAN-90, ADR 0020): add and remove links
//! (Blocked by, Blocks, Relates to, Duplicates) and set or clear a parent (add
//! Sub-issue, Move under, Detach). Each writes locally and queues for sync via
//! `local_write`. The loop and ancestor checks are the desktop's own
//! (`jait_core::link_check`, `jait_core::hierarchy`), run BEFORE anything is
//! written, so a refused link queues nothing and fires no change event.

use jait_data::db::queries::{self, AddLinkError, SetParentError};

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// How the current issue relates to the other one it is being linked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkKind {
    /// The other issue blocks the current one.
    BlockedBy,
    /// The current issue blocks the other one.
    Blocks,
    RelatesTo,
    /// The current issue duplicates the other one.
    Duplicates,
}

impl LinkKind {
    /// `(source, target, kind)` as stored: the source goes in `blocking_issue_id`.
    fn stored_edge<'a>(self, current: &'a str, other: &'a str) -> (&'a str, &'a str, &'static str) {
        match self {
            LinkKind::Blocks => (current, other, "blocks"),
            LinkKind::BlockedBy => (other, current, "blocks"),
            LinkKind::RelatesTo => (current, other, "relates"),
            LinkKind::Duplicates => (current, other, "duplicates"),
        }
    }
}

/// What a link or Sub-issue command did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LinkOutcome {
    /// Written locally and queued (or already as asked: nothing to do).
    Done,
    /// Not written, nothing queued. `reason` is ready to show the user, e.g.
    /// "That would make a blocking loop ..." or "Parent issue would create a
    /// circular sub-issue chain".
    Refused { reason: String },
}

fn issue_change(ids: impl IntoIterator<Item = String>) -> Vec<EntityChange> {
    let mut ids: Vec<String> = ids.into_iter().collect();
    ids.sort();
    ids.dedup();
    vec![EntityChange { kind: EntityKind::Issue, ids }]
}

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

#[uniffi::export]
impl JaitCore {
    /// Link `issue_id` to `other_id`. Refused (`LinkOutcome::Refused`) for a
    /// self link, a pair that is already linked, or a blocking loop.
    pub fn add_link(
        &self,
        issue_id: String,
        kind: LinkKind,
        other_id: String,
    ) -> Result<LinkOutcome, CoreError> {
        let (source, target, stored) = kind.stored_edge(&issue_id, &other_id);
        let conn = self.storage().open().map_err(storage)?;
        match queries::validate_new_link(&conn, source, target, stored) {
            Ok(()) => {}
            Err(AddLinkError::Db(e)) => return Err(storage(e)),
            Err(e) => return Ok(LinkOutcome::Refused { reason: e.to_string() }),
        }
        self.local_write(issue_change([issue_id.clone(), other_id.clone()]), |c| {
            queries::add_issue_link_queued(c, source, target, stored)
                .map(|_| ())
                .map_err(|e| match e {
                    AddLinkError::Db(e) => e,
                    other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
                })
        })?;
        Ok(LinkOutcome::Done)
    }

    /// Remove the link between two issues, whatever its kind or direction.
    /// Nothing to remove is not an error.
    pub fn remove_link(&self, issue_id: String, other_id: String) -> Result<(), CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(dep) = queries::issue_dependency_between(&conn, &issue_id, &other_id).map_err(storage)?
        else {
            return Ok(());
        };
        self.local_write(issue_change([issue_id, other_id]), |c| {
            queries::delete_issue_dependency_queued(c, &dep.id).map(|_| ())
        })
    }

    /// Make `child_id` a Sub-issue of `parent_id`.
    pub fn add_sub_issue(&self, parent_id: String, child_id: String) -> Result<LinkOutcome, CoreError> {
        self.set_parent_of(child_id, Some(parent_id))
    }

    /// Move `issue_id` (with its own Sub-issues) under `new_parent_id`.
    pub fn move_under(&self, issue_id: String, new_parent_id: String) -> Result<LinkOutcome, CoreError> {
        self.set_parent_of(issue_id, Some(new_parent_id))
    }

    /// Clear `issue_id`'s parent, making it top-level.
    pub fn detach(&self, issue_id: String) -> Result<LinkOutcome, CoreError> {
        self.set_parent_of(issue_id, None)
    }
}

impl JaitCore {
    fn set_parent_of(&self, issue_id: String, parent_id: Option<String>) -> Result<LinkOutcome, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(issue) = queries::get_issue(&conn, &issue_id).map_err(storage)? else {
            return Ok(LinkOutcome::Refused { reason: SetParentError::UnknownIssue.to_string() });
        };
        match queries::validate_issue_parent(&conn, &issue_id, parent_id.as_deref()) {
            Ok(()) => {}
            Err(SetParentError::Db(e)) => return Err(storage(e)),
            Err(e) => return Ok(LinkOutcome::Refused { reason: e.to_string() }),
        }
        if issue.parent_issue_id == parent_id {
            return Ok(LinkOutcome::Done);
        }
        let touched = [Some(issue_id.clone()), issue.parent_issue_id.clone(), parent_id.clone()]
            .into_iter()
            .flatten();
        self.local_write(issue_change(touched), |c| {
            queries::set_issue_parent_queued(c, &issue_id, parent_id.as_deref())
                .map(|_| ())
                .map_err(|e| match e {
                    SetParentError::Db(e) => e,
                    other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
                })
        })?;
        Ok(LinkOutcome::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, EntityKind};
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

    fn issue_json(id: i64, parent: Option<i64>) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("COR-{id}"), "title": format!("Issue {id}"), "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
            "assignee": null, "creator": null, "project": null, "labels": [],
            "parent_issue_id": parent,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([issue_json(1, None), issue_json(2, None), issue_json(3, None)]));
        for n in 1..=3 {
            rails.on("PATCH", &format!("/api/v1/teams/5/issues/{n}"), move |_| Reply::ok(issue_json(n, None)));
            let seq = std::sync::atomic::AtomicI64::new(0);
            rails.on("POST", &format!("/api/v1/teams/5/issues/{n}/issue_dependencies"), move |_| {
                let k = seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Reply::ok(json!({
                    "id": 900 + n + 10 * k, "kind": "blocks", "direction": "blocking",
                    "blocking_issue": {"id": n, "identifier": "COR-1", "title": "x"},
                    "blocked_issue": {"id": 1, "identifier": "COR-1", "title": "x"},
                    "created_at": "2026-01-01T00:00:00.000Z"
                }))
            });
            rails.on("DELETE", &format!("/api/v1/teams/5/issues/{n}/issue_dependencies/{}", 900 + n), |_| Reply::ok(json!({})));
        }
        rails
    }

    /// A core that has pulled issues 1-3 (remote ids) and is idle again.
    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, [String; 3]) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-links-{tag}-{}", std::process::id()));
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
        // A cycle reports its changes once, when it is finished: wait for that event, not
        // for the rows (which land mid-cycle, leaving the event to arrive after the drain).
        loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == EntityKind::Issue) {
                break;
            }
        }
        core.stop_sync();
        let conn = core.storage().open().unwrap();
        let id = |n: i64| -> String {
            conn.query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap()
        };
        let ids = [id(1), id(2), id(3)];
        while rx.try_recv().is_ok() {}
        (core, rx, ids)
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    fn dep_count(core: &JaitCore) -> i64 {
        core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issue_dependencies", [], |r| r.get(0)).unwrap()
    }

    fn parent_of(core: &JaitCore, id: &str) -> Option<String> {
        queries::get_issue(&core.storage().open().unwrap(), id).unwrap().unwrap().parent_issue_id
    }

    fn drain_queue(core: &JaitCore) {
        core.start_sync().unwrap();
        wait_for(|| queue_len(core) == 0);
        core.stop_sync();
    }

    #[test]
    fn blocks_and_blocked_by_store_the_right_direction_and_push() {
        let rails = rails();
        let (core, events, [a, b, c]) = synced(&rails, "blocks");
        assert_eq!(core.add_link(a.clone(), LinkKind::Blocks, b.clone()).unwrap(), LinkOutcome::Done);
        assert_eq!(events.recv_timeout(Duration::from_secs(60)).unwrap(), issue_change([a.clone(), b.clone()]));
        assert_eq!(core.add_link(a.clone(), LinkKind::BlockedBy, c.clone()).unwrap(), LinkOutcome::Done);
        let conn = core.storage().open().unwrap();
        let edge = |x: &str, y: &str| -> String {
            conn.query_row(
                "SELECT kind FROM issue_dependencies WHERE blocking_issue_id = ?1 AND blocked_issue_id = ?2",
                [x, y],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(edge(&a, &b), "blocks");
        assert_eq!(edge(&c, &a), "blocks"); // c blocks a
        assert_eq!(queue_len(&core), 2);
        drain_queue(&core);
        // Posted from the blocking issue (1 blocks 2; 3 blocks 1).
        assert_eq!(rails.requests_to("POST", "/api/v1/teams/5/issues/1/issue_dependencies").len(), 1);
        assert_eq!(rails.requests_to("POST", "/api/v1/teams/5/issues/3/issue_dependencies").len(), 1);
    }

    #[test]
    fn relates_and_duplicates_link_and_push() {
        let rails = rails();
        let (core, _events, [a, b, c]) = synced(&rails, "relates");
        core.add_link(a.clone(), LinkKind::RelatesTo, b.clone()).unwrap();
        core.add_link(a.clone(), LinkKind::Duplicates, c.clone()).unwrap();
        let conn = core.storage().open().unwrap();
        let kinds: Vec<String> = conn
            .prepare("SELECT kind FROM issue_dependencies ORDER BY kind").unwrap()
            .query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(kinds, ["duplicates", "relates"]);
        drain_queue(&core);
        assert_eq!(rails.requests_to("POST", "/api/v1/teams/5/issues/1/issue_dependencies").len(), 2);
    }

    #[test]
    fn remove_link_deletes_locally_and_pushes_the_delete() {
        let rails = rails();
        let (core, events, [a, b, _]) = synced(&rails, "remove");
        core.add_link(a.clone(), LinkKind::Blocks, b.clone()).unwrap();
        drain_queue(&core);
        assert_eq!(dep_count(&core), 1);
        while events.try_recv().is_ok() {}
        // Removing from either end works.
        core.remove_link(b.clone(), a.clone()).unwrap();
        assert_eq!(dep_count(&core), 0);
        assert_eq!(events.recv_timeout(Duration::from_secs(60)).unwrap(), issue_change([a, b]));
        drain_queue(&core);
        assert_eq!(rails.requests_to("DELETE", "/api/v1/teams/5/issues/1/issue_dependencies/901").len(), 1);
    }

    #[test]
    fn a_blocking_loop_is_refused_with_a_reason_and_nothing_is_queued() {
        let rails = rails();
        let (core, events, [a, b, c]) = synced(&rails, "loop");
        core.add_link(a.clone(), LinkKind::Blocks, b.clone()).unwrap();
        core.add_link(b.clone(), LinkKind::Blocks, c.clone()).unwrap();
        while events.try_recv().is_ok() {}
        let queued = queue_len(&core);
        // c blocks a closes a -> b -> c -> a. Same from the other side.
        for outcome in [
            core.add_link(c.clone(), LinkKind::Blocks, a.clone()).unwrap(),
            core.add_link(a.clone(), LinkKind::BlockedBy, c.clone()).unwrap(),
        ] {
            match outcome {
                LinkOutcome::Refused { reason } => assert!(reason.contains("blocking loop"), "{reason}"),
                LinkOutcome::Done => panic!("loop accepted"),
            }
        }
        assert_eq!(queue_len(&core), queued);
        assert_eq!(dep_count(&core), 2);
        assert!(events.try_recv().is_err(), "a refusal fires no change event");
    }

    #[test]
    fn self_and_duplicate_links_are_refused() {
        let rails = rails();
        let (core, _e, [a, b, _]) = synced(&rails, "dupes");
        assert!(matches!(core.add_link(a.clone(), LinkKind::RelatesTo, a.clone()).unwrap(), LinkOutcome::Refused { .. }));
        core.add_link(a.clone(), LinkKind::RelatesTo, b.clone()).unwrap();
        assert!(matches!(core.add_link(b, LinkKind::Blocks, a).unwrap(), LinkOutcome::Refused { .. }));
        assert_eq!(queue_len(&core), 1);
    }

    #[test]
    fn add_sub_issue_move_under_and_detach_write_and_push() {
        let rails = rails();
        let (core, events, [a, b, c]) = synced(&rails, "parent");
        assert_eq!(core.add_sub_issue(a.clone(), b.clone()).unwrap(), LinkOutcome::Done);
        assert_eq!(parent_of(&core, &b), Some(a.clone()));
        assert_eq!(events.recv_timeout(Duration::from_secs(60)).unwrap(), issue_change([a.clone(), b.clone()]));
        assert_eq!(core.move_under(b.clone(), c.clone()).unwrap(), LinkOutcome::Done);
        assert_eq!(parent_of(&core, &b), Some(c.clone()));
        // Both the old and the new parent are named (their Sub-issue counts changed).
        assert_eq!(events.recv_timeout(Duration::from_secs(60)).unwrap(), issue_change([a.clone(), b.clone(), c.clone()]));
        assert_eq!(core.detach(b.clone()).unwrap(), LinkOutcome::Done);
        assert_eq!(parent_of(&core, &b), None);
        drain_queue(&core);
        assert_eq!(rails.requests_to("PATCH", "/api/v1/teams/5/issues/2").len(), 3);
        let last = rails.requests_to("PATCH", "/api/v1/teams/5/issues/2").pop().unwrap();
        let body = format!("{:?}", last.body);
        assert!(body.contains("parent_issue_id") && body.contains("Null"), "{body}");
    }

    #[test]
    fn an_ancestor_loop_is_refused_with_a_reason_and_nothing_is_queued() {
        let rails = rails();
        let (core, events, [a, b, c]) = synced(&rails, "ancestor");
        core.add_sub_issue(a.clone(), b.clone()).unwrap();
        core.add_sub_issue(b.clone(), c.clone()).unwrap();
        while events.try_recv().is_ok() {}
        let queued = queue_len(&core);
        for outcome in [
            core.add_sub_issue(c.clone(), a.clone()).unwrap(), // a under its own grandchild
            core.move_under(a.clone(), b.clone()).unwrap(),
            core.add_sub_issue(a.clone(), a.clone()).unwrap(),
        ] {
            match outcome {
                LinkOutcome::Refused { reason } => assert!(!reason.is_empty()),
                LinkOutcome::Done => panic!("ancestor loop accepted"),
            }
        }
        assert_eq!(
            core.add_sub_issue(c.clone(), a.clone()).unwrap(),
            LinkOutcome::Refused { reason: "Parent issue would create a circular sub-issue chain".into() }
        );
        assert_eq!(queue_len(&core), queued);
        assert_eq!(parent_of(&core, &a), None);
        assert!(events.try_recv().is_err());
    }
}
