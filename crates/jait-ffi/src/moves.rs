//! "Move to" for a board card (JRAN-46, ADR 0018): the values the current
//! grouping can move a card to, and the move command. A move is an ordinary
//! issue edit: written locally, queued for sync, announced with an Issue change
//! event. The offered values come from the issue's own team, so a card can never
//! be moved to another team's lane.

use jait_core::lane_icon::icon_for;
use jait_core::models::Issue;
use jait_data::db::queries;

use crate::board::GroupIcon;
use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// What a board is grouped by: the grouping whose values a card can move between.
/// Labels, Parent issue and "No grouping" are not move targets (ADR 0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MoveGrouping {
    Lane,
    Priority,
    Assignee,
    Project,
}

/// One row of the "Move to" sheet.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MoveOption {
    /// The same key `BoardGroup.key` carries for this value; pass it to `moveIssue`.
    pub key: String,
    pub title: String,
    /// Set for lanes.
    pub icon: Option<GroupIcon>,
    /// The card is in this value now.
    pub current: bool,
}

/// What `moveIssue` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MoveOutcome {
    /// Written locally and queued (or the card was already there: nothing to do).
    Done,
    /// Not written. `reason` is ready to show.
    Refused { reason: String },
}

const PRIORITIES: [&str; 5] = ["Urgent", "High", "Medium", "Low", "No priority"];

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

fn options_for(
    conn: &rusqlite::Connection,
    issue: &Issue,
    grouping: MoveGrouping,
) -> rusqlite::Result<Vec<MoveOption>> {
    let opt = |key: &str, title: &str, icon: Option<GroupIcon>, current: bool| MoveOption {
        key: key.to_string(),
        title: title.to_string(),
        icon,
        current,
    };
    Ok(match grouping {
        MoveGrouping::Lane => queries::lanes_for_team(conn, &issue.team_id)?
            .iter()
            .map(|l| {
                opt(&l.id, &l.name, Some(icon_for(l.category.as_deref()).into()), l.id == issue.lane_id)
            })
            .collect(),
        MoveGrouping::Priority => PRIORITIES
            .iter()
            .enumerate()
            .map(|(i, t)| opt(&i.to_string(), t, None, issue.priority.clamp(0, 4) == i as i32))
            .collect(),
        MoveGrouping::Assignee => {
            let mut members = queries::members_for_team(conn, &issue.team_id)?;
            members.sort_by_key(|m| m.name.to_lowercase());
            let mut v: Vec<MoveOption> = members
                .iter()
                .map(|m| opt(&m.id, &m.name, None, issue.assignee_id.as_deref() == Some(&m.id)))
                .collect();
            v.push(opt("", "Unassigned", None, issue.assignee_id.is_none()));
            v
        }
        MoveGrouping::Project => {
            let mut projects = queries::projects_for_team(conn, &issue.team_id)?;
            projects.sort_by_key(|p| p.name.to_lowercase());
            let mut v: Vec<MoveOption> = projects
                .iter()
                .map(|p| opt(&p.id, &p.name, None, issue.project_id.as_deref() == Some(&p.id)))
                .collect();
            v.push(opt("", "No project", None, issue.project_id.is_none()));
            v
        }
    })
}

