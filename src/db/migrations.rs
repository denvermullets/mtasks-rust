use rusqlite::{Connection, Result};
use std::collections::HashSet;

mod desktop;
mod shared;

pub(crate) struct Migration {
    pub(crate) version: u32,
    pub(crate) name: &'static str,
    pub(crate) up: &'static str,
}

/// Versions that predate the range scheme: the shared list's 1..=56 slice and
/// the desktop list's 36..=56 slice, kept where they were so nothing renumbers.
#[cfg(test)]
const HISTORICAL_MAX: u32 = 56;
/// New shared versions fall in 57..=SHARED_MAX; desktop-only start at DESKTOP_MIN.
#[cfg(test)]
const SHARED_MAX: u32 = 999;
#[cfg(test)]
const DESKTOP_MIN: u32 = 1000;
/// Android-only versions start here; the desktop range ends just below it.
#[cfg(test)]
const ANDROID_MIN: u32 = 2000;

/// Migrations that rebuild a table other tables reference. They must run with
/// `PRAGMA foreign_keys=OFF`, which is a no-op inside a transaction, so `run`
/// toggles it around the transaction.
const FK_OFF_MIGRATIONS: &[u32] = &[15, 20];

/// Run the shared list plus the desktop list.
pub fn run(conn: &Connection) -> Result<()> {
    run_with(conn, shared::SHARED, desktop::DESKTOP)
}

/// The one runner: applies `shared` plus the app-supplied `extra` list in
/// version order against the one `schema_migrations` table.
pub(crate) fn run_with(conn: &Connection, shared: &[Migration], extra: &[Migration]) -> Result<()> {
    let mut all: Vec<&Migration> = shared.iter().chain(extra.iter()).collect();
    all.sort_by_key(|m| m.version);
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;

    bootstrap_legacy(conn)?;

    let applied: HashSet<u32> = {
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0).map(|v| v as u32))?;
        rows.collect::<Result<_>>()?
    };

    for migration in all {
        if applied.contains(&migration.version) {
            continue;
        }
        let fk_off = FK_OFF_MIGRATIONS.contains(&migration.version);
        let fk_was_on: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        let toggle_fk = fk_off && fk_was_on == 1;
        if toggle_fk {
            conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
        }
        let tx = conn.unchecked_transaction()?;
        if let Err(e) = tx.execute_batch(migration.up) {
            drop(tx);
            if toggle_fk {
                conn.execute_batch("PRAGMA foreign_keys=ON;")?;
            }
            return Err(e);
        }
        let now = crate::db::now_iso();
        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![migration.version as i64, &now],
        )?;
        tx.commit()?;
        if toggle_fk {
            conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        }
        eprintln!(
            "Applied migration v{} ({})",
            migration.version, migration.name
        );
    }

    Ok(())
}

