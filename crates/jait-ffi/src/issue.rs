//! The issue screen query (JRAN-53, ADR 0019). The logic is in
//! `jait_data::db::issue_view`; this is the UniFFI surface over it.

use jait_data::db::issue_view as view;

use crate::{CoreError, JaitCore};

/// The issue's Lane.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueLane {
    pub id: String,
    pub name: String,
    /// `#RRGGBB` when the team set one.
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssuePriority {
    /// 0 urgent, 1 high, 2 medium, 3 low, 4 no priority.
    pub value: i32,
    /// "Urgent", "High", "Medium", "Low" or "No priority".
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueAssignee {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueLabel {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IssueEstimate {
    pub points: f64,
    /// "3pt" or "2.5pt".
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueDue {
    /// `YYYY-MM-DD`, what a date picker starts from.
    pub date: String,
    /// "Jul 6".
    pub label: String,
    /// Past due and not finished: show in the warning colour.
    pub overdue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueProject {
    pub id: String,
    pub name: String,
}

/// The newest change line or comment.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IssueLatestEvent {
    /// Ready to show, e.g. "Ann moved it to Done" or "Ann commented".
    pub text: String,
    /// UTC ISO 8601 timestamp; Kotlin formats it relative to now.
    pub at: String,
    /// A Pending change (⏳): not synced yet.
    pub pending: bool,
}

/// Everything the issue screen shows, formatted for display.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct IssueScreen {
    /// Local row id (what change events carry for `EntityKind.Issue`).
    pub id: String,
    pub team_id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    /// Markdown source, empty when there is none.
    pub body: String,
    pub lane: IssueLane,
    pub priority: IssuePriority,
    pub assignee: Option<IssueAssignee>,
    /// By name, ignoring case.
    pub labels: Vec<IssueLabel>,
    pub estimate: Option<IssueEstimate>,
    pub due: Option<IssueDue>,
    pub project: Option<IssueProject>,
    /// Comments including replies (the 💬 badge).
    pub comment_count: u32,
    pub latest_event: Option<IssueLatestEvent>,
    /// The issue or one of its comments has a change still waiting to sync (⏳).
    pub has_unsynced_changes: bool,
}

impl From<view::IssueView> for IssueScreen {
    fn from(v: view::IssueView) -> Self {
        Self {
            id: v.id,
            team_id: v.team_id,
            key: v.key,
            title: v.title,
            body: v.body,
            lane: IssueLane { id: v.lane.id, name: v.lane.name, color: v.lane.color },
            priority: IssuePriority { value: v.priority.value, label: v.priority.label },
            assignee: v.assignee.map(|a| IssueAssignee { id: a.id, name: a.name }),
            labels: v.labels.into_iter().map(|l| IssueLabel { id: l.id, name: l.name, color: l.color }).collect(),
            estimate: v.estimate.map(|e| IssueEstimate { points: e.points, label: e.label }),
            due: v.due.map(|d| IssueDue { date: d.date, label: d.label, overdue: d.overdue }),
            project: v.project.map(|p| IssueProject { id: p.id, name: p.name }),
            comment_count: v.comment_count as u32,
            latest_event: v
                .latest_event
                .map(|e| IssueLatestEvent { text: e.text, at: e.at, pending: e.pending }),
            has_unsynced_changes: v.has_unsynced_changes,
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The issue screen for the local issue `issue_id`; `None` when it does not
    /// exist (never synced, or deleted). A local edit shows here at once, flagged
    /// `has_unsynced_changes` until it syncs. Synchronous SQLite read: call it
    /// off the main thread, and re-run it when a change event names
    /// `EntityKind.Issue` with this id (or Comment/Label/Lane/Member/Project,
    /// which feed it).
    pub fn issue(&self, issue_id: String) -> Result<Option<IssueScreen>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let today = chrono::Local::now().date_naive();
        view::issue_view(&conn, &issue_id, today)
            .map(|v| v.map(IssueScreen::from))
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}
