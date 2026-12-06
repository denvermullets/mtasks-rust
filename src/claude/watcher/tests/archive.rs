//! The Session archive through the watcher: a fixture Claude home, a test DB.

use super::*;
use crate::claude::archive::fixture::{append, count, msg, opener_in, sub_msg};
use crate::db::claude_archive as db;

fn transcript(fx: &Fixture, id: &str) -> PathBuf {
    fx.home.path().join("projects").join("-work-app").join(format!("{id}.jsonl"))
}

fn archived_watcher(fx: &Fixture) -> Watcher {
    fx.watcher().with_archive(opener_in(fx.data.path()))
}

fn conn(fx: &Fixture) -> rusqlite::Connection {
    opener_in(fx.data.path())().unwrap()
}

#[test]
fn a_live_session_lands_in_the_archive_on_the_five_minute_flush() {
    let fx = Fixture::new();
    fx.run_session(10, "sess-a", "busy");
    let main = transcript(&fx, "sess-a");
    append(&main, &[msg("m1", "2026-12-01T10:00:00Z", 10, 1), msg("m1", "2026-12-01T10:00:00Z", 10, 1)]);
    let sub = main.with_extension("").join("subagents").join("agent-A.jsonl");
    append(&sub, &[sub_msg("a1", "A", "2026-12-01T10:10:00Z", 50)]);

    let mut w = archived_watcher(&fx);
    w.tick(secs(0));
    w.tick(secs(60));
    assert_eq!(count(&conn(&fx), "claude_token_buckets"), 0, "nothing written between flushes");
    w.tick(secs(300));

    let c = conn(&fx);
    assert!(db::get_session(&c, "sess-a").unwrap().is_some());
    assert_eq!(db::list_subagents(&c, "sess-a").unwrap().len(), 1);
    let buckets = db::list_buckets(&c, "sess-a").unwrap();
    assert_eq!(buckets.len(), 2, "main thread and Subagent are separate");
    assert_eq!(buckets.iter().find(|b| b.agent_id.is_none()).unwrap().requests, 1);
    assert_eq!(count(&c, "sync_queue"), 0);
}

#[test]
fn ending_a_session_flushes_its_final_buckets_and_end_time() {
    let fx = Fixture::new();
    fx.run_session(10, "sess-b", "busy");
    let main = transcript(&fx, "sess-b");
    append(&main, &[msg("m1", "2026-12-01T10:00:00Z", 10, 1)]);
    let mut w = archived_watcher(&fx);
    w.tick(secs(0));
    append(&main, &[msg("m2", "2026-12-01T10:20:00Z", 5, 1)]);
    fx.procs.kill(10);
    w.tick(secs(10));
    let c = conn(&fx);
    let s = db::get_session(&c, "sess-b").unwrap().unwrap();
    assert_eq!(s.ended_at.as_deref(), Some("2026-12-01T10:20:00.000Z"));
    assert_eq!(db::list_buckets(&c, "sess-b").unwrap()[0].requests, 2);
}

#[test]
fn a_transcript_with_no_pid_file_is_imported_by_the_first_scan() {
    let fx = Fixture::new();
    append(&transcript(&fx, "outside"), &[msg("m1", "2026-12-01T10:00:00Z", 10, 1)]);
    let mut w = archived_watcher(&fx);
    w.tick(secs(0));
    let c = conn(&fx);
    assert!(db::get_session(&c, "outside").unwrap().is_some());
    assert_eq!(db::list_buckets(&c, "outside").unwrap()[0].requests, 1);
}

#[test]
fn flush_now_writes_pending_buckets_and_acknowledges() {
    let fx = Fixture::new();
    fx.run_session(10, "sess-c", "busy");
    append(&transcript(&fx, "sess-c"), &[msg("m1", "2026-12-01T10:00:00Z", 10, 1)]);
    let mut w = archived_watcher(&fx);
    w.tick(secs(0));
    assert_eq!(count(&conn(&fx), "claude_token_buckets"), 0);
    let ack = FlushAck::new();
    w.command(Command::FlushNow(ack.clone()), secs(1));
    assert!(ack.wait(Duration::from_millis(10)));
    assert_eq!(count(&conn(&fx), "claude_token_buckets"), 1);
}
