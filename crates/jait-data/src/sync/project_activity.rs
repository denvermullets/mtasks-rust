//! Project Activity fetch (JRAN-100): pages a project's server history into
//! `project_activity_entries`. Always the full history (a project has few
//! versions), reusing the issue fetch's all-or-nothing paging: an `Err` leaves
//! the cache untouched.

use rusqlite::{params, Connection, OptionalExtension};

use crate::api::activity::{self as api, ActivityParams, MAX_LIMIT};
use crate::api::ApiClient;
use crate::db::project_activity as store;
use crate::sync::activity::{collect_history_restarting, FetchOutcome};

/// Fetch one project's Activity into the local cache.
pub async fn fetch(client: &ApiClient, storage: &crate::Storage, project_id: &str) -> FetchOutcome {
    fetch_with(client, project_id, MAX_LIMIT, || storage.open()).await
}

/// [`fetch`] with an explicit page size and DB opener (tests force paging).
pub async fn fetch_with<O>(client: &ApiClient, project_id: &str, limit: u32, open: O) -> FetchOutcome
where
    O: Fn() -> rusqlite::Result<Connection>,
{
    let target = match open().and_then(|c| resolve(&c, project_id)) {
        Ok(Some(t)) => t,
        Ok(None) => return FetchOutcome::Skipped,
        Err(e) => return FetchOutcome::Failed(e.to_string()),
    };
    let (team_remote_id, project_remote_id) = target;
    let fetched = collect_history_restarting(|before| async move {
        let params = ActivityParams { before_id: before.as_deref(), since: None, limit: Some(limit) };
        api::list_project(client, team_remote_id, project_remote_id, &params).await
    })
    .await;
    let fetched = match fetched {
        Ok(f) => f,
        Err(e) => return FetchOutcome::Failed(e.to_string()),
    };
    match open().and_then(|c| store::store_entries(&c, project_id, &fetched.entries)) {
        Ok(()) => FetchOutcome::Fetched { stored: fetched.entries.len() },
        Err(e) => FetchOutcome::Failed(e.to_string()),
    }
}

/// `(team remote id, project remote id)`; `None` for a missing project or one
/// (or its team) not on the server yet.
fn resolve(conn: &Connection, project_id: &str) -> rusqlite::Result<Option<(i64, i64)>> {
    let ids: Option<(Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT t.remote_id, p.remote_id FROM projects p JOIN teams t ON t.id = p.team_id WHERE p.id = ?1",
            params![project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match ids {
        Some((Some(t), Some(p))) => Some((t, p)),
        _ => None,
    })
}