fn bootstrap_legacy(conn: &Connection) -> Result<()> {
    let migrations_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })?;
    if migrations_count > 0 {
        return Ok(());
    }

    let teams_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='teams'",
        [],
        |row| row.get(0),
    )?;
    if teams_exists == 0 {
        return Ok(());
    }

    let now = crate::db::now_iso();
    conn.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
        rusqlite::params![&now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        conn
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                rusqlite::params![name],
                |row| row.get(0),
            )
            .unwrap();
        count > 0
    }

    fn applied_versions(conn: &Connection) -> Vec<u32> {
        let mut stmt = conn
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .unwrap();
        stmt.query_map([], |row| row.get::<_, i64>(0).map(|v| v as u32))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    /// Every migration, shared and desktop, in version order.
    fn merged() -> Vec<&'static Migration> {
        let mut all: Vec<&Migration> = shared::SHARED.iter().chain(desktop::DESKTOP).collect();
        all.sort_by_key(|m| m.version);
        all
    }

    fn versions(list: &[Migration]) -> Vec<u32> {
        list.iter().map(|m| m.version).collect()
    }

    /// Versions that appear more than once across the given lists.
    fn duplicate_versions(lists: &[&[Migration]]) -> Vec<u32> {
        let mut seen = HashSet::new();
        let mut dupes = Vec::new();
        for m in lists.iter().flat_map(|l| l.iter()) {
            if !seen.insert(m.version) {
                dupes.push(m.version);
            }
        }
        dupes
    }

    #[test]
    fn no_two_lists_share_a_version_number() {
        assert_eq!(
            duplicate_versions(&[shared::SHARED, desktop::DESKTOP]),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn the_duplicate_check_catches_a_clash() {
        let a = [Migration {
            version: 60,
            name: "a",
            up: "",
        }];
        let b = [Migration {
            version: 60,
            name: "b",
            up: "",
        }];
        assert_eq!(duplicate_versions(&[&a, &b]), vec![60]);
    }

    /// The shared list's pre-split versions (ADR 0017).
    fn shared_historical() -> Vec<u32> {
        let mut v: Vec<u32> = (1..=35).collect();
        v.extend([42, 43, 44, 51]);
        v
    }

    /// The desktop list's pre-split versions (ADR 0017).
    fn desktop_historical() -> Vec<u32> {
        let mut v: Vec<u32> = (36..=41).collect();
        v.extend(45..=50);
        v.extend(52..=56);
        v
    }

    /// Versions in `list` that are neither one of its own `historical` versions
    /// nor inside its `range`.
    fn range_violations(
        list: &[Migration],
        historical: &[u32],
        range: std::ops::Range<u32>,
    ) -> Vec<u32> {
        versions(list)
            .into_iter()
            .filter(|v| !(historical.contains(v) || range.contains(v)))
            .collect()
    }

    #[test]
    fn each_list_keeps_to_its_range_apart_from_its_own_historical_versions() {
        assert_eq!(
            range_violations(
                shared::SHARED,
                &shared_historical(),
                HISTORICAL_MAX + 1..SHARED_MAX + 1
            ),
            Vec::<u32>::new()
        );
        assert_eq!(
            range_violations(
                desktop::DESKTOP,
                &desktop_historical(),
                DESKTOP_MIN..ANDROID_MIN
            ),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn a_shared_migration_numbered_40_is_out_of_range() {
        let m = [Migration {
            version: 40,
            name: "x",
            up: "",
        }];
        assert_eq!(
            range_violations(&m, &shared_historical(), HISTORICAL_MAX + 1..SHARED_MAX + 1),
            vec![40]
        );
    }

    #[test]
    fn a_desktop_migration_numbered_43_is_out_of_range() {
        let m = [Migration {
            version: 43,
            name: "x",
            up: "",
        }];
        assert_eq!(
            range_violations(&m, &desktop_historical(), DESKTOP_MIN..ANDROID_MIN),
            vec![43]
        );
    }

    #[test]
    fn the_historical_split_matches_adr_0017() {
        let mut shared_got = versions(shared::SHARED);
        shared_got.sort();
        assert_eq!(shared_got, shared_historical());

        let mut desktop_got = versions(desktop::DESKTOP);
        desktop_got.sort();
        assert_eq!(desktop_got, desktop_historical());
    }

    /// The schema as `(type, name, sql)` rows, to compare two databases.
    fn schema(conn: &Connection) -> Vec<(String, String, Option<String>)> {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, sql FROM sqlite_master \
                 WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    #[test]
    fn an_existing_desktop_database_sees_no_change_nothing_reruns_and_nothing_is_skipped() {
        // An existing desktop DB: 1..=56 applied by the old single list, in version
        // order, each recorded in schema_migrations.
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
        )
        .unwrap();
        for m in merged() {
            old.execute_batch(m.up).unwrap();
            old.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'before-the-split')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        assert_eq!(applied_versions(&old), (1..=56).collect::<Vec<u32>>());
        let schema_before = schema(&old);

        run(&old).unwrap();

        // Nothing re-ran: every row keeps its old stamp and no version was added.
        assert_eq!(applied_versions(&old), (1..=56).collect::<Vec<u32>>());
        let restamped: i64 = old
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE applied_at != 'before-the-split'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(restamped, 0);
        assert_eq!(schema(&old), schema_before);

        // Nothing is skipped: every migration in either list is recorded, and the
        // schema equals a fresh install's.
        let recorded: HashSet<u32> = applied_versions(&old).into_iter().collect();
        assert!(merged().iter().all(|m| recorded.contains(&m.version)));
        // (Both built with foreign keys off, as `old` was, so table-rebuild
        // migrations rewrite references the same way.)
        let fresh = Connection::open_in_memory().unwrap();
        run(&fresh).unwrap();
        assert_eq!(schema(&old), schema(&fresh));
    }

    #[test]
    fn a_fresh_database_running_only_the_shared_list_has_what_pull_and_push_need() {
        let conn = open_mem();
        run_with(&conn, shared::SHARED, &[]).unwrap();
        for t in [
            "teams",
            "lanes",
            "issues",
            "comments",
            "labels",
            "projects",
            "members",
            "attachments",
            "notifications",
            "sync_queue",
            "pull_cursors",
            "list_etags",
            "issue_dependencies",
            "issue_activity_entries",
            "file_cache",
            "dashboards",
            "dashboard_groups",
            "home_page",
            "saved_views",
            "recurring_issues",
            "sidebar_groups",
            "sidebar_team_order",
            "team_memberships",
        ] {
            assert!(table_exists(&conn, t), "missing shared table {t}");
        }
        for t in [
            "open_tabs",
            "panel_states",
            "terminal_records",
            "claude_sessions",
        ] {
            assert!(
                !table_exists(&conn, t),
                "desktop table {t} leaked into shared"
            );
        }
    }

    #[test]
    fn an_app_supplied_list_runs_after_the_shared_one() {
        let conn = open_mem();
        let android = [Migration {
            version: ANDROID_MIN,
            name: "android_probe",
            up: "CREATE TABLE android_probe (id INTEGER PRIMARY KEY);",
        }];
        run_with(&conn, shared::SHARED, &android).unwrap();
        assert!(table_exists(&conn, "android_probe"));
        assert_eq!(applied_versions(&conn).last(), Some(&ANDROID_MIN));
    }

    #[test]
    fn team_memberships_backfill_from_member_rows_and_reset_member_etags() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 44) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        for sql in [
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)",
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t2', 'U', 'U', ?1, ?1)",
            "INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m1', 't1', 'M', 'm@x', 9, ?1, ?1)",
        ] {
            conn.execute(sql, rusqlite::params![now]).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO list_etags (team_id, list, etag) VALUES ('t1', 'members', 'e'), ('t1', 'lanes', 'e');",
        )
        .unwrap();

        run(&conn).unwrap();

        let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            n("SELECT COUNT(*) FROM team_memberships WHERE team_id = 't1' AND member_id = 'm1'"),
            1
        );
        assert_eq!(
            n("SELECT COUNT(*) FROM list_etags WHERE list = 'members'"),
            0
        );
        assert_eq!(n("SELECT COUNT(*) FROM list_etags WHERE list = 'lanes'"), 1);
        // New member rows join the team they're stored for.
        conn.execute(
            "INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m2', 't2', 'N', 'n@x', 10, ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        assert_eq!(
            n("SELECT COUNT(*) FROM team_memberships WHERE team_id = 't2' AND member_id = 'm2'"),
            1
        );
    }

    #[test]
    fn fresh_install_applies_all_migrations() {
        let conn = open_mem();
        run(&conn).unwrap();

        for table in [
            "schema_migrations",
            "teams",
            "lanes",
            "issues",
            "sync_queue",
            "projects",
            "labels",
            "issue_labels",
            "project_labels",
            "members",
            "issue_dependencies",
            "comments",
            "issue_events",
            "notifications",
            "home_page",
            "issue_activity_entries",
            "issue_activity_state",
            "recurring_issues",
            "recurring_issue_labels",
            "team_memberships",
        ] {
            assert!(table_exists(&conn, table), "missing table: {}", table);
        }

        assert_eq!(
            applied_versions(&conn),
            merged().into_iter().map(|m| m.version).collect::<Vec<_>>()
        );
    }

    #[test]
    fn upgrade_from_v27_adds_the_recurring_issue_tables() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 28) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        assert!(!table_exists(&conn, "recurring_issues"));
        run(&conn).unwrap();
        assert!(table_exists(&conn, "recurring_issues"));
        assert!(table_exists(&conn, "recurring_issue_labels"));
        assert!(applied_versions(&conn).contains(&28));
    }

    #[test]
    fn upgrade_from_v28_adds_the_issue_recurring_issue_column() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 29) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        run(&conn).unwrap();
        conn.prepare("SELECT recurring_issue_id FROM issues")
            .unwrap();
        assert!(applied_versions(&conn).contains(&29));
    }

    #[test]
    fn home_page_table_migration_moves_the_old_pull_cursor_value() {
        for (stored, want) in [
            ("team:7", ("team", 7, None)),
            ("view:~abc", ("view", 0, Some("abc".to_string()))),
        ] {
            let conn = open_mem();
            conn.execute_batch(
                "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
            )
            .unwrap();
            for m in merged().into_iter().filter(|m| m.version < 23) {
                conn.execute_batch(m.up).unwrap();
                conn.execute(
                    "INSERT INTO schema_migrations VALUES (?1, 'x')",
                    rusqlite::params![m.version],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO pull_cursors (team_id, resource, cursor) VALUES ('user', 'home_page', ?1)",
                [stored],
            )
            .unwrap();
            run(&conn).unwrap();
            let got: (String, i64, Option<String>) = conn
                .query_row(
                    "SELECT kind, remote_id, local_view_id FROM home_page WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!((got.0.as_str(), got.1, got.2), want);
            let left: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pull_cursors WHERE resource = 'home_page'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left, 0);
        }
    }

    #[test]
    fn issue_events_sync_queue_link_is_nullable_and_keeps_rows() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 26) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1', 'B', 0, 't1', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES ('i1', 'i', 4, 'l1', 't1', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO issue_events (issue_id, kind, old_value, new_value, created_at) VALUES ('i1', 'title', 'a', 'b', ?1)", [now]).unwrap();
        // Apply only v26 (v27 would clear this unqueued row).
        conn.execute_batch(merged().into_iter().find(|m| m.version == 26).unwrap().up)
            .unwrap();
        let row: (String, String, Option<i64>) = conn
            .query_row(
                "SELECT kind, new_value, sync_queue_id FROM issue_events WHERE issue_id = 'i1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("title".to_string(), "b".to_string(), None));
        conn.execute("UPDATE issue_events SET sync_queue_id = 5", [])
            .unwrap();
    }

    #[test]
    fn upgrade_keeps_only_queued_pending_changes_linked_to_their_own_entry() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 27) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)", [now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1', 'B', 0, 't1', ?1, ?1)", [now]).unwrap();
        for id in [
            "queued",
            "multi",
            "unqueued",
            "synced_only",
            "two",
            "dep_a",
            "dep_b",
            "dep_c",
        ] {
            conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES (?1, 'i', 4, 'l1', 't1', ?2, ?2)", [id, now]).unwrap();
        }
        conn.execute("DELETE FROM issue_events", []).unwrap();
        let ev_at = |issue: &str, source: &str, kind: &str, at: &str| {
            conn.execute(
                "INSERT INTO issue_events (issue_id, source, kind, created_at) VALUES (?1, ?2, ?3, ?4)",
                [issue, source, kind, at],
            )
            .unwrap();
        };
        let ev = |issue: &str, source: &str, kind: &str| ev_at(issue, source, kind, now);
        let q_at = |issue: &str, entity: &str, synced: Option<&str>, at: &str| -> i64 {
            conn.execute(
                "INSERT INTO sync_queue (entity_type, entity_id, action, created_at, synced_at) VALUES (?1, ?2, 'update', ?3, ?4)",
                rusqlite::params![entity, issue, at, synced],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let q = |issue: &str, entity: &str, synced: Option<&str>| q_at(issue, entity, synced, now);
        // queued: local edit + a sync row + a created row; one pending entry.
        ev("queued", "local", "title");
        ev("queued", "sync", "title");
        ev("queued", "local", "created");
        let q_queued = q("queued", "issue", None);
        // multi: two pending entries (plus a comment entry); the event is
        // not newer than either, so it links to the earliest one.
        ev("multi", "local", "priority");
        let q_multi = q("multi", "issue", None);
        q("multi", "issue", None);
        q("multi", "comment", None);
        // two: an event before each unsynced entry links to its own entry; an
        // event newer than every entry falls back to the latest.
        let (t1, t2, t3, t4) = (
            "2026-02-01T00:00:00.000Z",
            "2026-02-02T00:00:00.000Z",
            "2026-02-03T00:00:00.000Z",
            "2026-02-04T00:00:00.000Z",
        );
        ev_at("two", "local", "title", t1);
        let q_two_a = q_at("two", "issue", None, t2);
        ev_at("two", "local", "priority", t3);
        let q_two_b = q_at("two", "issue", None, t4);
        ev_at("two", "local", "status", "2026-02-05T00:00:00.000Z");
        // Dependency edits: events on both issues link to the unsynced
        // `dependency` entry for the edge (create via the edge row, delete via
        // the blocking issue's remote id in the payload).
        conn.execute("UPDATE issues SET remote_id = 77 WHERE id = 'dep_a'", [])
            .unwrap();
        conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, kind, direction, created_at, updated_at)
             VALUES ('d1', 'dep_a', 'dep_b', 'blocks', 'blocking', ?1, ?1)",
            [now],
        )
        .unwrap();
        let dep_q = |id: &str, action: &str, payload: Option<&str>, synced: Option<&str>| -> i64 {
            conn.execute(
                "INSERT INTO sync_queue (entity_type, entity_id, action, payload, created_at, synced_at) VALUES ('dependency', ?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![id, action, payload, t2, synced],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        let q_dep_create = dep_q("d1", "create", None, None);
        let dev = |issue: &str, kind: &str, old: Option<&str>, new: Option<&str>| {
            conn.execute(
                "INSERT INTO issue_events (issue_id, source, kind, old_ref, new_ref, created_at) VALUES (?1, 'local', ?2, ?3, ?4, ?5)",
                rusqlite::params![issue, kind, old, new, t1],
            )
            .unwrap();
        };
        dev("dep_a", "blocking", None, Some("dep_b"));
        dev("dep_b", "blocked_by", None, Some("dep_a"));
        // A removal whose edge row is gone.
        let q_dep_delete = dep_q(
            "gone",
            "delete",
            Some(r#"{"issue_remote_id":77,"remote_id":5}"#),
            None,
        );
        dev("dep_a", "blocking", Some("dep_b"), None);
        dev("dep_b", "blocked_by", Some("dep_a"), None);
        // An already-synced dependency entry does not count.
        conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, kind, direction, created_at, updated_at)
             VALUES ('d2', 'dep_a', 'dep_c', 'blocks', 'blocking', ?1, ?1)",
            [now],
        )
        .unwrap();
        dep_q("d2", "create", None, Some(now));
        dev("dep_c", "blocked_by", None, Some("dep_a"));
        // unqueued: local edit but nothing pending.
        ev("unqueued", "local", "title");
        // synced_only: local edit whose only entry is already synced.
        ev("synced_only", "local", "title");
        q("synced_only", "issue", Some(now));

        run(&conn).unwrap();

        let mut stmt = conn
            .prepare("SELECT issue_id, kind, sync_queue_id FROM issue_events ORDER BY issue_id, id")
            .unwrap();
        let rows: Vec<(String, String, Option<i64>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let row = |i: &str, k: &str, q: i64| (i.to_string(), k.to_string(), Some(q));
        assert_eq!(
            rows,
            vec![
                row("dep_a", "blocking", q_dep_create),
                row("dep_a", "blocking", q_dep_delete),
                row("dep_b", "blocked_by", q_dep_create),
                row("dep_b", "blocked_by", q_dep_delete),
                row("multi", "priority", q_multi),
                row("queued", "title", q_queued),
                row("two", "title", q_two_a),
                row("two", "priority", q_two_b),
                row("two", "status", q_two_b),
            ]
        );
    }

    #[test]
    fn upgrade_from_v33_deletes_archived_issues_and_drops_the_column() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 34) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute_batch(&format!(
            "INSERT INTO teams (id, name, identifier, archived_at, created_at, updated_at)
               VALUES ('t1', 'T', 'T', '{now}', '{now}', '{now}');
             INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
               VALUES ('l1', 'L', 0, 't1', '{now}', '{now}');
             INSERT INTO issues (id, title, priority, lane_id, team_id, remote_id, archived_at, created_at, updated_at)
               VALUES ('synced', 'a', 0, 'l1', 't1', 7, '{now}', '{now}', '{now}'),
                      ('local', 'b', 0, 'l1', 't1', NULL, '{now}', '{now}', '{now}');
             INSERT INTO issues (id, title, priority, lane_id, team_id, parent_issue_id, created_at, updated_at)
               VALUES ('live', 'c', 0, 'l1', 't1', 'synced', '{now}', '{now}');
             INSERT INTO comments (id, issue_id, body, created_at, updated_at)
               VALUES ('c1', 'synced', 'x', '{now}', '{now}'), ('c2', 'live', 'y', '{now}', '{now}');
             INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, created_at, updated_at)
               VALUES ('d1', 'synced', 'live', '{now}', '{now}');
             INSERT INTO sync_queue (entity_type, entity_id, action, created_at)
               VALUES ('issue', 'local', 'create', '{now}'), ('comment', 'c1', 'create', '{now}'),
                      ('issue', 'live', 'update', '{now}');
             INSERT INTO pull_cursors (team_id, resource, cursor)
               VALUES ('t1', 'issues', 'A'), ('t1', 'deleted', 'B');"
        ))
        .unwrap();

        run(&conn).unwrap();

        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM issues")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(ids, ["live"]);
        assert_eq!(
            count("SELECT COUNT(*) FROM issues WHERE parent_issue_id IS NOT NULL"),
            0
        );
        assert_eq!(count("SELECT COUNT(*) FROM comments"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM issue_dependencies"), 0);
        // Only the surviving issue's queued edit is still pending.
        let pending: String = conn
            .query_row(
                "SELECT entity_id FROM sync_queue WHERE synced_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pending, "live");
        // Issue cursors reset; other resources keep theirs.
        assert_eq!(
            count("SELECT COUNT(*) FROM pull_cursors WHERE resource = 'issues'"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM pull_cursors WHERE resource = 'deleted'"),
            1
        );
        // The team's archive state is untouched and the issue column is gone.
        assert_eq!(
            count("SELECT COUNT(*) FROM teams WHERE archived_at IS NOT NULL"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM pragma_table_info('issues') WHERE name = 'archived_at'"),
            0
        );
    }

    #[test]
    fn upgrade_from_v34_adds_the_issues_team_index_and_analyzes_it() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 35) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute_batch(&format!(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
               VALUES ('t1', 'T', 'T', '{now}', '{now}');
             INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
               VALUES ('l1', 'L', 0, 't1', '{now}', '{now}');
             INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
               VALUES ('i1', 'a', 0, 'l1', 't1', '{now}', '{now}'),
                      ('i2', 'b', 0, 'l1', 't1', '{now}', '{now}');"
        ))
        .unwrap();

        run(&conn).unwrap();

        let index_columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_index_info('idx_issues_team_deleted') ORDER BY seqno")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(index_columns, ["team_id", "deleted_at"]);
        // ANALYZE ran: the planner has statistics for the new index.
        let stats: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_stat1 WHERE idx = 'idx_issues_team_deleted'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stats, 1);
    }

    #[test]
    fn upgrade_from_v35_adds_the_open_tabs_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 36) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        assert!(!table_exists(&conn, "open_tabs"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "open_tabs"));
        let teams: i64 = conn
            .query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0))
            .unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v36_adds_the_page_column_and_keeps_stored_tabs() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 37) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES (0, 'team', 't1', 1)",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let page: Option<String> = conn
            .query_row("SELECT page FROM open_tabs WHERE position = 0", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(page, None);
    }

    #[test]
    fn upgrade_from_v37_adds_the_terminal_dirs_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 38) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();
        assert!(!table_exists(&conn, "team_terminal_dirs"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "team_terminal_dirs"));
        let teams: i64 = conn
            .query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0))
            .unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v38_adds_the_terminal_records_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 39) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();
        assert!(!table_exists(&conn, "terminal_records"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "terminal_records"));
        let teams: i64 = conn
            .query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0))
            .unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v39_adds_the_panel_states_table_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 40) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();
        assert!(!table_exists(&conn, "panel_states"));

        run(&conn).unwrap();

        assert!(table_exists(&conn, "panel_states"));
        let teams: i64 = conn
            .query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0))
            .unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn upgrade_from_v45_gives_each_open_tab_an_id_and_moves_panels_onto_them() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 46) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO open_tabs (position, kind, ref_id, is_active) VALUES
               (0, 'team', 't1', 1), (1, 'inbox', NULL, 0);
             INSERT INTO panel_states (tab_kind, tab_ref, visible, layout, panes, focused_pane)
               VALUES ('team', 't1', 1, 'grid', '[]', 0),
                      ('team', 'closed', 1, 'single', '[]', 0),
                      ('implicit', '', 0, 'columns', '[]', 0);",
        )
        .unwrap();

        run(&conn).unwrap();

        let ids: Vec<String> = conn
            .prepare("SELECT tab_id FROM open_tabs ORDER BY position")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert!(ids.iter().all(|id| id.len() == 32));
        // `layout` is gone after v50, so tell the rows apart by `visible`.
        let visible_of = |id: &str| -> Option<i64> {
            conn.query_row(
                "SELECT visible FROM panel_states WHERE tab_id = ?1",
                [id],
                |r| r.get(0),
            )
            .ok()
        };
        assert_eq!(visible_of(&ids[0]), Some(1));
        assert_eq!(visible_of(""), Some(0));
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM panel_states", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 2, "the panel of a Tab that isn't open is dropped");
    }

    #[test]
    fn upgrade_from_v48_adds_the_nullable_tree_column_and_keeps_rows() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version <= 48) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO panel_states (tab_id, visible, layout, panes, focused_pane)
             VALUES ('', 1, 'grid', '[]', 0)",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let tree: Option<String> = conn
            .query_row("SELECT tree FROM panel_states WHERE tab_id = ''", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(tree, None);
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM panel_states", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn upgrade_from_v49_drops_the_old_layout_columns_and_keeps_every_tree_group_and_height() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version <= 49) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute_batch(
            r#"INSERT INTO panel_states (tab_id, visible, height, layout, panes, focused_pane, splits, groups, tree)
               VALUES ('a', 1, 310.5, 'tree', '[]', 1, '[[0,0,0,0],[0,0,0,0]]',
                       '[{"tree":{"pane":"k3"},"focused":0}]', '{"pane":"k1"}'),
                      ('', 0, NULL, 'grid', '["k1",null,null,null]', 2, NULL, NULL, NULL);"#,
        )
        .unwrap();

        run(&conn).unwrap();

        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('panel_states') ORDER BY cid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(
            cols,
            [
                "tab_id",
                "visible",
                "height",
                "focused_pane",
                "groups",
                "tree",
                "claude"
            ]
        );
        type Row = (i64, Option<f64>, i64, Option<String>, Option<String>);
        let row = |id: &str| -> Row {
            conn.query_row(
                "SELECT visible, height, focused_pane, groups, tree FROM panel_states WHERE tab_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
        };
        assert_eq!(
            row("a"),
            (
                1,
                Some(310.5),
                1,
                Some(r#"[{"tree":{"pane":"k3"},"focused":0}]"#.into()),
                Some(r#"{"pane":"k1"}"#.into())
            )
        );
        assert_eq!(
            row(""),
            (0, None, 2, None, None),
            "a row with no tree is kept, to load as a default panel"
        );
    }

    #[test]
    fn upgrade_from_v46_puts_each_terminal_record_in_the_tab_for_its_project_else_its_team_else_a_new_one(
    ) {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 47) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES
               ('t1', 'T1', 'T1', 'x', 'x'), ('t2', 'T2', 'T2', 'x', 'x'), ('t3', 'T3', 'T3', 'x', 'x');
             INSERT INTO open_tabs (position, kind, ref_id, is_active, tab_id) VALUES
               (0, 'team', 't1', 1, 'tab-team-1'), (1, 'project', 'p1', 0, 'tab-project-1'),
               (2, 'team', 't2', 0, 'tab-team-2');
             INSERT INTO terminal_records (id, team_id, name, cwd, position, project_id) VALUES
               ('r-team', 't1', 'a', NULL, 0, NULL),
               ('r-project', 't1', 'b', NULL, 1, 'p1'),
               ('r-project-no-tab-team-has', 't2', 'c', '/w', 2, 'p9'),
               ('r-new-team', 't3', 'd', NULL, 3, NULL),
               ('r-new-team-2', 't3', 'e', NULL, 4, NULL),
               ('r-new-project', 't3', 'f', NULL, 5, 'p7');",
        )
        .unwrap();

        run(&conn).unwrap();

        let tab_of = |key: &str| -> String {
            conn.query_row(
                "SELECT tab_id FROM terminal_records WHERE id = ?1",
                [key],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(tab_of("r-team"), "tab-team-1");
        assert_eq!(tab_of("r-project"), "tab-project-1");
        assert_eq!(tab_of("r-project-no-tab-team-has"), "tab-team-2");
        assert_eq!(
            tab_of("r-new-team"),
            tab_of("r-new-team-2"),
            "records for one page share the new Tab"
        );
        assert_ne!(tab_of("r-new-team"), tab_of("r-new-project"));
        let new_tab = |tab: &str| -> (String, Option<String>, i64) {
            conn.query_row(
                "SELECT kind, ref_id, is_active FROM open_tabs WHERE tab_id = ?1",
                [tab],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        assert_eq!(
            new_tab(&tab_of("r-new-team")),
            ("team".into(), Some("t3".into()), 0)
        );
        assert_eq!(
            new_tab(&tab_of("r-new-project")),
            ("project".into(), Some("p7".into()), 0)
        );
        let tabs: i64 = conn
            .query_row("SELECT COUNT(*) FROM open_tabs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tabs, 5, "two Tabs were opened");
        // Every other column survives, and a record no longer goes with its team.
        let cwd: Option<String> = conn
            .query_row(
                "SELECT cwd FROM terminal_records WHERE id = 'r-project-no-tab-team-has'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cwd.as_deref(), Some("/w"));
        conn.execute("DELETE FROM teams WHERE id = 't3'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM terminal_records", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 6);
    }

    #[test]
    fn upgrade_from_v42_adds_the_team_role_column_and_keeps_teams() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 43) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        let role: Option<String> = conn
            .query_row("SELECT role FROM teams WHERE id = 't1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(role, None);
    }

    #[test]
    fn upgrade_from_v40_adds_the_sidebar_layout_tables_and_keeps_data() {
        let conn = open_mem();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 42) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', 'x', 'x')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        for table in [
            "sidebar_groups",
            "sidebar_group_teams",
            "sidebar_team_order",
            "sidebar_layout_state",
        ] {
            assert!(table_exists(&conn, table), "{table} missing");
        }
        let teams: i64 = conn
            .query_row("SELECT COUNT(*) FROM teams", [], |r| r.get(0))
            .unwrap();
        assert_eq!(teams, 1);
    }

    #[test]
    fn idempotent_when_run_twice() {
        let conn = open_mem();
        run(&conn).unwrap();
        run(&conn).unwrap();
        assert_eq!(
            applied_versions(&conn),
            merged().into_iter().map(|m| m.version).collect::<Vec<_>>()
        );
    }

    #[test]
    fn legacy_install_marks_v1_applied() {
        let conn = open_mem();
        // Simulate a pre-migration-runner DB by running v1 SQL only.
        conn.execute_batch(merged()[0].up).unwrap();
        assert!(table_exists(&conn, "teams"));
        assert!(!table_exists(&conn, "schema_migrations"));

        run(&conn).unwrap();

        // v1 should be marked applied without re-running, and v2..v8 newly applied.
        assert_eq!(
            applied_versions(&conn),
            merged().into_iter().map(|m| m.version).collect::<Vec<_>>()
        );
        assert!(table_exists(&conn, "projects"));
        assert!(table_exists(&conn, "issue_dependencies"));
        assert!(table_exists(&conn, "comments"));
    }

    #[test]
    fn legacy_data_preserved_through_upgrade() {
        let conn = open_mem();
        conn.execute_batch(merged()[0].up).unwrap();

        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'Old Team', 'OLD', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
             VALUES ('l1', 'Backlog', 0, 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
             VALUES ('i1', 'Old Issue', 2, 'l1', 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        run(&conn).unwrap();

        let team_name: String = conn
            .query_row("SELECT name FROM teams WHERE id='t1'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(team_name, "Old Team");

        let issue_title: String = conn
            .query_row("SELECT title FROM issues WHERE id='i1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(issue_title, "Old Issue");

        // v10 backfills a 'created' event, but v27 clears it: Activity now
        // comes from the server.
        let events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM issue_events WHERE issue_id='i1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(events, 0);

        // New columns exist on legacy rows.
        let counter: i64 = conn
            .query_row("SELECT issue_counter FROM teams WHERE id='t1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(counter, 0);
    }

    #[test]
    fn projects_status_nullable_keeps_rows_and_join_rows() {
        let conn = open_mem();
        // Stop before v12 to seed data under the old NOT NULL schema.
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 15) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects (id, team_id, name, status, created_at, updated_at)
             VALUES ('p1', 't1', 'P', 'started', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO labels (id, team_id, name, created_at, updated_at)
             VALUES ('lb', 't1', 'L', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_labels (project_id, label_id, created_at, updated_at)
             VALUES ('p1', 'lb', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();

        run(&conn).unwrap();

        let status: Option<String> = conn
            .query_row("SELECT status FROM projects WHERE id='p1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status.as_deref(), Some("started"));
        let joins: i64 = conn
            .query_row("SELECT COUNT(*) FROM project_labels", [], |r| r.get(0))
            .unwrap();
        assert_eq!(joins, 1, "rebuild must not cascade into project_labels");
        conn.execute(
            "INSERT INTO projects (id, team_id, name, status, created_at, updated_at)
             VALUES ('p2', 't1', 'Q', NULL, ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "foreign_keys restored");
    }

    #[test]
    fn comments_owner_rebuild_keeps_rows_and_allows_project_owner() {
        let conn = open_mem();
        // Seed under the old NOT NULL issue_id schema (before v20).
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);",
        )
        .unwrap();
        for m in merged().into_iter().filter(|m| m.version < 20) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        let now = "2026-01-01T00:00:00.000Z";
        for sql in [
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1', 'T', 'T', ?1, ?1)",
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1', 'B', 0, 't1', ?1, ?1)",
            "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES ('i1', 'I', 4, 'l1', 't1', ?1, ?1)",
            "INSERT INTO projects (id, team_id, name, created_at, updated_at) VALUES ('p1', 't1', 'P', ?1, ?1)",
            "INSERT INTO members (id, team_id, name, email, remote_id, created_at, updated_at) VALUES ('m1', 't1', 'M', 'm@x', 9, ?1, ?1)",
            "INSERT INTO comments (id, remote_id, issue_id, author_id, body, parent_id, created_at, updated_at) VALUES ('c1', 100, 'i1', 'm1', 'top', NULL, ?1, ?1)",
            "INSERT INTO comments (id, remote_id, issue_id, author_id, body, parent_id, created_at, updated_at) VALUES ('c2', NULL, 'i1', NULL, 'reply', 'c1', ?1, ?1)",
        ] {
            conn.execute(sql, rusqlite::params![now]).unwrap();
        }

        run(&conn).unwrap();

        type CommentRow = (
            String,
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<CommentRow> = conn
            .prepare("SELECT id, remote_id, issue_id, project_id, parent_id, author_id FROM comments ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "c1".into(),
                    Some(100),
                    Some("i1".into()),
                    None,
                    None,
                    Some("m1".into())
                ),
                (
                    "c2".into(),
                    None,
                    Some("i1".into()),
                    None,
                    Some("c1".into()),
                    None
                ),
            ]
        );

        // A project-owned comment stores; zero or two owners are rejected.
        conn.execute(
            "INSERT INTO comments (id, project_id, body, created_at, updated_at) VALUES ('c3', 'p1', 'b', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        for owners in ["NULL, NULL", "'i1', 'p1'"] {
            let bad = conn.execute(
                &format!("INSERT INTO comments (id, issue_id, project_id, body, created_at, updated_at) VALUES ('x', {owners}, 'b', ?1, ?1)"),
                rusqlite::params![now],
            );
            assert!(bad.is_err(), "owner {owners} should violate the CHECK");
        }
    }

    #[test]
    fn issue_activity_entries_unique_and_cascade() {
        let conn = open_mem();
        run(&conn).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute("INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t1','T','T',?1,?1)", rusqlite::params![now]).unwrap();
        conn.execute("INSERT INTO lanes (id, name, position, team_id, created_at, updated_at) VALUES ('l1','B',0,'t1',?1,?1)", rusqlite::params![now]).unwrap();
        conn.execute("INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at) VALUES ('i1','i',4,'l1','t1',?1,?1)", rusqlite::params![now]).unwrap();
        let ins = |cursor: &str| {
            conn.execute(
                "INSERT INTO issue_activity_entries (issue_id, entry_cursor, entry_type, created_at) VALUES ('i1', ?1, 'comment', ?2)",
                rusqlite::params![cursor, now],
            )
        };
        ins("comment:5").unwrap();
        ins("event:5").unwrap(); // same bare id, different type
        assert!(
            ins("comment:5").is_err(),
            "duplicate cursor must violate UNIQUE"
        );
        conn.execute("DELETE FROM issues WHERE id='i1'", [])
            .unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM issue_activity_entries", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 0, "rows cascade with the issue");
    }

    #[test]
    fn attachments_table_added_to_existing_db_and_checks_enums() {
        let conn = open_mem();
        conn.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);").unwrap();
        for m in merged().into_iter().filter(|m| m.version < 30) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        assert!(!table_exists(&conn, "attachments"));
        run(&conn).unwrap();
        assert!(table_exists(&conn, "attachments"));
        let ins = |kind: &str, state: &str| {
            conn.execute(
                "INSERT INTO attachments (id, owner_kind, owner_id, filename, created_at, upload_state)
                 VALUES (lower(hex(randomblob(8))), ?1, 'o', 'f', 'c', ?2)",
                rusqlite::params![kind, state],
            )
        };
        assert!(ins("issue", "synced").is_ok());
        assert!(ins("comment", "failed").is_ok());
        assert!(ins("team", "synced").is_err());
        assert!(ins("issue", "uploading").is_err());
    }

    #[test]
    fn issue_activity_entries_added_to_existing_db() {
        let conn = open_mem();
        conn.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);").unwrap();
        for m in merged().into_iter().filter(|m| m.version < 24) {
            conn.execute_batch(m.up).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations VALUES (?1, 'x')",
                rusqlite::params![m.version],
            )
            .unwrap();
        }
        assert!(!table_exists(&conn, "issue_activity_entries"));
        run(&conn).unwrap();
        assert!(table_exists(&conn, "issue_activity_entries"));
    }

    #[test]
    fn issue_dependencies_unique_constraint() {
        let conn = open_mem();
        run(&conn).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
             VALUES ('l1', 'B', 0, 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        for id in ["a", "b"] {
            conn.execute(
                "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
                 VALUES (?1, 'i', 4, 'l1', 't1', ?2, ?2)",
                rusqlite::params![id, now],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, created_at, updated_at)
             VALUES ('d1', 'a', 'b', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO issue_dependencies (id, blocking_issue_id, blocked_issue_id, created_at, updated_at)
             VALUES ('d2', 'a', 'b', ?1, ?1)",
            rusqlite::params![now],
        );
        assert!(
            dup.is_err(),
            "expected UNIQUE violation on duplicate dependency"
        );
    }

    #[test]
    fn issue_activity_state_one_row_per_issue_and_cascades() {
        let conn = open_mem();
        run(&conn).unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        conn.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at)
             VALUES ('t1', 'T', 'T', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO lanes (id, name, position, team_id, created_at, updated_at)
             VALUES ('l1', 'B', 0, 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO issues (id, title, priority, lane_id, team_id, created_at, updated_at)
             VALUES ('i1', 'i', 4, 'l1', 't1', ?1, ?1)",
            rusqlite::params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO issue_activity_state (issue_id, cursor, fully_fetched) VALUES ('i1', 'c', 1)",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO issue_activity_state (issue_id) VALUES ('i1')",
            [],
        );
        assert!(dup.is_err(), "at most one row per issue");

        conn.execute("DELETE FROM issues WHERE id = 'i1'", [])
            .unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM issue_activity_state", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 0, "state row should cascade with the issue");
    }
}
