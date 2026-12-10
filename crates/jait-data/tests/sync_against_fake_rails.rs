//! The acceptance seam for the extraction (ADR 0017, step 3): a phone-shaped
//! app opens a fresh database at a temp path, with only the shared migrations,
//! and completes sync cycles against a fake Rails. Everything is observed
//! through the public surface: `Storage`, `SyncEngine`, the db queries and
//! what the fake received.

use std::path::PathBuf;

use jait_data::db::{queries, sync_queue};
use jait_data::fake_rails::FakeRails;
use jait_data::sync::engine::SyncEngine;
use jait_data::Storage;
use serde_json::json;

fn fresh_storage(name: &str) -> (Storage, PathBuf) {
    let dir = std::env::temp_dir().join(format!("jait-data-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // No app-supplied migrations: this is what a fresh phone runs.
    (
        Storage::new(dir.join("jait.db"), dir.join("files"), &[]),
        dir,
    )
}

fn issue_json(id: i64, identifier: &str, title: &str) -> serde_json::Value {
    json!({
        "id": id, "identifier": identifier, "title": title, "priority": "medium",
        "estimate": null, "due_date": null,
        "lane": { "id": 11, "name": "Backlog" },
        "assignee": null, "creator": null, "project": null, "labels": [],
        "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
    })
}

fn seed_team(rails: &FakeRails) {
    rails.json(
        "GET",
        "/api/v1/teams",
        json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]),
    );
    rails.json(
        "GET",
        "/api/v1/teams/5/lanes",
        json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]),
    );
    rails.json(
        "GET",
        "/api/v1/teams/5/issues",
        json!([issue_json(21, "COR-1", "From the server")]),
    );
}

#[tokio::test]
async fn a_fresh_shared_only_database_completes_a_full_sync_cycle() {
    let (storage, _dir) = fresh_storage("pull");
    let rails = FakeRails::start();
    seed_team(&rails);

    let report = SyncEngine::full_cycle(&rails.client(), &storage).await;

    assert_eq!(report.pull.last_error, None, "{report:?}");
    assert_eq!(report.pull.failed, 0, "{report:?}");
    let conn = storage.open().unwrap();
    let teams = queries::all_teams(&conn).unwrap();
    assert_eq!(teams.len(), 1);
    assert_eq!(teams[0].name, "Core");
    let issues = queries::issues_for_team(&conn, &teams[0].id).unwrap();
    assert_eq!(
        issues.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(),
        vec!["From the server"]
    );
}

#[tokio::test]
async fn the_shared_list_alone_leaves_out_the_desktop_tables() {
    let (storage, _dir) = fresh_storage("tables");
    let conn = storage.open().unwrap();
    let has = |name: &str| -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            > 0
    };
    assert!(has("teams") && has("sync_queue"));
    assert!(!has("open_tabs") && !has("terminal_records") && !has("claude_sessions"));
}

#[tokio::test]
async fn an_edit_made_offline_is_pushed_on_the_next_cycle() {
    let (storage, _dir) = fresh_storage("push");
    let rails = FakeRails::start();
    seed_team(&rails);
    rails.on("PATCH", "/api/v1/teams/5/issues/21", |_| {
        jait_data::fake_rails::Reply::ok(issue_json(21, "COR-1", "Renamed on the phone"))
    });
    SyncEngine::full_cycle(&rails.client(), &storage).await;

    let conn = storage.open().unwrap();
    let team = queries::all_teams(&conn).unwrap().remove(0);
    let mut issue = queries::issues_for_team(&conn, &team.id).unwrap().remove(0);
    issue.title = "Renamed on the phone".into();
    queries::update_issue_queued(&conn, &issue).unwrap();
    assert_eq!(sync_queue::pending_entries(&conn).unwrap().len(), 1);
    drop(conn);

    let report = SyncEngine::full_cycle(&rails.client(), &storage).await;

    assert_eq!(report.push.failed, 0, "{report:?}");
    let sent = rails.requests_to("PATCH", "/api/v1/teams/5/issues/21");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].body.as_ref().unwrap()["issue"]["title"],
        "Renamed on the phone"
    );
    assert!(sync_queue::pending_entries(&storage.open().unwrap())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_read_only_token_syncs_down_but_keeps_edits_queued() {
    let (storage, _dir) = fresh_storage("readonly");
    let rails = FakeRails::start();
    seed_team(&rails);
    rails.set_scopes(&["read"]);
    SyncEngine::full_cycle(&rails.client(), &storage).await;

    let conn = storage.open().unwrap();
    let team = queries::all_teams(&conn).unwrap().remove(0);
    let mut issue = queries::issues_for_team(&conn, &team.id).unwrap().remove(0);
    issue.title = "Offline edit".into();
    queries::update_issue_queued(&conn, &issue).unwrap();
    drop(conn);

    SyncEngine::full_cycle(&rails.client(), &storage).await;

    assert!(
        rails.requests().iter().all(|r| r.method == "GET"),
        "no writes with a read-only token"
    );
    assert_eq!(
        sync_queue::pending_entries(&storage.open().unwrap())
            .unwrap()
            .len(),
        1
    );
}
