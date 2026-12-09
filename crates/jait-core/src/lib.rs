//! JAIT shared core: the models and pure logic both the desktop app and the
//! phone use (ADR 0017, step 2). No Iced, no database, no network: the default
//! build has none of those dependencies (see `tests/layering.rs`).

pub mod dashboard;
pub mod dashboard_eval;
pub mod dep_graph;
pub mod display;
pub mod hierarchy;
pub mod issue_match;
pub mod link_check;
pub mod lane_icon;
pub mod mentions;
pub mod models;
pub mod progress_chart;
pub mod schedule_summary;
pub mod search_match;
