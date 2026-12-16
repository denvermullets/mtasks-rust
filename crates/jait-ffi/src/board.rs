//! The board screen query (JRAN-44): a team's issues as ordered groups of
//! formatted cards. The grouping, ordering and filtering are `jait_core::display`,
//! the same code the desktop board runs; Kotlin only pages through the result.
//!
//! JRAN-48: the app passes the phone's display options and a search text in.
//! JRAN-51: `my_issues` is the same query over every team
//! (`jait_data::db::board::BoardData::for_all_teams`).

use jait_core::display::{CardProperty, CompletedWithin, DisplayOptions, Filters, GroupBy, OrderBy};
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

/// What the board is grouped by; decides the pager's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BoardGroupBy {
    Status,
    Priority,
    Assignee,
    Project,
    Label,
    /// Parent issue.
    Parent,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BoardOrderBy {
    /// The database's order (priority, then creation).
    Manual,
    Priority,
    DueDate,
    Created,
    Updated,
}

/// With "show completed" off, completed issues newer than this still show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BoardCompletedWithin {
    Nothing,
    Day,
    Week,
    Month,
}

/// An optional piece of a card (the title is always there).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BoardProperty {
    Id,
    Priority,
    Labels,
    Assignee,
    Project,
    DueDate,
    Status,
    Estimate,
    Created,
    Updated,
}

/// Filters: an issue shows when it matches every non-empty list, and within a
/// list when it matches any value. Values are local ids (lane, member, label,
/// project) or the priority number as a string ("0".."4"); "" means none
/// (unassigned, no project, no label).
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct BoardFilters {
    pub assignees: Vec<String>,
    pub priorities: Vec<String>,
    pub labels: Vec<String>,
    pub statuses: Vec<String>,
    pub projects: Vec<String>,
}

/// The display options a phone board keeps (ADR 0018). View mode, sub-groups,
/// empty groups and the dependency overlay don't exist on the phone.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BoardOptions {
    pub group_by: BoardGroupBy,
    pub order_by: BoardOrderBy,
    pub show_completed: bool,
    pub completed_within: BoardCompletedWithin,
    pub properties: Vec<BoardProperty>,
    pub filters: BoardFilters,
}

impl Default for BoardOptions {
    /// What `team_board` used before options could be passed.
    fn default() -> Self {
        data::default_options().into_board_options()
    }
}

trait IntoBoardOptions {
    fn into_board_options(self) -> BoardOptions;
}

impl IntoBoardOptions for DisplayOptions {
    fn into_board_options(self) -> BoardOptions {
        BoardOptions {
            group_by: match self.group_by {
                GroupBy::Status => BoardGroupBy::Status,
                GroupBy::Priority => BoardGroupBy::Priority,
                GroupBy::Assignee => BoardGroupBy::Assignee,
                GroupBy::Project => BoardGroupBy::Project,
                GroupBy::Label => BoardGroupBy::Label,
                GroupBy::Parent => BoardGroupBy::Parent,
                GroupBy::None => BoardGroupBy::None,
            },
            order_by: match self.order_by {
                OrderBy::Manual => BoardOrderBy::Manual,
                OrderBy::Priority => BoardOrderBy::Priority,
                OrderBy::DueDate => BoardOrderBy::DueDate,
                OrderBy::Created => BoardOrderBy::Created,
                OrderBy::Updated => BoardOrderBy::Updated,
            },
            show_completed: self.show_completed,
            completed_within: match self.completed_within {
                CompletedWithin::Nothing => BoardCompletedWithin::Nothing,
                CompletedWithin::Day => BoardCompletedWithin::Day,
                CompletedWithin::Week => BoardCompletedWithin::Week,
                CompletedWithin::Month => BoardCompletedWithin::Month,
            },
            properties: self
                .properties
                .into_iter()
                .map(|p| match p {
                    CardProperty::Id => BoardProperty::Id,
                    CardProperty::Priority => BoardProperty::Priority,
                    CardProperty::Labels => BoardProperty::Labels,
                    CardProperty::Assignee => BoardProperty::Assignee,
                    CardProperty::Project => BoardProperty::Project,
                    CardProperty::DueDate => BoardProperty::DueDate,
                    CardProperty::Status => BoardProperty::Status,
                    CardProperty::Estimate => BoardProperty::Estimate,
                    CardProperty::Created => BoardProperty::Created,
                    CardProperty::Updated => BoardProperty::Updated,
                })
                .collect(),
            filters: BoardFilters::default(),
        }
    }
}

