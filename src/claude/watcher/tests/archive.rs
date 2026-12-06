//! The Session archive through the watcher: a fixture Claude home, a test DB.

use super::*;
use crate::claude::archive;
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
fn live_session_events_come_in_the_same_tick_as_backfill_and_are_not_held_back() {
    let fx = Fixture::new();
    for i in 0..30 {
        append(&transcript(&fx, &format!("old-{i}")), &[msg("m1", "2026-11-01T10:00:00Z", 1, 1)]);
    }
    fx.run_session(10, "sess-live", "busy");
    let mut w = archived_watcher(&fx);
    let events = w.tick(secs(0));
    let started = events.iter().position(|e| matches!(e, Event::SessionsChanged { .. }));
    let progress = events.iter().position(|e| matches!(e, Event::BackfillProgress(_)));
    assert!(started.is_some() && progress.is_some(), "{events:?}");
    assert!(started < progress, "the live session is reported first");
    // Progress ends at done == total (small files: in the first chunk).
    let mut last = events.iter().rev().find_map(|e| match e {
        Event::BackfillProgress(p) => Some(*p),
        _ => None,
    });
    for n in 1..40 {
        for e in w.tick(secs(0) + n * archive::BACKFILL_GAP) {
            if let Event::BackfillProgress(p) = e {
                last = Some(p);
            }
        }
    }
    assert_eq!(last.map(|p| (p.done, p.total)), Some((30, 30)));
}

#[test]
fn a_truncated_and_rewritten_transcript_is_reimported_without_double_counting() {
    let fx = Fixture::new();
    let main = transcript(&fx, "outside");
    append(&main, &[msg("m1", "2026-12-01T10:00:00Z", 10, 1), msg("m2", "2026-12-01T10:10:00Z", 20, 1)]);
    let mut w = archived_watcher(&fx);
    w.tick(secs(0));
    archive::fixture::write(&main, &[msg("m1", "2026-12-01T10:00:00Z", 10, 1)]);
    w.tick(secs(301));
    let b = db::list_buckets(&conn(&fx), "outside").unwrap();
    assert_eq!((b.len(), b[0].input_tokens, b[0].requests), (1, 10, 1));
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

fn requests(fx: &Fixture, id: &str) -> i64 {
    db::list_buckets(&conn(fx), id).unwrap().iter().filter(|b| b.agent_id.is_none()).map(|b| b.requests).sum()
}

#[test]
fn a_session_on_screen_is_read_once_and_the_archive_still_gets_its_lines() {
    let fx = Fixture::new();
    fx.run_session(10, "sess-a", "busy");
    let main = transcript(&fx, "sess-a");
    append(&main, &[msg("m1", "2026-12-01T10:00:00Z", 10, 1), msg("m2", "2026-12-01T10:00:05Z", 10, 1)]);
    let mut w = archived_watcher(&fx);
    fx.show(&mut w, &["sess-a"], secs(0));
    w.tick(secs(0));
    // The archive's own periodic read left the tailed file alone.
    assert_eq!(w.archive.as_ref().unwrap().stats().bytes_read, 0);
    w.archive.as_mut().unwrap().flush_pending();
    assert_eq!(requests(&fx, "sess-a"), 2);

    append(&main, &[msg("m3", "2026-12-01T10:00:09Z", 10, 1)]);
    w.tick(secs(1));
    w.archive.as_mut().unwrap().flush_pending();
    assert_eq!(requests(&fx, "sess-a"), 3);
    assert_eq!(w.archive.as_ref().unwrap().stats().bytes_read, 0, "still never read twice");
}

#[test]
fn relaunching_with_a_session_on_screen_does_not_count_its_old_lines_again() {
    let fx = Fixture::new();
    fx.run_session(10, "sess-a", "busy");
    let main = transcript(&fx, "sess-a");
    append(&main, &[msg("m1", "2026-12-01T10:00:00Z", 10, 1), msg("m2", "2026-12-01T10:00:05Z", 10, 1)]);
    {
        let mut w = archived_watcher(&fx);
        fx.show(&mut w, &["sess-a"], secs(0));
        w.tick(secs(0));
        w.archive.as_mut().unwrap().flush_pending();
    }
    assert_eq!(requests(&fx, "sess-a"), 2);

    // A new run: the tail starts at the top of the file, the cursor is stored.
    append(&main, &[msg("m3", "2026-12-01T10:00:09Z", 10, 1)]);
    let mut w = archived_watcher(&fx);
    fx.show(&mut w, &["sess-a"], secs(0));
    w.tick(secs(0));
    w.archive.as_mut().unwrap().flush_pending();
    assert_eq!(requests(&fx, "sess-a"), 3, "m1 and m2 once, m3 once");
}
