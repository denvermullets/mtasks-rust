//! The desktop's database layer. The shared tables, queries and the migration
//! runner live in `jait-data` (ADR 0017, step 3); they are re-exported here so
//! existing `crate::db::...` paths keep working. What stays below is the
//! desktop-only tables: tabs, terminals, panels, the Claude archive, host import.

pub mod card_records;
pub mod claude_archive;
pub mod claude_archive_queries;
pub mod host_import;
pub mod migrations;
pub mod panel_states;
pub mod sidebar_expanded;
pub mod terminal_dirs;
pub mod terminal_records;

pub use jait_data::db::{
    activity, attachments, connection, dashboards, home_page, notifications, queries,
    recurring_issues, saved_views, sidebar_layout, sync_queue, now_iso, TS_FORMAT,
};
