//! The board screen query (JRAN-44): a team's issues as ordered groups of
//! formatted cards. The grouping, ordering and filtering are `jait_core::display`,
//! the same code the desktop board runs; Kotlin only pages through the result.
//!
//! JRAN-48 (full display options + search) and JRAN-51 (My Issues) extend this
//! module: they pass options in and load other data, through
//! `jait_data::db::board::{BoardData, render}`.

use jait_core::display::Filters;
use jait_core::lane_icon::LaneIcon;
use jait_data::db::board as data;

use crate::{CoreError, JaitCore};

/// Which lane-category icon a group shows (from the lane's workflow category).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GroupIcon {
    Backlog,
    Unstarted,
    Started,
    Completed,
    Canceled,
    /// A lane with no category (or a group that isn't a lane).
    Plain,
}

impl From<LaneIcon> for GroupIcon {
    fn from(i: LaneIcon) -> Self {
        match i {
            LaneIcon::Backlog => GroupIcon::Backlog,
            LaneIcon::Unstarted => GroupIcon::Unstarted,
            LaneIcon::Started => GroupIcon::Started,
            LaneIcon::Completed => GroupIcon::Completed,
            LaneIcon::Canceled => GroupIcon::Canceled,
            LaneIcon::Plain => GroupIcon::Plain,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BoardCardLabel {
    pub name: String,
    /// "#RRGGBB" as Rails sends it, or null.
    pub color: Option<String>,
}

/// One card. Properties the display options hide come back null/empty.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BoardCard {
    /// Local issue id: what `EntityChange.ids` (EntityKind.Issue) and commands use.
    pub id: String,
    /// The issue's team key, e.g. "COR" (My Issues shows it on every card).
    pub team_key: String,
    /// "COR-12"; null when the ID property is off or the issue has no number yet.
    pub key: Option<String>,
    pub title: String,
    /// 0 Urgent .. 3 Low, 4 No priority.
    pub priority: Option<i32>,
    pub priority_label: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<BoardCardLabel>,
    pub project: Option<String>,
    /// Ready to show, e.g. "Jul 6".
    pub due: Option<String>,
    /// The due date has passed and the issue isn't completed.
    pub due_overdue: bool,
    /// The lane name (only when the Status property is on).
    pub status: Option<String>,
    pub estimate: Option<f64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// An edit to this issue hasn't reached the server yet (the hourglass badge).
    pub pending: bool,
}

/// One page of the lane pager.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BoardGroup {
    /// Stable id of the group: the lane's local id when grouped by lane. Use it
    /// for the pager's remembered position and for "Move to".
    pub key: String,
    pub title: String,
    /// Set when the group is a lane.
    pub icon: Option<GroupIcon>,
    /// Cards in the group (equals `cards.len()`).
    pub count: u32,
    pub cards: Vec<BoardCard>,
}

/// A board: groups in board order, cards in display order.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Board {
    pub groups: Vec<BoardGroup>,
}

