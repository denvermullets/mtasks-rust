//! The Dashboard screen query (JRAN-106): a Dashboard's groups in order, each
//! with name, color, count and formatted rows, under the phone's filter chip,
//! Mine only and sort. The evaluation is `jait_core::dashboard_eval`, the code
//! desktop runs, so phone and desktop agree (ADR 0021).

use chrono::Local;
use jait_core::dashboard_eval::{Filter, Header, Sort};
use jait_data::db::dashboard_screen as data;
use rusqlite::OptionalExtension;

use crate::{CoreError, JaitCore};

/// The filter chips across the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DashboardFilter {
    DueToday,
    ThisWeek,
    UrgentHigh,
    AllOpen,
}

/// Row order within a group (the Dashboard's ⋮ → Sort).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DashboardSort {
    DueDate,
    Priority,
    /// Recently updated first.
    Updated,
    /// Newest first.
    Created,
}

/// What the phone remembers per Dashboard and passes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct DashboardOptions {
    pub filter: DashboardFilter,
    pub mine_only: bool,
    pub sort: DashboardSort,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DashboardRow {
    /// Local issue id: what `EntityChange.ids` (EntityKind.Issue) speaks.
    pub id: String,
    /// "COR-12"; null before the issue has a number.
    pub key: Option<String>,
    pub title: String,
    /// 0 Urgent .. 3 Low, 4 No priority.
    pub priority: i32,
    pub priority_label: String,
    /// The Lane's name.
    pub lane: String,
    /// Ready to show, as desktop words it: "Today", "Overdue 3d", "Tue Jan 5".
    pub due: Option<String>,
    /// The due date has passed: show it red.
    pub due_overdue: bool,
    pub assignee: Option<String>,
    /// The issue has an unsynced local edit: show the Pending mark.
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DashboardScreenGroup {
    /// Local group id (what the group commands will take).
    pub id: String,
    pub name: String,
    pub description: String,
    /// "#RRGGBB": tint the header with it.
    pub color: String,
    /// Rows under the filter and Mine only (equals `rows.len()`). 0 for an
    /// empty group, which is kept so the screen can say nothing matches.
    pub count: u32,
    pub rows: Vec<DashboardRow>,
    /// The group has no Sources at all.
    pub no_sources: bool,
    /// Every Source is unreachable (archived team, purged project).
    pub inaccessible: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DashboardScreen {
    pub id: String,
    pub name: String,
    /// In the Dashboard's order, none dropped.
    pub groups: Vec<DashboardScreenGroup>,
}

impl From<data::Screen> for DashboardScreen {
    fn from(s: data::Screen) -> Self {
        DashboardScreen {
            id: s.id,
            name: s.name,
            groups: s
                .groups
                .into_iter()
                .map(|g| DashboardScreenGroup {
                    id: g.id,
                    name: g.name,
                    description: g.description,
                    color: g.color,
                    count: g.count as u32,
                    rows: g
                        .rows
                        .into_iter()
                        .map(|r| DashboardRow {
                            id: r.id,
                            key: r.key,
                            title: r.title,
                            priority: r.priority,
                            priority_label: r.priority_label,
                            lane: r.lane,
                            due: r.due,
                            due_overdue: r.due_overdue,
                            assignee: r.assignee,
                            pending: r.pending,
                        })
                        .collect(),
                    no_sources: g.no_sources,
                    inaccessible: g.inaccessible,
                })
                .collect(),
        }
    }
}

impl DashboardOptions {
    fn header(self) -> Header {
        Header {
            filter: match self.filter {
                DashboardFilter::DueToday => Filter::Today,
                DashboardFilter::ThisWeek => Filter::Week,
                DashboardFilter::UrgentHigh => Filter::Hot,
                DashboardFilter::AllOpen => Filter::Open,
            },
            sort: match self.sort {
                DashboardSort::DueDate => Sort::Due,
                DashboardSort::Priority => Sort::Priority,
                DashboardSort::Updated => Sort::Updated,
                DashboardSort::Created => Sort::Created,
            },
            mine: self.mine_only,
            ..Header::default()
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// A Dashboard's groups in order, each with name, color, count and rows,
    /// under `options` (filter chip, Mine only, sort). Desktop's `dashboard_eval`
    /// does the work: Kotlin never groups or sorts. A group with nothing matching
    /// stays, with zero rows. `dashboard_id` is `DrawerDashboard.id`; null when
    /// the Dashboard isn't known (never synced, or deleted elsewhere).
    ///
    /// Synchronous blocking SQLite read: call off the main thread. Re-run it when
    /// a change event names `EntityKind.Dashboard`, `Issue`, `Lane`, `Label`,
    /// `Member`, `Project` or `Team`; replace the screen state, don't diff.
    pub fn dashboard(&self, dashboard_id: String, options: DashboardOptions) -> Result<Option<DashboardScreen>, CoreError> {
        let storage = |e: rusqlite::Error| CoreError::Storage(e.to_string());
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let me: Option<i64> = conn
            .query_row("SELECT user_id FROM session_owner WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(storage)?;
        let Some(d) = data::DashboardData::load(&conn, &dashboard_id).map_err(storage)? else {
            return Ok(None);
        };
        Ok(Some(data::render(&d, options.header(), me, Local::now().date_naive()).into()))
    }

    /// What a Dashboard starts with before the phone remembers anything: Due
    /// today, Mine only off, sorted by due date (desktop's defaults).
    pub fn default_dashboard_options(&self) -> DashboardOptions {
        DashboardOptions { filter: DashboardFilter::DueToday, mine_only: false, sort: DashboardSort::DueDate }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Days, Local};
    use jait_core::dashboard_eval::{self, GroupConfig};
    use jait_data::db::{dashboards, queries};
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::Arc;

    fn day(offset: i64) -> String {
        let t = Local::now().date_naive();
        let d = if offset >= 0 { t + Days::new(offset as u64) } else { t - Days::new((-offset) as u64) };
        d.format("%Y-%m-%d").to_string()
    }

    fn issue(id: i64, n: i64, title: &str, priority: &str, lane: (i64, &str), due: Option<String>, who: Option<(i64, &str)>) -> serde_json::Value {
        json!({
            "id": id, "identifier": format!("COR-{n}"), "title": title, "priority": priority,
            "estimate": null, "due_date": due,
            "lane": {"id": lane.0, "name": lane.1},
            "assignee": who.map(|(i, n)| json!({"id": i, "name": n})),
            "creator": null, "project": null, "labels": [],
            "created_at": format!("2026-01-0{n}T00:00:00.000Z"),
            "updated_at": format!("2026-01-0{}T00:00:00.000Z", 10 - n),
        })
    }

    /// Team COR with lanes Backlog and Done (completed). Me (user 7) and Ada.
    /// A due today urgent (me), B overdue 3d low (Ada), C +3d medium, D +30d high,
    /// E closed urgent due today, F undated no priority.
    /// Dashboard 1 has groups "Work" (team COR, all), "Mine" (team COR, mine),
    /// "Labelled" (a label nothing carries) and "Bare" (no sources).
    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([
            {"id": 11, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"},
            {"id": 13, "name": "Done", "color": "#10B981", "position": 1, "category": "completed"},
        ]));
        rails.json("GET", "/api/v1/teams/5/members", json!([
            {"id": 7, "name": "Me Myself", "email": "me@example.com"},
            {"id": 71, "name": "Ada Lovelace", "email": "ada@example.com"},
        ]));
        rails.json("GET", "/api/v1/teams/5/labels", json!([{"id": 81, "name": "bug", "color": "#EF4444"}]));
        let b = (11, "Backlog");
        rails.json("GET", "/api/v1/teams/5/issues", json!([
            issue(21, 1, "A", "urgent", b, Some(day(0)), Some((7, "Me Myself"))),
            issue(22, 2, "B", "low", b, Some(day(-3)), Some((71, "Ada Lovelace"))),
            issue(23, 3, "C", "medium", b, Some(day(3)), None),
            issue(24, 4, "D", "high", b, Some(day(30)), None),
            issue(25, 5, "E", "urgent", (13, "Done"), Some(day(0)), None),
            issue(26, 6, "F", "no_priority", b, None, None),
        ]));
        let g = |id: i64, name: &str, pos: i64, extra: serde_json::Value| {
            let mut v = json!({"id": id, "name": name, "description": "", "color": "#3B82F6", "position": pos,
                "team_ids": [], "project_ids": [], "label_ids": [], "all_team_ids": [], "all_project_ids": []});
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        rails.json("GET", "/api/v1/dashboards", json!([{
            "id": 1, "name": "Mine", "position": 0, "updated_at": "2026-01-01T00:00:00Z",
            "groups": [
                g(1, "Work", 0, json!({"team_ids": [5], "all_team_ids": [5], "color": "#EF4444"})),
                g(2, "Mine", 1, json!({"team_ids": [5]})),
                g(3, "Labelled", 2, json!({"label_ids": [81]})),
                g(4, "Bare", 3, json!({})),
            ],
        }]));
        rails
    }

    fn core(rails: &FakeRails, tag: &str) -> (Arc<JaitCore>, String) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-dashboard-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.sign_in(rails.base_url().to_string(), "tok".into(), false).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        struct L(std::sync::Mutex<std::sync::mpsc::Sender<()>>);
        impl crate::ChangeListener for L {
            fn on_changes(&self, _: Vec<crate::EntityChange>) {
                let _ = self.0.lock().unwrap().send(());
            }
        }
        core.set_change_listener(Some(Arc::new(L(std::sync::Mutex::new(tx)))));
        core.start_sync().unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(10)).expect("first pull");
        core.stop_sync();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let id = dashboards::list(&core.storage().open().unwrap()).unwrap()[0].id.clone();
        (core, id)
    }

    fn opts(filter: DashboardFilter, mine_only: bool, sort: DashboardSort) -> DashboardOptions {
        DashboardOptions { filter, mine_only, sort }
    }

    fn titles(g: &DashboardScreenGroup) -> Vec<&str> {
        g.rows.iter().map(|r| r.title.as_str()).collect()
    }

    #[test]
    fn a_row_is_pending_while_its_issue_has_an_unsynced_edit() {
        let (core, id) = core(&rails(), "pending");
        let rows = |core: &JaitCore| {
            core.dashboard(id.clone(), opts(DashboardFilter::AllOpen, false, DashboardSort::DueDate)).unwrap().unwrap().groups.remove(0).rows
        };
        let before = rows(&core);
        assert!(before.iter().all(|r| !r.pending));
        let a = before.iter().find(|r| r.title == "A").unwrap().id.clone();
        core.set_issue_title(a.clone(), "A edited".into()).unwrap();
        let after = rows(&core);
        assert!(after.iter().find(|r| r.id == a).unwrap().pending, "the edited row is Pending");
        assert_eq!(after.iter().filter(|r| r.pending).count(), 1, "and only that one");
    }

    #[test]
    fn groups_come_in_order_with_name_color_and_count() {
        let (core, id) = core(&rails(), "order");
        let s = core.dashboard(id, opts(DashboardFilter::AllOpen, false, DashboardSort::DueDate)).unwrap().unwrap();
        assert_eq!(s.name, "Mine");
        assert_eq!(s.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Work", "Mine", "Labelled", "Bare"]);
        assert_eq!(s.groups[0].color, "#EF4444");
        assert!(s.groups.iter().all(|g| g.count as usize == g.rows.len()));
        assert_eq!(s.groups[0].count, 5);
    }

    #[test]
    fn each_filter_narrows_the_rows_as_desktop_does() {
        let (core, id) = core(&rails(), "filters");
        let work = |f| {
            let s = core.dashboard(id.clone(), opts(f, false, DashboardSort::DueDate)).unwrap().unwrap();
            titles(&s.groups[0]).into_iter().map(String::from).collect::<Vec<_>>()
        };
        // E is in a completed lane and never shows.
        assert_eq!(work(DashboardFilter::DueToday), ["B", "A"]);
        assert_eq!(work(DashboardFilter::ThisWeek), ["B", "A", "C"]);
        assert_eq!(work(DashboardFilter::UrgentHigh), ["A", "D"]);
        assert_eq!(work(DashboardFilter::AllOpen), ["B", "A", "C", "D", "F"]);
    }

    #[test]
    fn sort_orders_the_rows() {
        let (core, id) = core(&rails(), "sort");
        let work = |s| {
            let s = core.dashboard(id.clone(), opts(DashboardFilter::AllOpen, false, s)).unwrap().unwrap();
            titles(&s.groups[0]).into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert_eq!(work(DashboardSort::Priority), ["A", "D", "C", "B", "F"]);
        // Updated and created are newest first (A has the newest update, F the newest creation).
        assert_eq!(work(DashboardSort::Updated), ["A", "B", "C", "D", "F"]);
        assert_eq!(work(DashboardSort::Created), ["F", "D", "C", "B", "A"]);
    }

    #[test]
    fn mine_only_keeps_my_issues_in_every_group() {
        let (core, id) = core(&rails(), "mine");
        let s = core.dashboard(id, opts(DashboardFilter::AllOpen, true, DashboardSort::DueDate)).unwrap().unwrap();
        assert_eq!(titles(&s.groups[0]), ["A"]);
        // The "Mine" group's own source is mine-only, so it holds A with or without the chip.
        assert_eq!(titles(&s.groups[1]), ["A"]);
    }

    #[test]
    fn a_group_with_nothing_matching_stays_with_zero_rows() {
        let (core, id) = core(&rails(), "empty");
        let s = core.dashboard(id, opts(DashboardFilter::AllOpen, false, DashboardSort::DueDate)).unwrap().unwrap();
        assert_eq!(s.groups.len(), 4);
        assert_eq!((s.groups[2].count, s.groups[3].count), (0, 0));
        assert!(s.groups[2].rows.is_empty() && s.groups[3].rows.is_empty());
        // A filter that matches nothing in a populated group keeps the group too.
        let s = core.dashboard(s_id(&core), opts(DashboardFilter::UrgentHigh, true, DashboardSort::DueDate)).unwrap().unwrap();
        assert_eq!(s.groups.len(), 4);
        assert_eq!(s.groups[0].count, 1);
    }

    fn s_id(core: &JaitCore) -> String {
        dashboards::list(&core.storage().open().unwrap()).unwrap()[0].id.clone()
    }

    #[test]
    fn rows_are_formatted_for_the_screen() {
        let (core, id) = core(&rails(), "rows");
        let s = core.dashboard(id, opts(DashboardFilter::DueToday, false, DashboardSort::DueDate)).unwrap().unwrap();
        let (b, a) = (&s.groups[0].rows[0], &s.groups[0].rows[1]);
        assert_eq!(b.key.as_deref(), Some("COR-2"));
        assert_eq!(b.priority, 3);
        assert_eq!(b.priority_label, "Low");
        assert_eq!(b.lane, "Backlog");
        assert_eq!(b.due.as_deref(), Some("Overdue \u{b7} 3d"));
        assert!(b.due_overdue);
        assert_eq!(b.assignee.as_deref(), Some("Ada Lovelace"));
        assert_eq!(a.due.as_deref(), Some("Today"));
        assert!(!a.due_overdue);
        assert_eq!(a.assignee.as_deref(), Some("Me Myself"));
        assert!(!a.id.is_empty());
    }

    #[test]
    fn rows_match_a_direct_desktop_evaluation_for_every_combination() {
        let (core, id) = core(&rails(), "parity");
        let conn = core.storage().open().unwrap();
        let teams = queries::all_teams(&conn).unwrap();
        let lanes = queries::lanes_for_team(&conn, &teams[0].id).unwrap();
        let issues = queries::issues_for_team(&conn, &teams[0].id).unwrap();
        let members = queries::members_for_team(&conn, &teams[0].id).unwrap();
        let labels = queries::labels_for_team(&conn, &teams[0].id).unwrap();
        let groups: Vec<GroupConfig> = dashboards::groups_for(&conn, &id)
            .unwrap()
            .into_iter()
            .map(|group| GroupConfig { sources: dashboards::sources_for(&conn, &group.id).unwrap(), group })
            .collect();
        let issue_labels = Default::default();
        for (f, df) in [
            (DashboardFilter::DueToday, dashboard_eval::Filter::Today),
            (DashboardFilter::ThisWeek, dashboard_eval::Filter::Week),
            (DashboardFilter::UrgentHigh, dashboard_eval::Filter::Hot),
            (DashboardFilter::AllOpen, dashboard_eval::Filter::Open),
        ] {
            for (s, ds) in [
                (DashboardSort::DueDate, dashboard_eval::Sort::Due),
                (DashboardSort::Priority, dashboard_eval::Sort::Priority),
                (DashboardSort::Updated, dashboard_eval::Sort::Updated),
                (DashboardSort::Created, dashboard_eval::Sort::Created),
            ] {
                for mine in [false, true] {
                    let ev = dashboard_eval::evaluate(&dashboard_eval::Input {
                        groups: &groups,
                        mirror: dashboard_eval::Mirror {
                            teams: &teams, projects: &[], labels: &labels, lanes: &lanes,
                            members: &members, issues: &issues, issue_labels: &issue_labels,
                        },
                        current_user_remote_id: Some(7),
                        today: Local::now().date_naive(),
                        header: dashboard_eval::Header { filter: df, sort: ds, mine, ..Default::default() },
                    });
                    let want: Vec<Vec<String>> =
                        ev.groups.iter().map(|g| g.issues.iter().map(|i| i.id.clone()).collect()).collect();
                    let got = core.dashboard(id.clone(), opts(f, mine, s)).unwrap().unwrap();
                    let got: Vec<Vec<String>> =
                        got.groups.iter().map(|g| g.rows.iter().map(|r| r.id.clone()).collect()).collect();
                    assert_eq!(got, want, "{f:?} {s:?} mine={mine}");
                }
            }
        }
    }

    #[test]
    fn an_unknown_dashboard_has_no_screen() {
        let (core, _) = core(&rails(), "unknown");
        assert!(core.dashboard("nope".into(), core.default_dashboard_options()).unwrap().is_none());
    }
}
