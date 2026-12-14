//! The project page query (JRAN-95, ADR 0021). The logic is in
//! `jait_data::db::project_view`; this is the UniFFI surface over it.

use chrono::NaiveDate;
use jait_data::db::project_view as view;
use rusqlite::Connection;

use crate::{CoreError, JaitCore};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectDate {
    /// `YYYY-MM-DD`, what a date picker starts from.
    pub date: String,
    /// "Jul 6", or "Jul 6, 2027" in another year.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectLead {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BurndownPoint {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// "Jul 6", ready for an axis label or a table row.
    pub label: String,
    pub scope: u32,
    pub started: u32,
    pub completed: u32,
    /// The expected-progress line; absent without a start and a later target date.
    pub expected: Option<f32>,
}

/// The Progress card's numbers.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProgressNumbers {
    pub done: u32,
    pub scope: u32,
    /// 0-100.
    pub percent: u8,
    /// Days from today to the target date; negative once past it; absent without one.
    pub days_left: Option<i64>,
    /// "12 days left", "1 day left", "Due today" or "3 days overdue".
    pub days_label: Option<String>,
    /// Trailing the pace needed for the target date (worked out locally, as desktop does).
    pub behind: bool,
}

/// Everything the project page and its Burndown page show.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProjectScreen {
    pub id: String,
    /// "PROJ-360"; absent until the project has synced.
    pub key: Option<String>,
    pub team_id: String,
    pub title: String,
    /// Markdown source, empty when there is none.
    pub description: String,
    /// `backlog`, `started`, `paused`, `completed` or `cancelled`; absent when Rails sent none.
    pub status: Option<String>,
    pub status_label: String,
    /// 0 urgent .. 4 no priority.
    pub priority: i32,
    pub priority_label: String,
    pub lead: Option<ProjectLead>,
    pub start_date: Option<ProjectDate>,
    pub target_date: Option<ProjectDate>,
    /// `now`, `next` or `later`; absent means "Not on the Roadmap".
    pub roadmap: Option<String>,
    /// The Issues row: "N open of M".
    pub open_issues: u32,
    pub total_issues: u32,
    pub progress: ProgressNumbers,
    /// The chart: desktop's series, sampled to at most 60 days.
    pub series: Vec<BurndownPoint>,
    /// The Burndown page's week-by-week table.
    pub weekly: Vec<BurndownPoint>,
    /// The day the numbers are for (`YYYY-MM-DD`); the chart's "Today" marker.
    pub today: String,
    /// A change to this project is still waiting to sync (⏳).
    pub has_unsynced_changes: bool,
}

fn point(p: view::SeriesPoint) -> BurndownPoint {
    BurndownPoint {
        date: p.date,
        label: p.label,
        scope: p.scope,
        started: p.started,
        completed: p.completed,
        expected: p.expected,
    }
}

impl From<view::ProjectView> for ProjectScreen {
    fn from(v: view::ProjectView) -> Self {
        let date = |d: view::DateValue| ProjectDate { date: d.date, label: d.label };
        Self {
            id: v.id,
            key: v.key,
            team_id: v.team_id,
            title: v.title,
            description: v.description,
            status: v.status,
            status_label: v.status_label,
            priority: v.priority,
            priority_label: v.priority_label,
            lead: v.lead.map(|(id, name)| ProjectLead { id, name }),
            start_date: v.start.map(date),
            target_date: v.target.map(date),
            roadmap: v.roadmap,
            open_issues: v.open_issues,
            total_issues: v.total_issues,
            progress: ProgressNumbers {
                done: v.progress.done,
                scope: v.progress.scope,
                percent: v.progress.percent,
                days_left: v.progress.days_left,
                days_label: v.progress.days_label,
                behind: v.progress.behind,
            },
            series: v.series.into_iter().map(point).collect(),
            weekly: v.weekly.into_iter().map(point).collect(),
            today: v.today,
            has_unsynced_changes: v.pending,
        }
    }
}

pub(crate) fn project_on(
    conn: &Connection,
    project_id: &str,
    today: NaiveDate,
) -> Result<Option<ProjectScreen>, CoreError> {
    view::project_view(conn, project_id, today)
        .map(|v| v.map(ProjectScreen::from))
        .map_err(|e| CoreError::Storage(e.to_string()))
}