impl From<data::Board> for Board {
    fn from(b: data::Board) -> Self {
        Board {
            groups: b
                .groups
                .into_iter()
                .map(|g| BoardGroup {
                    key: g.key,
                    title: g.title,
                    icon: g.icon.map(Into::into),
                    count: g.count as u32,
                    cards: g
                        .cards
                        .into_iter()
                        .map(|c| BoardCard {
                            id: c.id,
                            team_key: c.team_key,
                            key: c.key,
                            title: c.title,
                            priority: c.priority,
                            priority_label: c.priority_label,
                            assignee: c.assignee,
                            labels: c
                                .labels
                                .into_iter()
                                .map(|l| BoardCardLabel { name: l.name, color: l.color })
                                .collect(),
                            project: c.project,
                            due: c.due,
                            due_overdue: c.due_overdue,
                            status: c.status,
                            estimate: c.estimate,
                            created_at: c.created_at,
                            updated_at: c.updated_at,
                            pending: c.pending,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// A team's board under the phone's default display options: grouped by lane
    /// in board order, completed and canceled issues hidden, cards in the
    /// database's order. `team_id` is `TeamListItem.id`. Null when the team isn't
    /// known (never synced, or purged).
    ///
    /// Synchronous blocking SQLite read: call off the main thread. Re-run it when
    /// a change event names `EntityKind.Issue`, `Lane`, `Label`, `Member`,
    /// `Project` or `Team`; don't diff, replace the screen state.
    pub fn team_board(&self, team_id: String) -> Result<Option<Board>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let board = data::team_board(&conn, &team_id, &data::default_options(), &Filters::default(), "")
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(board.map(Board::from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeListener, EntityChange, EntityKind};
    use jait_core::display;
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(10);

    struct Recorder(Mutex<Sender<Vec<EntityChange>>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let _ = self.0.lock().unwrap().send(changes);
        }
    }

    fn listen(core: &JaitCore) -> Receiver<Vec<EntityChange>> {
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        rx
    }

    fn issue(id: i64, n: i64, title: &str, priority: &str, lane: (i64, &str)) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("COR-{n}"), "title": title, "priority": priority,
            "estimate": null, "due_date": null,
            "lane": {"id": lane.0, "name": lane.1},
            "assignee": null, "creator": null, "project": null, "labels": [],
            "created_at": format!("2026-01-0{n}T00:00:00.000Z"),
            "updated_at": format!("2026-01-0{n}T00:00:00.000Z"),
        })
    }

    /// Lanes Backlog(0), Doing(1), Done(2); six issues across them, one completed.
    fn rails_with_board() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]));
        rails.json(
            "GET",
            "/api/v1/teams/5/lanes",
            json!([
                // Out of position order on purpose: the board must sort them.
                {"id": 13, "name": "Done", "color": "#10B981", "position": 2, "category": "completed"},
                {"id": 11, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"},
                {"id": 12, "name": "Doing", "color": "#3B82F6", "position": 1, "category": "started"},
            ]),
        );
        rails.json("GET", "/api/v1/teams/5/members", json!([{"id": 71, "name": "Ada Lovelace", "email": "ada@example.com"}]));
        rails.json("GET", "/api/v1/teams/5/labels", json!([{"id": 81, "name": "bug", "color": "#EF4444"}]));
        let mut a = issue(21, 1, "Alpha", "low", (11, "Backlog"));
        a["assignee"] = json!({"id": 71, "name": "Ada Lovelace"});
        a["labels"] = json!([{"id": 81, "name": "bug", "color": "#EF4444"}]);
        a["due_date"] = json!("2020-01-15");
        let b = issue(22, 2, "Bravo", "urgent", (11, "Backlog"));
        let c = issue(23, 3, "Charlie", "high", (12, "Doing"));
        let mut d = issue(24, 4, "Delta", "medium", (13, "Done"));
        d["completed_at"] = json!("2026-01-05T00:00:00.000Z");
        d["due_date"] = json!("2020-01-01");
        let e = issue(25, 5, "Echo", "urgent", (11, "Backlog"));
        rails.json("GET", "/api/v1/teams/5/issues", json!([a, b, c, d, e]));
        rails
    }

    fn core_synced(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, Receiver<Vec<EntityChange>>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-board-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        let events = listen(&core);
        core.start_sync().unwrap();
        events.recv_timeout(WAIT).expect("first pull");
        core.stop_sync();
        std::thread::sleep(Duration::from_millis(100));
        while events.try_recv().is_ok() {}
        let team_id = core.team_list().unwrap()[0].id.clone();
        (core, events, team_id)
    }

    #[test]
    fn an_unknown_team_has_no_board() {
        let rails = rails_with_board();
        let (core, _e, _t) = core_synced(&rails, "unknown");
        assert!(core.team_board("nope".into()).unwrap().is_none());
    }

