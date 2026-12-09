pub mod activity;
pub mod activity_view;
pub mod attachments;
pub mod board;
pub mod connection;
pub mod dashboard_screen;
pub mod dependency_chain;
pub mod dashboards;
pub mod hierarchy_view;
pub mod home_page;
pub mod inbox;
pub mod issue_edit;
pub mod label_edit;
pub mod issue_view;
pub mod team_projects;
pub mod migrations;
pub mod notifications;
pub mod project_activity;
pub mod project_edit;
pub mod project_view;
pub mod project_dependency_map;
pub mod queries;
pub mod quick_lookup;
pub mod recurring_issues;
pub mod saved_views;
pub mod sidebar_layout;
pub mod sync_queue;
pub mod team_purge;

/// Wire/storage timestamp format used for every `*_at` column.
pub const TS_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.3fZ";

/// Current UTC time in [`TS_FORMAT`].
pub fn now_iso() -> String {
    chrono::Utc::now().format(TS_FORMAT).to_string()
}