#[uniffi::export]
impl JaitCore {
    /// The project page for the local project `project_id`; `None` when it does
    /// not exist. Days left count from today's local date. Synchronous SQLite
    /// read: call it off the main thread, and re-run it when a change event
    /// names `EntityKind.Project` with this id (or Issue, Lane or Member, which
    /// feed the counts and the series).
    pub fn project(&self, project_id: String) -> Result<Option<ProjectScreen>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        project_on(&conn, &project_id, chrono::Local::now().date_naive())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn issue(id: i64, project: Option<(i64, &str)>, created: &str, started: Option<&str>, done: Option<&str>) -> serde_json::Value {
        let ts = |d: &str| format!("{d}T10:00:00.000Z");
        json!({
            "id": id, "identifier": format!("COR-{id}"), "title": format!("Issue {id}"), "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
            "assignee": null, "creator": null,
            "project": project.map(|(i, n)| json!({"id": i, "name": n})), "labels": [],
            "started_at": started.map(ts), "completed_at": done.map(ts), "canceled_at": null,
            "created_at": ts(created), "updated_at": ts(created)
        })
    }

    fn project_json(id: i64, name: &str, start: Option<&str>, due: Option<&str>) -> serde_json::Value {
        json!({"id": id, "name": name, "description": "# Plan\nShip it.", "status": "started", "priority": "high",
               "lead": {"id": 71, "name": "Ada Lovelace"}, "start_date": start, "due_date": due, "velocity_score": 0,
               "completed_issues_count": 0, "total_issues_count": 0, "progress_percentage": 0,
               "behind_schedule": false, "roadmap_commitment": "now",
               "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"})
    }