    #[test]
    fn lanes_come_in_board_order_with_counts_and_cards_in_desktop_order() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "order");
        let board = core.team_board(team_id.clone()).unwrap().unwrap();

        // Lanes by position, whatever order Rails listed them.
        assert_eq!(board.groups.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["Backlog", "Doing", "Done"]);
        assert_eq!(board.groups.iter().map(|g| g.icon).collect::<Vec<_>>(), [
            Some(GroupIcon::Backlog), Some(GroupIcon::Started), Some(GroupIcon::Completed)
        ]);
        // Completed issue hidden by default; the lane itself stays, empty.
        assert_eq!(board.groups.iter().map(|g| g.count).collect::<Vec<_>>(), [3, 1, 0]);
        // The database order (priority, then creation): Bravo/Echo urgent, then Alpha low.
        let titles: Vec<_> = board.groups[0].cards.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Bravo", "Echo", "Alpha"]);
        assert!(board.groups.iter().all(|g| g.count as usize == g.cards.len()));

        // Same data through the desktop's own evaluation.
        let conn = core.storage().open().unwrap();
        let src = data::BoardData::for_team(&conn, &team_id).unwrap().unwrap();
        let cols = display::build_board(&src.data(), &data::default_options(), &display::Filters::default(), "");
        let desktop: Vec<(String, Vec<String>)> = cols
            .iter()
            .map(|c| (c.title.clone(), c.issues.iter().map(|i| i.id.clone()).collect()))
            .collect();
        let phone: Vec<(String, Vec<String>)> = board
            .groups
            .iter()
            .map(|g| (g.title.clone(), g.cards.iter().map(|c| c.id.clone()).collect()))
            .collect();
        assert_eq!(phone, desktop);
        // Group keys are the lane ids a change event / move command speaks.
        let lane_ids: Vec<String> =
            jait_data::db::queries::lanes_for_team(&conn, &team_id).unwrap().into_iter().map(|l| l.id).collect();
        assert_eq!(board.groups.iter().map(|g| g.key.clone()).collect::<Vec<_>>(), lane_ids);
    }

    #[test]
    fn completed_issues_are_hidden_by_default_as_the_desktop_hides_them() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "completed");
        let board = core.team_board(team_id.clone()).unwrap().unwrap();
        assert!(board.groups.iter().flat_map(|g| &g.cards).all(|c| c.title != "Delta"));
        // Showing them (what B5's option does) brings it back, via the same evaluation.
        let conn = core.storage().open().unwrap();
        let mut opts = data::default_options();
        opts.show_completed = true;
        let all = data::team_board(&conn, &team_id, &opts, &display::Filters::default(), "").unwrap().unwrap();
        assert_eq!(all.groups[2].cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Delta"]);
    }

    #[test]
    fn cards_are_formatted_for_the_screen() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "format");
        let board = core.team_board(team_id).unwrap().unwrap();
        let alpha = board.groups[0].cards.iter().find(|c| c.title == "Alpha").unwrap();
        assert_eq!(alpha.key.as_deref(), Some("COR-1"));
        assert_eq!(alpha.team_key, "COR");
        assert_eq!(alpha.priority, Some(3));
        assert_eq!(alpha.priority_label.as_deref(), Some("Low"));
        assert_eq!(alpha.assignee.as_deref(), Some("Ada Lovelace"));
        assert_eq!(alpha.labels, vec![BoardCardLabel { name: "bug".into(), color: Some("#EF4444".into()) }]);
        assert_eq!(alpha.due.as_deref(), Some("Jan 15"));
        assert!(alpha.due_overdue);
        assert!(!alpha.pending);
        // Properties off by default (project, status, estimate, timestamps) stay empty.
        assert!(alpha.project.is_none() && alpha.status.is_none() && alpha.estimate.is_none());
        assert!(alpha.created_at.is_none() && alpha.updated_at.is_none());
        let bravo = board.groups[0].cards.iter().find(|c| c.title == "Bravo").unwrap();
        assert!(bravo.assignee.is_none() && bravo.labels.is_empty() && bravo.due.is_none() && !bravo.due_overdue);
    }

    #[test]
    fn a_local_change_to_an_issue_names_it_and_the_next_query_shows_it() {
        let rails = rails_with_board();
        let (core, events, team_id) = core_synced(&rails, "event");
        let conn = core.storage().open().unwrap();
        let echo = jait_data::db::queries::issues_for_team(&conn, &team_id)
            .unwrap()
            .into_iter()
            .find(|i| i.title == "Echo")
            .unwrap();
        let doing = jait_data::db::queries::lanes_for_team(&conn, &team_id)
            .unwrap()
            .into_iter()
            .find(|l| l.name == "Doing")
            .unwrap();
        drop(conn);

        core.local_write(
            vec![EntityChange { kind: EntityKind::Issue, ids: vec![echo.id.clone()] }],
            |c| {
                let mut moved = echo.clone();
                moved.lane_id = doing.id.clone();
                jait_data::db::queries::update_issue_queued(c, &moved).map(|_| ())
            },
        )
        .unwrap();
        let changes = events.recv_timeout(WAIT).expect("a change event");
        assert!(changes.iter().any(|c| c.kind == EntityKind::Issue && c.ids == vec![echo.id.clone()]));

        let board = core.team_board(team_id).unwrap().unwrap();
        assert_eq!(board.groups.iter().map(|g| g.count).collect::<Vec<_>>(), [2, 2, 0]);
        let moved = board.groups[1].cards.iter().find(|c| c.id == echo.id).expect("Echo now in Doing");
        assert!(moved.pending, "the move is queued for sync");
    }

    #[test]
    fn an_issue_edited_on_the_server_fires_an_event_naming_it_after_the_next_pull() {
        let rails = rails_with_board();
        let (core, events, team_id) = core_synced(&rails, "pulled");
        let before = core.team_board(team_id.clone()).unwrap().unwrap();
        let charlie_id = before.groups[1].cards[0].id.clone();

        let mut c = issue(23, 3, "Charlie renamed", "high", (12, "Doing"));
        c["updated_at"] = json!("2026-02-01T00:00:00.000Z");
        rails.json("GET", "/api/v1/teams/5/issues", json!([
            issue(21, 1, "Alpha", "low", (11, "Backlog")),
            issue(22, 2, "Bravo", "urgent", (11, "Backlog")),
            c,
            issue(25, 5, "Echo", "urgent", (11, "Backlog")),
        ]));
        core.start_sync().unwrap();
        let changes = events.recv_timeout(WAIT).expect("a change event");
        core.stop_sync();
        let issue_ids = &changes.iter().find(|c| c.kind == EntityKind::Issue).expect("issues changed").ids;
        assert!(issue_ids.contains(&charlie_id));
        let after = core.team_board(team_id).unwrap().unwrap();
        assert_eq!(after.groups[1].cards[0].title, "Charlie renamed");
    }
}
