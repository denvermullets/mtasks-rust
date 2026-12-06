//! The catch-up scan of `projects/`.

use super::fixture::*;
use super::tests::{fixture_session, secs, T2};
use super::SCAN_EVERY;
use crate::db::claude_archive as db;

#[test]
fn a_transcript_nobody_is_running_is_imported_on_the_first_scan() {
    let env = Env::new();
    fixture_session(&env, "old");
    let mut imp = env.importer();
    imp.tick(secs(0));

    let conn = env.conn();
    let s = db::get_session(&conn, "old").unwrap().unwrap();
    assert_eq!(s.title.as_deref(), Some("A title"));
    assert_eq!(s.ended_at.as_deref(), Some("2026-12-01T11:05:00.000Z"), "not running: it has ended");
    assert_eq!(db::list_subagents(&conn, "old").unwrap().len(), 1);
    assert_eq!(db::list_buckets(&conn, "old").unwrap().len(), 4);
    assert_eq!(count(&conn, "sync_queue"), 0);
}

#[test]
fn a_scan_with_nothing_changed_opens_no_file_and_writes_nothing() {
    let env = Env::new();
    fixture_session(&env, "old");
    let mut imp = env.importer();
    imp.tick(secs(0));
    let before = imp.stats();
    assert!(before.writes > 0);
    imp.tick(SCAN_EVERY);
    imp.tick(SCAN_EVERY * 2);
    assert_eq!(imp.stats(), before);
}

#[test]
fn an_unchanged_file_is_not_opened_after_a_restart_either() {
    let env = Env::new();
    fixture_session(&env, "old");
    env.importer().tick(secs(0));
    let mut again = env.importer();
    again.tick(secs(0));
    assert_eq!(again.stats().files_opened, 0);
    assert_eq!(again.stats().writes, 0);
}

#[test]
fn appending_imports_only_the_new_lines() {
    let env = Env::new();
    fixture_session(&env, "old");
    let mut imp = env.importer();
    imp.tick(secs(0));
    let first_bytes = imp.stats().bytes_read;
    append(&env.main_path("old"), &[msg("m9", T2, 100, 1)]);
    imp.tick(SCAN_EVERY);
    let buckets = db::list_buckets(&env.conn(), "old").unwrap();
    let hour = buckets.iter().find(|b| b.agent_id.is_none() && b.hour == "2026-12-01T11:00:00Z").unwrap();
    assert_eq!((hour.input_tokens, hour.requests), (130, 2), "m3 once, m9 once");
    let line = msg("m9", T2, 100, 1).len() as u64 + 1;
    assert_eq!(imp.stats().bytes_read - first_bytes, line, "only the appended line was read");
}

#[test]
fn a_running_sessions_file_is_left_to_the_live_path() {
    let env = Env::new();
    fixture_session(&env, "run");
    let mut imp = env.importer();
    imp.set_live(&[live("run", env.main_path("run"))], secs(0));
    imp.tick(secs(0)); // live read, no flush yet
    imp.tick(SCAN_EVERY - secs(1));
    assert_eq!(count(&env.conn(), "claude_token_buckets"), 0);
}