    /// Launch (31): 2026-01-01 .. 2026-01-31. Three issues: A created 1/1,
    /// started 1/2, done 1/10; B created 1/5, started 1/6; C created 1/8.
    /// Bare (32) has no dates and no issues.
    fn synced(tag: &str) -> (Arc<JaitCore>, String, String, FakeRails) {
        let rails = FakeRails::start();
        let p = Some((31, "Launch"));
        rails.json("GET", "/api/v1/teams", json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([
            {"id": 11, "name": "Backlog", "color": "#6B7280", "position": 0, "category": "backlog"}]));
        rails.json("GET", "/api/v1/teams/5/members", json!([{"id": 71, "name": "Ada Lovelace", "email": "a@example.com"}]));
        let launch = project_json(31, "Launch", Some("2026-01-01"), Some("2026-01-31"));
        let bare = project_json(32, "Bare", None, None);
        rails.json("GET", "/api/v1/teams/5/projects", json!([launch.clone(), bare.clone()]));
        rails.json("GET", "/api/v1/teams/5/projects/31", launch);
        rails.json("GET", "/api/v1/teams/5/projects/32", bare);
        rails.json("GET", "/api/v1/teams/5/issues", json!([
            issue(1, p, "2026-01-01", Some("2026-01-02"), Some("2026-01-10")),
            issue(2, p, "2026-01-05", Some("2026-01-06"), None),
            issue(3, p, "2026-01-08", None, None),
            issue(4, None, "2026-01-01", None, None)]));
        let dir = std::env::temp_dir().join(format!("jait-ffi-project-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(dir.join("jait.db").to_string_lossy().into(), dir.join("files").to_string_lossy().into())
            .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        let count = |t: &str| -> i64 {
            core.storage().open().unwrap().query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap()
        };
        let end = Instant::now() + Duration::from_secs(10);
        while !(count("issues") == 4 && count("projects") == 2 && count("members") >= 1) {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
        core.stop_sync();
        let conn = core.storage().open().unwrap();
        let id = |n: i64| -> String {
            conn.query_row("SELECT id FROM projects WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap()
        };
        let ids = (id(31), id(32));
        drop(conn);
        (core, ids.0, ids.1, rails)
    }

    fn screen(core: &JaitCore, id: &str, today: &str) -> ProjectScreen {
        project_on(&core.storage().open().unwrap(), id, d(today)).unwrap().unwrap()
    }

    #[test]
    fn page_carries_title_description_fields_and_open_of_total() {
        let (core, launch, _bare, _r) = synced("page");
        let s = screen(&core, &launch, "2026-01-20");
        assert_eq!(s.title, "Launch");
        assert_eq!(s.key.as_deref(), Some("PROJ-31"));
        assert_eq!(s.description, "# Plan\nShip it.");
        assert_eq!((s.status.as_deref(), s.status_label.as_str()), (Some("started"), "Started"));
        assert_eq!((s.priority, s.priority_label.as_str()), (1, "High"));
        assert_eq!(s.lead.as_ref().map(|l| l.name.as_str()), Some("Ada Lovelace"));
        assert_eq!(s.start_date, Some(ProjectDate { date: "2026-01-01".into(), label: "Jan 1".into() }));
        assert_eq!(s.target_date, Some(ProjectDate { date: "2026-01-31".into(), label: "Jan 31".into() }));
        assert_eq!(s.roadmap.as_deref(), Some("now"));
        // Issue 4 belongs to no project: 2 open of 3.
        assert_eq!((s.open_issues, s.total_issues), (2, 3));
        assert!(!s.has_unsynced_changes);
    }

    #[test]
    fn progress_card_numbers_follow_the_issues() {
        let (core, launch, _b, _r) = synced("card");
        let p = screen(&core, &launch, "2026-01-20").progress;
        assert_eq!((p.done, p.scope, p.percent), (1, 3, 33));
        assert_eq!(p.days_left, Some(11));
        assert_eq!(p.days_label.as_deref(), Some("11 days left"));
    }

    #[test]
    fn days_left_around_and_past_the_target_date() {
        let (core, launch, _b, _r) = synced("days");
        let label = |today: &str| {
            let p = screen(&core, &launch, today).progress;
            (p.days_left, p.days_label)
        };
        assert_eq!(label("2026-01-30"), (Some(1), Some("1 day left".into())));
        assert_eq!(label("2026-01-31"), (Some(0), Some("Due today".into())));
        assert_eq!(label("2026-02-01"), (Some(-1), Some("1 day overdue".into())));
        assert_eq!(label("2026-02-03"), (Some(-3), Some("3 days overdue".into())));
    }

    #[test]
    fn series_matches_desktops_for_the_same_data() {
        let (core, launch, _b, _r) = synced("series");
        let today = d("2026-01-20");
        let s = screen(&core, &launch, "2026-01-20");
        let conn = core.storage().open().unwrap();
        let project = jait_data::db::queries::get_project(&conn, &launch).unwrap().unwrap();
        let issues = jait_data::db::queries::issues_for_team(&conn, &project.team_id).unwrap();
        let desktop = jait_core::progress_chart::compute(&project, &issues, today);
        assert_eq!(s.series.len(), desktop.snapshots.len());
        for (i, (got, want)) in s.series.iter().zip(&desktop.snapshots).enumerate() {
            assert_eq!(got.date, want.date.to_string());
            assert_eq!((got.scope, got.started, got.completed), (want.scope, want.started, want.completed));
            assert_eq!(got.expected, desktop.expected.as_ref().map(|e| e[i]));
        }
        // Hand-checked: runs to the target date (1/31), 31 days.
        assert_eq!(s.series.len(), 31);
        let on = |date: &str| s.series.iter().find(|p| p.date == date).unwrap();
        assert_eq!((on("2026-01-01").scope, on("2026-01-01").started, on("2026-01-01").completed), (1, 0, 0));
        assert_eq!((on("2026-01-10").scope, on("2026-01-10").started, on("2026-01-10").completed), (3, 2, 1));
        assert_eq!(on("2026-01-31").expected, Some(3.0));
        assert_eq!(s.today, "2026-01-20");
    }

    #[test]
    fn weekly_table_steps_by_seven_days_and_ends_on_the_last_day() {
        let (core, launch, _b, _r) = synced("weekly");
        let s = screen(&core, &launch, "2026-01-20");
        let dates: Vec<&str> = s.weekly.iter().map(|p| p.date.as_str()).collect();
        assert_eq!(dates, ["2026-01-01", "2026-01-08", "2026-01-15", "2026-01-22", "2026-01-29", "2026-01-31"]);
        let counts: Vec<(u32, u32, u32)> = s.weekly.iter().map(|p| (p.scope, p.started, p.completed)).collect();
        assert_eq!(counts, [(1, 0, 0), (3, 2, 0), (3, 2, 1), (3, 2, 1), (3, 2, 1), (3, 2, 1)]);
        // Each weekly row agrees with the daily series on its day.
        for w in &s.weekly {
            let day = s.series.iter().find(|p| p.date == w.date).unwrap();
            assert_eq!((day.scope, day.started, day.completed), (w.scope, w.started, w.completed));
        }
        assert_eq!(s.weekly[0].label, "Jan 1");
    }

    #[test]
    fn past_the_target_the_chart_runs_to_today() {
        let (core, launch, _b, _r) = synced("past");
        let s = screen(&core, &launch, "2026-02-03");
        assert_eq!(s.series.last().unwrap().date, "2026-02-03");
        assert_eq!(s.weekly.last().unwrap().date, "2026-02-03");
        assert_eq!(s.progress.days_left, Some(-3));
        assert!(s.progress.behind);
    }

    #[test]
    fn a_project_with_no_issues_or_dates_has_empty_series_and_no_days() {
        let (core, _l, bare, _r) = synced("bare");
        let s = screen(&core, &bare, "2026-01-20");
        assert!(s.series.is_empty() && s.weekly.is_empty());
        assert_eq!((s.open_issues, s.total_issues, s.progress.percent), (0, 0, 0));
        assert_eq!((s.progress.days_left, s.progress.days_label), (None, None));
        assert_eq!(s.target_date, None);
    }

    #[test]
    fn unknown_project_is_none() {
        let (core, ..) = synced("unknown");
        assert_eq!(core.project("nope".into()).unwrap(), None);
    }
}