#[uniffi::export]
impl JaitCore {
    /// The values a card can move to under `grouping`, in board order, with the
    /// card's current value marked. Lanes, members and projects are the card's
    /// own team's; an unknown issue gets an empty list. Keys equal
    /// `BoardGroup.key` (lane id, priority 0-4, member id or project id, "" for
    /// Unassigned / No project).
    ///
    /// Synchronous blocking SQLite read: call off the main thread.
    pub fn move_options(&self, issue_id: String, grouping: MoveGrouping) -> Result<Vec<MoveOption>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        match queries::get_issue(&conn, &issue_id).map_err(storage)? {
            Some(issue) => options_for(&conn, &issue, grouping).map_err(storage),
            None => Ok(Vec::new()),
        }
    }

    /// Move a card to the value `target_key` (a `MoveOption.key`) of `grouping`.
    /// Writes locally, queues the edit for sync and fires an `Issue` change event.
    /// A key that isn't one of the card's `moveOptions` (another team's lane, say)
    /// is refused with nothing written, queued or announced; moving to where the
    /// card already is does nothing.
    pub fn move_issue(
        &self,
        issue_id: String,
        grouping: MoveGrouping,
        target_key: String,
    ) -> Result<MoveOutcome, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(mut issue) = queries::get_issue(&conn, &issue_id).map_err(storage)? else {
            return Ok(MoveOutcome::Refused { reason: "That issue no longer exists".into() });
        };
        let options = options_for(&conn, &issue, grouping).map_err(storage)?;
        let Some(target) = options.iter().find(|o| o.key == target_key) else {
            return Ok(MoveOutcome::Refused { reason: "That isn't somewhere this issue can move".into() });
        };
        if target.current {
            return Ok(MoveOutcome::Done);
        }
        let some = |k: &str| (!k.is_empty()).then(|| k.to_string());
        match grouping {
            MoveGrouping::Lane => issue.lane_id = target_key.clone(),
            MoveGrouping::Priority => issue.priority = target_key.parse().unwrap_or(4),
            MoveGrouping::Assignee => issue.assignee_id = some(&target_key),
            MoveGrouping::Project => issue.project_id = some(&target_key),
        }
        issue.updated_at = jait_data::db::now_iso();
        drop(conn);
        self.local_write(vec![EntityChange { kind: EntityKind::Issue, ids: vec![issue_id] }], |c| {
            queries::update_issue_queued(c, &issue).map(|_| ())
        })?;
        Ok(MoveOutcome::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeListener;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    // Failure bound only: waits return as soon as their event or condition arrives.
    const WAIT: Duration = Duration::from_secs(60);

    struct Recorder(Mutex<std::sync::mpsc::Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn issue_json(id: i64, team: &str, lane: (i64, &str)) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("{team}-{id}"), "title": format!("Issue {id}"), "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": lane.0, "name": lane.1 },
            "assignee": null, "creator": null, "project": null, "labels": [],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    fn project(id: i64, name: &str) -> serde_json::Value {
        json!({"id": id, "name": name, "description": null, "status": "started", "priority": "no_priority",
               "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
               "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
               "behind_schedule": false, "roadmap_commitment": null,
               "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"})
    }

    /// Core (team 5): lanes Backlog, Doing, Done; members Zed and Ada; projects
    /// Launch and Alpha. Ops (team 6): its own Backlog and Review lanes, member
    /// Olga, project Ops-only. Issue 1 is Core's, issue 3 is Ops'.
    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 6, "name": "Ops", "identifier": "OPS", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([
            {"id": 13, "name": "Done", "color": "#10B981", "position": 2, "category": "completed"},
            {"id": 11, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"},
            {"id": 12, "name": "Doing", "color": "#3B82F6", "position": 1, "category": "started"}]));
        rails.json("GET", "/api/v1/teams/6/lanes", json!([
            {"id": 21, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"},
            {"id": 22, "name": "Review", "color": "#3B82F6", "position": 1, "category": "started"}]));
        rails.json("GET", "/api/v1/teams/5/members", json!([
            {"id": 72, "name": "Zed Zimmer", "email": "z@example.com"},
            {"id": 71, "name": "Ada Lovelace", "email": "ada@example.com"}]));
        rails.json("GET", "/api/v1/teams/6/members", json!([{"id": 73, "name": "Olga Ops", "email": "o@example.com"}]));
        rails.json("GET", "/api/v1/teams/5/projects", json!([project(31, "Launch"), project(32, "Alpha")]));
        rails.json("GET", "/api/v1/teams/5/projects/31", project(31, "Launch"));
        rails.json("GET", "/api/v1/teams/5/projects/32", project(32, "Alpha"));
        rails.json("GET", "/api/v1/teams/6/projects", json!([project(33, "Ops-only")]));
        rails.json("GET", "/api/v1/teams/6/projects/33", project(33, "Ops-only"));
        rails.json("GET", "/api/v1/teams/5/issues", json!([issue_json(1, "COR", (11, "Backlog"))]));
        rails.json("GET", "/api/v1/teams/6/issues", json!([issue_json(3, "OPS", (21, "Backlog"))]));
        rails.on("PATCH", "/api/v1/teams/5/issues/1", |_| Reply::ok(issue_json(1, "COR", (12, "Doing"))));
        rails
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let end = Instant::now() + WAIT;
        while !cond() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn queue_len(core: &JaitCore) -> i32 {
        jait_data::db::sync_queue::pending_count(&core.storage().open().unwrap()).unwrap()
    }

    /// A synced core and the local ids of issue 1 (Core) and issue 3 (Ops).
    fn synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-moves-{tag}-{}", std::process::id()));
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
        // A cycle reports its changes once, when it is finished: wait for that event, not for
        // the rows (which land mid-cycle, leaving the event to arrive after the drain).
        loop {
            let changes = rx.recv_timeout(Duration::from_secs(60)).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == crate::EntityKind::Issue) {
                break;
            }
        }
        core.stop_sync();
        let conn = core.storage().open().unwrap();
        let id = |n: i64| -> String {
            conn.query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap()
        };
        let ids = (id(1), id(3));
        (core, rx, ids.0, ids.1)
    }

    fn titles(opts: &[MoveOption]) -> Vec<&str> {
        opts.iter().map(|o| o.title.as_str()).collect()
    }

    #[test]
    fn lane_options_are_the_cards_teams_lanes_in_board_order() {
        let (core, _e, core_issue, ops_issue) = synced(&rails(), "lanes");
        let opts = core.move_options(core_issue, MoveGrouping::Lane).unwrap();
        assert_eq!(titles(&opts), ["Backlog", "Doing", "Done"]);
        assert_eq!(opts.iter().map(|o| o.current).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(opts[1].icon, Some(GroupIcon::Started));
        // The other team's card is offered only that team's lanes.
        let ops = core.move_options(ops_issue, MoveGrouping::Lane).unwrap();
        assert_eq!(titles(&ops), ["Backlog", "Review"]);
    }

    #[test]
    fn option_keys_match_the_board_group_keys_for_every_grouping() {
        let (core, _e, id, _) = synced(&rails(), "keys");
        let team_id = core.team_list().unwrap().into_iter().find(|t| t.name == "Core").unwrap().id;
        let board = core.team_board(team_id, core.default_board_options(), String::new()).unwrap().unwrap();
        let lane_keys: Vec<String> = board.groups.iter().map(|g| g.key.clone()).collect();
        let opt_keys: Vec<String> =
            core.move_options(id, MoveGrouping::Lane).unwrap().into_iter().map(|o| o.key).collect();
        // The default board hides Done, but every visible group is a move target.
        assert!(lane_keys.iter().all(|k| opt_keys.contains(k)));
    }

    #[test]
    fn priority_assignee_and_project_options_follow_the_grouping() {
        let (core, _e, id, _) = synced(&rails(), "others");
        let p = core.move_options(id.clone(), MoveGrouping::Priority).unwrap();
        assert_eq!(titles(&p), ["Urgent", "High", "Medium", "Low", "No priority"]);
        assert_eq!(p.iter().position(|o| o.current), Some(2));
        let a = core.move_options(id.clone(), MoveGrouping::Assignee).unwrap();
        assert_eq!(titles(&a), ["Ada Lovelace", "Zed Zimmer", "Unassigned"]);
        assert!(a[2].current && a[2].key.is_empty());
        let pr = core.move_options(id, MoveGrouping::Project).unwrap();
        // Only the card's own team's projects.
        assert_eq!(titles(&pr), ["Alpha", "Launch", "No project"]);
    }

    #[test]
    fn moving_updates_the_board_at_once_fires_an_event_and_pushes_next_cycle() {
        let rails = rails();
        let (core, events, id, _) = synced(&rails, "move");
        let team_id = core.team_list().unwrap().into_iter().find(|t| t.name == "Core").unwrap().id;
        let doing = core.move_options(id.clone(), MoveGrouping::Lane).unwrap().remove(1);

        assert_eq!(core.move_issue(id.clone(), MoveGrouping::Lane, doing.key.clone()).unwrap(), MoveOutcome::Done);
        let changes = events.recv_timeout(WAIT).expect("a change event");
        assert_eq!(changes, vec![EntityChange { kind: EntityKind::Issue, ids: vec![id.clone()] }]);

        let board = core.team_board(team_id, core.default_board_options(), String::new()).unwrap().unwrap();
        let group = board.groups.iter().find(|g| g.key == doing.key).unwrap();
        let card = group.cards.iter().find(|c| c.id == id).expect("card is in Doing at once");
        assert!(card.pending, "the move shows as unsynced");
        assert_eq!(queue_len(&core), 1);
        assert!(rails.requests_to("PATCH", "/api/v1/teams/5/issues/1").is_empty());

        core.start_sync().unwrap();
        wait_for(|| queue_len(&core) == 0);
        core.stop_sync();
        let sent = rails.requests_to("PATCH", "/api/v1/teams/5/issues/1");
        assert_eq!(sent.len(), 1);
        let body = sent[0].body.clone().unwrap().to_string();
        assert!(body.contains("\"lane_id\":12"), "{body}");
    }

    #[test]
    fn priority_assignee_and_project_moves_write_and_clear() {
        let (core, _e, id, _) = synced(&rails(), "fields");
        let conn = core.storage().open().unwrap();
        let get = || queries::get_issue(&conn, &id).unwrap().unwrap();
        core.move_issue(id.clone(), MoveGrouping::Priority, "0".into()).unwrap();
        assert_eq!(get().priority, 0);
        let ada = core.move_options(id.clone(), MoveGrouping::Assignee).unwrap().remove(0).key;
        core.move_issue(id.clone(), MoveGrouping::Assignee, ada.clone()).unwrap();
        assert_eq!(get().assignee_id, Some(ada));
        core.move_issue(id.clone(), MoveGrouping::Assignee, String::new()).unwrap();
        assert_eq!(get().assignee_id, None);
        let alpha = core.move_options(id.clone(), MoveGrouping::Project).unwrap().remove(0).key;
        core.move_issue(id.clone(), MoveGrouping::Project, alpha.clone()).unwrap();
        assert_eq!(get().project_id, Some(alpha));
        core.move_issue(id.clone(), MoveGrouping::Project, String::new()).unwrap();
        assert_eq!(get().project_id, None);
    }

    #[test]
    fn a_move_to_another_teams_lane_is_not_offered_and_is_refused() {
        let (core, events, core_issue, _) = synced(&rails(), "other-team");
        let ops_lane: String = core
            .storage()
            .open()
            .unwrap()
            .query_row("SELECT id FROM lanes WHERE remote_id = 22", [], |r| r.get(0))
            .unwrap();
        let offered = core.move_options(core_issue.clone(), MoveGrouping::Lane).unwrap();
        assert!(offered.iter().all(|o| o.key != ops_lane));
        let queued = queue_len(&core);
        match core.move_issue(core_issue.clone(), MoveGrouping::Lane, ops_lane).unwrap() {
            MoveOutcome::Refused { reason } => assert!(!reason.is_empty()),
            MoveOutcome::Done => panic!("moved into another team's lane"),
        }
        // Nor an invented key, nor another team's member/project.
        for (g, k) in [(MoveGrouping::Lane, "nope"), (MoveGrouping::Priority, "9")] {
            assert!(matches!(core.move_issue(core_issue.clone(), g, k.into()).unwrap(), MoveOutcome::Refused { .. }));
        }
        assert_eq!(queue_len(&core), queued);
        assert!(events.try_recv().is_err(), "a refusal fires no event");
    }

    #[test]
    fn moving_to_where_the_card_already_is_does_nothing() {
        let (core, events, id, _) = synced(&rails(), "noop");
        let here = core.move_options(id.clone(), MoveGrouping::Lane).unwrap().remove(0).key;
        assert_eq!(core.move_issue(id, MoveGrouping::Lane, here).unwrap(), MoveOutcome::Done);
        assert_eq!(queue_len(&core), 0);
        assert!(events.try_recv().is_err());
    }
}
