//! Session end, flush-now and crash safety.

use super::fixture::*;
use super::tests::{fixture_session, secs, T0, T1, T2};
use crate::db::claude_archive as db;

#[test]
fn ending_a_session_reads_to_the_end_stamps_the_end_time_and_flushes() {
    let env = Env::new();
    fixture_session(&env, "s1");
    let main = env.main_path("s1");
    let mut imp = env.importer();
    let s = live("s1", main.clone());
    imp.set_live(&[s.clone()], secs(0));
    imp.tick(secs(0));
    // More arrives after the last read; the session then ends.
    append(
        &main,
        &[
            msg("m4", "2026-12-01T12:00:00Z", 4, 4),
            r#"{"type":"user","timestamp":"2026-12-01T12:30:00Z","message":{"content":"bye"}}"#.into(),
        ],
    );
    append(&env.sub_path("s1", "A"), &[sub_msg("a3", "A", "2026-12-01T12:10:00Z", 9)]);
    imp.set_live(&[], secs(10));
    imp.session_ended(&s);

    let conn = env.conn();
    let sess = db::get_session(&conn, "s1").unwrap().unwrap();
    assert_eq!(
        sess.ended_at.as_deref(),
        Some("2026-12-01T12:30:00.000Z"),
        "the last record's timestamp, even a non-usage one"
    );
    let buckets = db::list_buckets(&conn, "s1").unwrap();
    assert!(buckets.iter().any(|b| b.agent_id.is_none() && b.hour == "2026-12-01T12:00:00Z" && b.input_tokens == 4));
    assert!(buckets.iter().any(|b| b.agent_id.as_deref() == Some("A") && b.hour == "2026-12-01T12:00:00Z"));
    let sub = &db::list_subagents(&conn, "s1").unwrap()[0];
    assert_eq!(sub.ended_at.as_deref(), Some("2026-12-01T12:10:00.000Z"));
}

#[test]
fn flush_now_writes_pending_buckets_at_once() {
    let env = Env::new();
    fixture_session(&env, "s1");
    let mut imp = env.importer();
    imp.set_live(&[live("s1", env.main_path("s1"))], secs(0));
    imp.tick(secs(0));
    append(&env.main_path("s1"), &[msg("m9", T2, 1, 1)]);
    assert_eq!(count(&env.conn(), "claude_token_buckets"), 0);
    imp.flush_now();
    let b = db::list_buckets(&env.conn(), "s1").unwrap();
    assert_eq!(b.iter().find(|b| b.agent_id.is_none() && b.hour == "2026-12-01T11:00:00Z").unwrap().requests, 2);
}

/// Everything the archive holds for a session, in a comparable form.
fn archive_of(env: &Env, id: &str) -> String {
    let c = env.conn();
    let s = db::get_session(&c, id).unwrap().unwrap();
    format!("{:?}\n{:?}\n{:?}", s, db::list_subagents(&c, id).unwrap(), db::list_buckets(&c, id).unwrap())
}

#[test]
fn a_crash_between_flushes_loses_nothing_and_counts_nothing_twice() {
    let compaction = r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-12-01T10:40:00Z","compactMetadata":{"trigger":"auto","preTokens":100,"postTokens":10}}"#;
    // The same writes, with and without a kill. A response (m2) has a line
    // before the flush and another after it.
    let steps: [Vec<String>; 3] = [
        vec![msg("m1", T0, 10, 1), msg("m2", T1, 20, 2)],
        vec![msg("m2", T1, 20, 2), compaction.into(), msg("m3", T2, 30, 3)],
        vec![msg("m4", "2026-12-01T12:00:00Z", 1, 1), r#"{"type":"ai-title","aiTitle":"T"}"#.into()],
    ];

    let steady = Env::new();
    let mut imp = steady.importer();
    let s = live("s1", steady.main_path("s1"));
    for step in &steps {
        append(&steady.main_path("s1"), step);
        imp.set_live(&[s.clone()], secs(0));
        imp.flush_now();
    }
    imp.set_live(&[], secs(1));
    imp.session_ended(&s);

    let crashed = Env::new();
    let s = live("s1", crashed.main_path("s1"));
    let mut a = crashed.importer();
    append(&crashed.main_path("s1"), &steps[0]);
    a.set_live(&[s.clone()], secs(0));
    a.flush_now();
    append(&crashed.main_path("s1"), &steps[1]);
    a.tick(secs(0)); // read into memory only
    drop(a); // killed before the next flush: step 2 was never written
    let mut b = crashed.importer();
    b.set_live(&[s.clone()], secs(0));
    b.flush_now();
    append(&crashed.main_path("s1"), &steps[2]);
    b.flush_now();
    b.set_live(&[], secs(1));
    b.session_ended(&s);

    assert_eq!(archive_of(&crashed, "s1"), archive_of(&steady, "s1"));
    let buckets = db::list_buckets(&crashed.conn(), "s1").unwrap();
    assert_eq!(buckets.iter().map(|b| b.requests).sum::<i64>(), 4, "four distinct responses");
    assert_eq!(db::get_session(&crashed.conn(), "s1").unwrap().unwrap().compaction_count, 1);
}