impl BoardOptions {
    /// The core's own options and filters for these phone options. Everything the
    /// phone has no setting for stays at the phone default.
    pub(crate) fn to_core(&self) -> (DisplayOptions, Filters) {
        let opts = DisplayOptions {
            group_by: match self.group_by {
                BoardGroupBy::Status => GroupBy::Status,
                BoardGroupBy::Priority => GroupBy::Priority,
                BoardGroupBy::Assignee => GroupBy::Assignee,
                BoardGroupBy::Project => GroupBy::Project,
                BoardGroupBy::Label => GroupBy::Label,
                BoardGroupBy::Parent => GroupBy::Parent,
                BoardGroupBy::None => GroupBy::None,
            },
            order_by: match self.order_by {
                BoardOrderBy::Manual => OrderBy::Manual,
                BoardOrderBy::Priority => OrderBy::Priority,
                BoardOrderBy::DueDate => OrderBy::DueDate,
                BoardOrderBy::Created => OrderBy::Created,
                BoardOrderBy::Updated => OrderBy::Updated,
            },
            show_completed: self.show_completed,
            completed_within: match self.completed_within {
                BoardCompletedWithin::Nothing => CompletedWithin::Nothing,
                BoardCompletedWithin::Day => CompletedWithin::Day,
                BoardCompletedWithin::Week => CompletedWithin::Week,
                BoardCompletedWithin::Month => CompletedWithin::Month,
            },
            properties: self
                .properties
                .iter()
                .map(|p| match p {
                    BoardProperty::Id => CardProperty::Id,
                    BoardProperty::Priority => CardProperty::Priority,
                    BoardProperty::Labels => CardProperty::Labels,
                    BoardProperty::Assignee => CardProperty::Assignee,
                    BoardProperty::Project => CardProperty::Project,
                    BoardProperty::DueDate => CardProperty::DueDate,
                    BoardProperty::Status => CardProperty::Status,
                    BoardProperty::Estimate => CardProperty::Estimate,
                    BoardProperty::Created => CardProperty::Created,
                    BoardProperty::Updated => CardProperty::Updated,
                })
                .collect(),
            ..data::default_options()
        };
        let f = &self.filters;
        let filters = Filters {
            assignees: f.assignees.clone(),
            creators: Vec::new(),
            priorities: f.priorities.clone(),
            labels: f.labels.clone(),
            statuses: f.statuses.clone(),
            projects: f.projects.clone(),
        };
        (opts, filters)
    }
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
    /// A team's board under the phone's display options, narrowed by `search`
    /// (title or identifier, case-insensitive; "" shows everything). Groups,
    /// ordering, completed handling and filters are the desktop's own evaluation;
    /// a group's `count` is its cards after the filters and the search.
    /// `BoardOptions::default()` in Kotlin terms: by lane, completed hidden.
    /// `team_id` is `TeamListItem.id`. Null when the team isn't known (never
    /// synced, or purged).
    ///
    /// Synchronous blocking SQLite read: call off the main thread. Re-run it when
    /// a change event names `EntityKind.Issue`, `Lane`, `Label`, `Member`,
    /// `Project` or `Team`; don't diff, replace the screen state.
    pub fn team_board(
        &self,
        team_id: String,
        options: BoardOptions,
        search: String,
    ) -> Result<Option<Board>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let (opts, filters) = options.to_core();
        let board = data::team_board(&conn, &team_id, &opts, &filters, &search)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(board.map(Board::from))
    }

    /// A project's issues (every team's, cross-team ones included) under the same
    /// display options and search as `team_board`. Same-named lanes of different
    /// teams share one group. `project_id` is the project's local id (as the
    /// drawer lists it). Null when the project isn't known.
    ///
    /// Synchronous blocking SQLite read: call off the main thread. Re-run it on
    /// the same change events as `team_board`.
    pub fn project_board(
        &self,
        project_id: String,
        options: BoardOptions,
        search: String,
    ) -> Result<Option<Board>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let (opts, filters) = options.to_core();
        let board = data::project_board(&conn, &project_id, &opts, &filters, &search)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(board.map(Board::from))
    }

    /// My Issues: the signed-in user's issues across every team, under the same
    /// display options and search as a team board. Lanes from different teams
    /// merge by name (a group's `key` is then not a lane id, so "Move to" needs
    /// the card's own team lanes) and each card carries its `team_key`. Empty
    /// groups until the phone knows who is signed in (`signIn` + first sync).
    ///
    /// Synchronous blocking SQLite read: call off the main thread. Re-run it on
    /// the same change events as `team_board`.
    pub fn my_issues(&self, options: BoardOptions, search: String) -> Result<Board, CoreError> {
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let me: Option<i64> = rusqlite::OptionalExtension::optional(
            conn.query_row("SELECT user_id FROM session_owner WHERE id = 1", [], |r| r.get(0)),
        )
        .map_err(storage)?;
        let (opts, filters) = options.to_core();
        let board = data::my_issues(&conn, me, &opts, &filters, &search).map_err(storage)?;
        Ok(board.into())
    }

    /// The options a phone board starts with: by lane, in the database's order,
    /// completed hidden, ID/priority/labels/assignee/due date on cards, no filters.
    pub fn default_board_options(&self) -> BoardOptions {
        BoardOptions::default()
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

    // Failure bound only: every wait returns the moment its event or condition arrives. A full
    // pull is ~45 serial requests, so on an oversubscribed machine 10s was too tight.
    const WAIT: Duration = Duration::from_secs(60);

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
        assert!(core.team_board("nope".into(), BoardOptions::default(), String::new()).unwrap().is_none());
    }

    #[test]
    fn lanes_come_in_board_order_with_counts_and_cards_in_desktop_order() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "order");
        let board = core.team_board(team_id.clone(), BoardOptions::default(), String::new()).unwrap().unwrap();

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
        let board = core.team_board(team_id.clone(), BoardOptions::default(), String::new()).unwrap().unwrap();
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
        let board = core.team_board(team_id, BoardOptions::default(), String::new()).unwrap().unwrap();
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

        let board = core.team_board(team_id, BoardOptions::default(), String::new()).unwrap().unwrap();
        assert_eq!(board.groups.iter().map(|g| g.count).collect::<Vec<_>>(), [2, 2, 0]);
        let moved = board.groups[1].cards.iter().find(|c| c.id == echo.id).expect("Echo now in Doing");
        assert!(moved.pending, "the move is queued for sync");
    }

    #[test]
    fn an_issue_edited_on_the_server_fires_an_event_naming_it_after_the_next_pull() {
        let rails = rails_with_board();
        let (core, events, team_id) = core_synced(&rails, "pulled");
        let before = core.team_board(team_id.clone(), BoardOptions::default(), String::new()).unwrap().unwrap();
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
        let after = core.team_board(team_id, BoardOptions::default(), String::new()).unwrap().unwrap();
        assert_eq!(after.groups[1].cards[0].title, "Charlie renamed");
    }

    // ---- JRAN-48: display options and search come from the app ----

    /// The desktop's evaluation for the same options, as (title, issue ids) groups.
    fn desktop(core: &JaitCore, team_id: &str, o: &BoardOptions, search: &str) -> Vec<(String, Vec<String>)> {
        let conn = core.storage().open().unwrap();
        let src = data::BoardData::for_team(&conn, team_id).unwrap().unwrap();
        let (opts, filters) = o.to_core();
        display::build_board(&src.data(), &opts, &filters, &jait_core::search_match::needle(search))
            .iter()
            .map(|c| (c.title.clone(), c.issues.iter().map(|i| i.id.clone()).collect()))
            .collect()
    }

    fn phone(board: &Board) -> Vec<(String, Vec<String>)> {
        board.groups.iter().map(|g| (g.title.clone(), g.cards.iter().map(|c| c.id.clone()).collect())).collect()
    }

    fn with(f: impl FnOnce(&mut BoardOptions)) -> BoardOptions {
        let mut o = BoardOptions::default();
        f(&mut o);
        o
    }

    fn titles(board: &Board) -> Vec<Vec<&str>> {
        board.groups.iter().map(|g| g.cards.iter().map(|c| c.title.as_str()).collect()).collect()
    }

    #[test]
    fn every_grouping_matches_desktop() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "groupings");
        for g in [
            BoardGroupBy::Status, BoardGroupBy::Priority, BoardGroupBy::Assignee, BoardGroupBy::Project,
            BoardGroupBy::Label, BoardGroupBy::Parent, BoardGroupBy::None,
        ] {
            let o = with(|o| { o.group_by = g; o.show_completed = true; });
            let board = core.team_board(team_id.clone(), o.clone(), String::new()).unwrap().unwrap();
            assert_eq!(phone(&board), desktop(&core, &team_id, &o, ""), "{g:?}");
            assert!(board.groups.iter().all(|g| g.count as usize == g.cards.len()));
        }
        // Spot check: by priority the urgent page holds Bravo and Echo.
        let o = with(|o| o.group_by = BoardGroupBy::Priority);
        let board = core.team_board(team_id, o, String::new()).unwrap().unwrap();
        let urgent = board.groups.iter().find(|g| g.title == "Urgent").unwrap();
        assert_eq!(urgent.cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Bravo", "Echo"]);
    }

    #[test]
    fn every_ordering_matches_desktop() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "orderings");
        for ob in [BoardOrderBy::Manual, BoardOrderBy::Priority, BoardOrderBy::DueDate, BoardOrderBy::Created, BoardOrderBy::Updated] {
            let o = with(|o| { o.order_by = ob; o.group_by = BoardGroupBy::None; o.show_completed = true; });
            let board = core.team_board(team_id.clone(), o.clone(), String::new()).unwrap().unwrap();
            assert_eq!(phone(&board), desktop(&core, &team_id, &o, ""), "{ob:?}");
        }
        let o = with(|o| { o.order_by = BoardOrderBy::DueDate; o.group_by = BoardGroupBy::None; });
        let board = core.team_board(team_id, o, String::new()).unwrap().unwrap();
        // Dated issues first (Alpha is the only one left with a date), others after.
        assert_eq!(board.groups[0].cards[0].title, "Alpha");
    }

    #[test]
    fn the_completed_toggle_shows_and_hides_completed_issues() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "completed-toggle");
        let hidden = core.team_board(team_id.clone(), BoardOptions::default(), String::new()).unwrap().unwrap();
        assert_eq!(titles(&hidden)[2], Vec::<&str>::new());
        let o = with(|o| o.show_completed = true);
        let shown = core.team_board(team_id.clone(), o.clone(), String::new()).unwrap().unwrap();
        assert_eq!(titles(&shown)[2], ["Delta"]);
        assert_eq!(phone(&shown), desktop(&core, &team_id, &o, ""));
    }

    #[test]
    fn card_properties_follow_the_options() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "properties");
        let o = with(|o| o.properties = vec![BoardProperty::Status, BoardProperty::Created]);
        let board = core.team_board(team_id, o, String::new()).unwrap().unwrap();
        let alpha = board.groups[0].cards.iter().find(|c| c.title == "Alpha").unwrap();
        assert_eq!(alpha.status.as_deref(), Some("Backlog"));
        assert!(alpha.created_at.is_some());
        assert!(alpha.key.is_none() && alpha.assignee.is_none() && alpha.priority.is_none() && alpha.labels.is_empty());
    }

    #[test]
    fn each_filter_matches_desktop_and_narrows() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "filters");
        let conn = core.storage().open().unwrap();
        let ada = jait_data::db::queries::members_for_team(&conn, &team_id).unwrap()[0].id.clone();
        let bug = jait_data::db::queries::labels_for_team(&conn, &team_id).unwrap()[0].id.clone();
        let doing = jait_data::db::queries::lanes_for_team(&conn, &team_id)
            .unwrap().into_iter().find(|l| l.name == "Doing").unwrap().id;
        drop(conn);
        let cases: Vec<(&str, BoardFilters, Vec<&str>)> = vec![
            ("assignee", BoardFilters { assignees: vec![ada.clone()], ..Default::default() }, vec!["Alpha"]),
            ("unassigned", BoardFilters { assignees: vec![String::new()], ..Default::default() }, vec!["Bravo", "Charlie", "Echo"]),
            ("priority", BoardFilters { priorities: vec!["0".into()], ..Default::default() }, vec!["Bravo", "Echo"]),
            ("label", BoardFilters { labels: vec![bug], ..Default::default() }, vec!["Alpha"]),
            ("status", BoardFilters { statuses: vec![doing], ..Default::default() }, vec!["Charlie"]),
            ("no project", BoardFilters { projects: vec![String::new()], ..Default::default() }, vec!["Alpha", "Bravo", "Charlie", "Echo"]),
        ];
        for (name, f, expect) in cases {
            let o = with(|o| { o.group_by = BoardGroupBy::None; o.filters = f; });
            let board = core.team_board(team_id.clone(), o.clone(), String::new()).unwrap().unwrap();
            let mut got: Vec<&str> = board.groups.iter().flat_map(|g| g.cards.iter().map(|c| c.title.as_str())).collect();
            got.sort();
            assert_eq!(got, expect, "{name}");
            assert_eq!(phone(&board), desktop(&core, &team_id, &o, ""), "{name}");
        }
    }

    #[test]
    fn search_narrows_cards_across_groups_and_counts_follow() {
        let rails = rails_with_board();
        let (core, _e, team_id) = core_synced(&rails, "search");
        // "a" is in Alpha, Bravo, Charlie, Delta(hidden), Echo? No: Echo has none.
        let board = core.team_board(team_id.clone(), BoardOptions::default(), "  ALPHA ".into()).unwrap().unwrap();
        assert_eq!(titles(&board), [vec!["Alpha"], vec![], vec![]]);
        assert_eq!(board.groups.iter().map(|g| g.count).collect::<Vec<_>>(), [1, 0, 0]);

        // Across groups, and by identifier.
        let board = core.team_board(team_id.clone(), BoardOptions::default(), "ar".into()).unwrap().unwrap();
        assert_eq!(titles(&board), [vec![], vec!["Charlie"], vec![]]);
        let board = core.team_board(team_id.clone(), BoardOptions::default(), "cor-5".into()).unwrap().unwrap();
        assert_eq!(titles(&board), [vec!["Echo"], vec![], vec![]]);

        // Search composes with grouping and filters, and matches desktop.
        let o = with(|o| { o.group_by = BoardGroupBy::Priority; o.filters.priorities = vec!["0".into()]; });
        let board = core.team_board(team_id.clone(), o.clone(), "o".into()).unwrap().unwrap();
        assert_eq!(phone(&board), desktop(&core, &team_id, &o, "o"));
        assert_eq!(board.groups.iter().map(|g| g.count).sum::<u32>(), 2); // Bravo, Echo
        let board = core.team_board(team_id, BoardOptions::default(), "zzz".into()).unwrap().unwrap();
        assert!(board.groups.iter().all(|g| g.count == 0));
    }

    // ---- JRAN-102: a project's issues, same options and search ----

    fn project_json(id: i64, name: &str) -> serde_json::Value {
        json!({
            "id": id, "name": name, "description": null, "status": "started", "priority": "no_priority",
            "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
            "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
            "behind_schedule": false, "roadmap_commitment": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    /// The team board fixture plus project Launch (31) on COR holding Alpha, Charlie and
    /// the completed Delta, and a second team OTH whose Foxtrot also sits in Launch
    /// (a cross-team issue). Bravo, Echo and OTH's Golf are in no project.
    fn rails_with_projects() -> FakeRails {
        let rails = rails_with_board();
        let launch = json!({"id": 31, "name": "Launch"});
        let mut issues = vec![];
        for (id, n, title, prio, lane) in [
            (21, 1, "Alpha", "low", (11, "Backlog")),
            (22, 2, "Bravo", "urgent", (11, "Backlog")),
            (23, 3, "Charlie", "high", (12, "Doing")),
            (24, 4, "Delta", "medium", (13, "Done")),
            (25, 5, "Echo", "urgent", (11, "Backlog")),
        ] {
            let mut i = issue(id, n, title, prio, lane);
            if matches!(title, "Alpha" | "Charlie" | "Delta") {
                i["project"] = launch.clone();
            }
            if title == "Alpha" {
                i["assignee"] = json!({"id": 71, "name": "Ada Lovelace"});
                i["labels"] = json!([{"id": 81, "name": "bug", "color": "#EF4444"}]);
                i["due_date"] = json!("2020-01-15");
            }
            if title == "Delta" {
                i["completed_at"] = json!("2026-01-05T00:00:00.000Z");
            }
            issues.push(i);
        }
        rails.json("GET", "/api/v1/teams/5/issues", json!(issues));
        rails.json("GET", "/api/v1/teams/5/projects", json!([project_json(31, "Launch")]));
        rails.json("GET", "/api/v1/teams/5/projects/31", project_json(31, "Launch"));

        rails.json(
            "GET",
            "/api/v1/teams",
            json!([
                {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
                {"id": 6, "name": "Other", "identifier": "OTH", "role": "owner"},
            ]),
        );
        rails.json("GET", "/api/v1/teams/6/lanes", json!([
            {"id": 61, "name": "backlog", "color": "#6B7280", "position": 0, "category": "backlog"},
        ]));
        rails.json("GET", "/api/v1/teams/6/members", json!([]));
        rails.json("GET", "/api/v1/teams/6/labels", json!([]));
        rails.json("GET", "/api/v1/teams/6/projects", json!([]));
        let oth = |id: i64, n: i64, title: &str, project: bool| {
            let mut i = issue(id, n, title, "medium", (61, "backlog"));
            i["identifier"] = json!(format!("OTH-{n}"));
            if project {
                i["project"] = json!({"id": 31, "name": "Launch"});
            }
            i
        };
        rails.json("GET", "/api/v1/teams/6/issues", json!([oth(41, 1, "Foxtrot", true), oth(42, 2, "Golf", false)]));
        rails
    }

    fn launch_id(core: &JaitCore) -> String {
        let conn = core.storage().open().unwrap();
        jait_data::db::queries::find_project_by_remote_id(&conn, 31).unwrap().unwrap().id
    }

    fn all_titles(board: &Board) -> Vec<&str> {
        let mut v: Vec<&str> = board.groups.iter().flat_map(|g| g.cards.iter().map(|c| c.title.as_str())).collect();
        v.sort();
        v
    }

    #[test]
    fn an_unknown_project_has_no_board() {
        let rails = rails_with_projects();
        let (core, _e, _t) = core_synced(&rails, "proj-unknown");
        assert_eq!(core.project_board("nope".into(), BoardOptions::default(), String::new()).unwrap(), None);
    }

    #[test]
    fn only_the_projects_issues_appear_cross_team_ones_included() {
        let rails = rails_with_projects();
        let (core, _e, _t) = core_synced(&rails, "proj-scope");
        let pid = launch_id(&core);
        let o = with(|o| { o.show_completed = true; o.group_by = BoardGroupBy::None; });
        let board = core.project_board(pid.clone(), o, String::new()).unwrap().unwrap();
        assert_eq!(all_titles(&board), ["Alpha", "Charlie", "Delta", "Foxtrot"]);
        let fox = board.groups.iter().flat_map(|g| &g.cards).find(|c| c.title == "Foxtrot").unwrap();
        assert_eq!(fox.key.as_deref(), Some("OTH-1"));
        assert_eq!(fox.team_key, "OTH");

        // Same-named lanes of the two teams share one page; completed is hidden by default.
        let board = core.project_board(pid, BoardOptions::default(), String::new()).unwrap().unwrap();
        assert_eq!(all_titles(&board), ["Alpha", "Charlie", "Foxtrot"]);
        let backlog = board.groups.iter().find(|g| g.title.eq_ignore_ascii_case("backlog")).unwrap();
        assert_eq!(backlog.cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Alpha", "Foxtrot"]); // home team first, then other teams (as on desktop)
        assert_eq!(board.groups.iter().filter(|g| g.title.eq_ignore_ascii_case("backlog")).count(), 1);
    }

    #[test]
    fn options_and_search_behave_as_on_the_team_board() {
        let rails = rails_with_projects();
        let (core, _e, _t) = core_synced(&rails, "proj-options");
        let pid = launch_id(&core);
        let conn = core.storage().open().unwrap();
        let src = data::BoardData::for_project(&conn, &pid).unwrap().unwrap();
        drop(conn);
        let desk = |o: &BoardOptions, s: &str| -> Vec<(String, Vec<String>)> {
            let (opts, filters) = o.to_core();
            display::build_board(&src.data(), &opts, &filters, &jait_core::search_match::needle(s))
                .iter()
                .map(|c| (c.title.clone(), c.issues.iter().map(|i| i.id.clone()).collect()))
                .collect()
        };
        for g in [BoardGroupBy::Status, BoardGroupBy::Priority, BoardGroupBy::Assignee, BoardGroupBy::Label, BoardGroupBy::None] {
            for ob in [BoardOrderBy::Manual, BoardOrderBy::Priority, BoardOrderBy::DueDate, BoardOrderBy::Created, BoardOrderBy::Updated] {
                let o = with(|o| { o.group_by = g; o.order_by = ob; o.show_completed = true; });
                let board = core.project_board(pid.clone(), o.clone(), String::new()).unwrap().unwrap();
                assert_eq!(phone(&board), desk(&o, ""), "{g:?}/{ob:?}");
            }
        }
        // Filters narrow within the project.
        let o = with(|o| { o.group_by = BoardGroupBy::None; o.filters.priorities = vec!["2".into(), "3".into()]; o.show_completed = true; });
        let board = core.project_board(pid.clone(), o.clone(), String::new()).unwrap().unwrap();
        assert_eq!(phone(&board), desk(&o, ""));
        // Medium (2) and low (3): Charlie is high, so it drops out.
        assert_eq!(all_titles(&board), ["Alpha", "Delta", "Foxtrot"]);
        // Search by title and by identifier; counts follow.
        let o = BoardOptions::default();
        let board = core.project_board(pid.clone(), o.clone(), " FOX ".into()).unwrap().unwrap();
        assert_eq!(all_titles(&board), ["Foxtrot"]);
        assert_eq!(board.groups.iter().map(|g| g.count).sum::<u32>(), 1);
        let board = core.project_board(pid.clone(), o.clone(), "cor-2".into()).unwrap().unwrap();
        assert!(all_titles(&board).is_empty(), "Bravo is not in the project");
        let board = core.project_board(pid, o.clone(), "cor-3".into()).unwrap().unwrap();
        assert_eq!(all_titles(&board), ["Charlie"]);
    }

    // ---- JRAN-51: My Issues ----

    /// Two teams, each with a "Todo" lane (team 6's is out of order and spelled
    /// "todo"), plus "Done". User 7 (the fake `/me`) is a member of both and holds
    /// three issues; Ada (71) holds one more, which must not show.
    fn rails_with_two_teams() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 6, "name": "Web", "identifier": "WEB", "role": "owner"},
        ]));
        for (team, todo, done, doing) in [(5, 11, 12, 15), (6, 21, 22, 25)] {
            rails.json("GET", &format!("/api/v1/teams/{team}/lanes"), json!([
                {"id": done, "name": "Done", "color": "#10B981", "position": 2, "category": "completed"},
                {"id": todo, "name": if team == 5 { "Todo" } else { "todo" }, "color": "#6B7280", "position": 0, "category": "unstarted"},
                {"id": doing, "name": "Doing", "color": "#3B82F6", "position": 1, "category": "started"},
            ]));
            rails.json("GET", &format!("/api/v1/teams/{team}/members"), json!([
                {"id": 7, "name": "Fake User", "email": "fake@example.com"},
                {"id": 71, "name": "Ada Lovelace", "email": "ada@example.com"},
            ]));
            rails.json("GET", &format!("/api/v1/teams/{team}/labels"), json!([]));
        }
        let mine = |id: i64, key: &str, title: &str, prio: &str, lane: (i64, &str), who: (i64, &str)| {
            let mut i = issue(id, 1, title, prio, lane);
            i["identifier"] = json!(key);
            i["assignee"] = json!({"id": who.0, "name": who.1});
            i
        };
        let fake = (7, "Fake User");
        rails.json("GET", "/api/v1/teams/5/issues", json!([
            mine(31, "COR-1", "Core todo", "low", (11, "Todo"), fake),
            mine(32, "COR-2", "Core doing", "high", (15, "Doing"), fake),
            mine(33, "COR-3", "Ada's", "urgent", (11, "Todo"), (71, "Ada Lovelace")),
        ]));
        let mut done = mine(43, "WEB-2", "Web done", "medium", (22, "Done"), fake);
        done["completed_at"] = json!("2026-01-05T00:00:00.000Z");
        rails.json("GET", "/api/v1/teams/6/issues", json!([
            mine(41, "WEB-1", "Web todo", "urgent", (21, "todo"), fake),
            done,
        ]));
        rails
    }

    fn core_signed_in(rails: &FakeRails, tag: &str) -> Arc<JaitCore> {
        let dir = std::env::temp_dir().join(format!("jait-ffi-myissues-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        let events = listen(&core);
        core.sign_in(rails.base_url().to_string(), "tok".into(), false).unwrap();
        core.start_sync().unwrap();
        // The cycle reports its changes once, when finished: wait for that event, not for rows.
        loop {
            let changes = events.recv_timeout(WAIT).expect("the first pull's change event");
            if changes.iter().any(|c| c.kind == EntityKind::Issue) {
                break;
            }
        }
        core.stop_sync();
        core
    }

    #[test]
    fn my_issues_merges_same_named_lanes_and_cards_carry_team_keys() {
        let rails = rails_with_two_teams();
        let core = core_signed_in(&rails, "merge");
        let board = core.my_issues(BoardOptions::default(), String::new()).unwrap();

        let names: Vec<&str> = board.groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(names.iter().filter(|n| n.eq_ignore_ascii_case("todo")).count(), 1, "{names:?}");
        let todo = board.groups.iter().find(|g| g.title.eq_ignore_ascii_case("todo")).unwrap();
        assert_eq!(todo.count, 2);
        let mut keys: Vec<(&str, &str)> = todo.cards.iter().map(|c| (c.team_key.as_str(), c.title.as_str())).collect();
        keys.sort();
        assert_eq!(keys, [("COR", "Core todo"), ("WEB", "Web todo")]);
        assert_eq!(todo.cards.iter().filter_map(|c| c.key.as_deref()).count(), 2);
        // Only my issues; the completed one is hidden by default.
        assert_eq!(all_titles(&board), ["Core doing", "Core todo", "Web todo"]);
        assert!(board.groups.iter().all(|g| g.count as usize == g.cards.len()));
    }

    #[test]
    fn my_issues_options_and_search_behave_as_on_a_team_board() {
        let rails = rails_with_two_teams();
        let core = core_signed_in(&rails, "options");

        let o = with(|o| o.show_completed = true);
        assert_eq!(all_titles(&core.my_issues(o, String::new()).unwrap()), ["Core doing", "Core todo", "Web done", "Web todo"]);

        let o = with(|o| o.group_by = BoardGroupBy::Priority);
        let board = core.my_issues(o, String::new()).unwrap();
        let urgent = board.groups.iter().find(|g| g.title == "Urgent").unwrap();
        assert_eq!(urgent.cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Web todo"]);

        let o = with(|o| o.properties = vec![BoardProperty::Status]);
        let board = core.my_issues(o, String::new()).unwrap();
        let card = board.groups.iter().flat_map(|g| &g.cards).find(|c| c.title == "Core doing").unwrap();
        assert_eq!(card.status.as_deref(), Some("Doing"));
        assert!(card.key.is_none() && card.priority.is_none());
        assert_eq!(card.team_key, "COR");

        // Search by title and by identifier, across teams.
        let board = core.my_issues(BoardOptions::default(), "web-1".into()).unwrap();
        assert_eq!(all_titles(&board), ["Web todo"]);
        let board = core.my_issues(BoardOptions::default(), "todo".into()).unwrap();
        assert_eq!(all_titles(&board), ["Core todo", "Web todo"]);

        // A status filter naming one team's "Todo" lane keeps the other team's too.
        let conn = core.storage().open().unwrap();
        let core_todo = jait_data::db::queries::all_teams(&conn).unwrap().into_iter().find(|t| t.identifier == "COR").unwrap();
        let lane = jait_data::db::queries::lanes_for_team(&conn, &core_todo.id).unwrap().into_iter().find(|l| l.name == "Todo").unwrap();
        drop(conn);
        let o = with(|o| o.filters.statuses = vec![lane.id]);
        assert_eq!(all_titles(&core.my_issues(o, String::new()).unwrap()), ["Core todo", "Web todo"]);
    }

    #[test]
    fn my_issues_is_empty_before_the_phone_knows_who_you_are() {
        let rails = rails_with_two_teams();
        let (core, _e, _t) = core_synced(&rails, "no-owner"); // set_credentials: no session owner
        let board = core.my_issues(BoardOptions::default(), String::new()).unwrap();
        assert!(board.groups.iter().all(|g| g.cards.is_empty()));
    }
}
