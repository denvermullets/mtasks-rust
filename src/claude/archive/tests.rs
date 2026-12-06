use std::io::Write;
use std::time::Duration;

use super::fixture::*;
use crate::db::claude_archive as db;

pub(super) const T0: &str = "2026-12-01T10:00:00Z";
pub(super) const T1: &str = "2026-12-01T10:30:00Z";
pub(super) const T2: &str = "2026-12-01T11:05:00Z";

pub(super) fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A session with duplicate content-block lines, an hour change, a title, a
/// first prompt and one Subagent with a sidecar.
pub(super) fn fixture_session(env: &Env, id: &str) {
    let main = env.main_path(id);
    append(
        &main,
        &[
            r#"{"type":"user","timestamp":"2026-12-01T09:59:00Z","cwd":"/w/app","gitBranch":"main","version":"2.1.0","message":{"role":"user","content":"hello there"}}"#.into(),
            msg("m1", T0, 10, 1),
            msg("m1", T0, 10, 1),
            msg("m2", T1, 20, 2),
            r#"{"type":"ai-title","aiTitle":"A title"}"#.into(),
            msg("m3", T2, 30, 3),
        ],
    );
    append(&env.sub_path(id, "A"), &[sub_msg("a1", "A", T1, 100), sub_msg("a1", "A", T1, 100), sub_msg("a2", "A", T2, 7)]);
    std::fs::write(
        env.sub_path(id, "A").with_extension("meta.json"),
        r#"{"agentType":"general-purpose","description":"dig","model":"claude-sonnet-5-5"}"#,
    )
    .unwrap();
}

#[test]
fn a_flush_writes_the_session_its_subagents_and_deduped_hourly_buckets() {
    let env = Env::new();
    fixture_session(&env, "s1");
    let mut imp = env.importer();
    imp.set_live(&[live("s1", env.main_path("s1"))], secs(0));
    imp.tick(secs(0));
    imp.tick(secs(300));

    let conn = env.conn();
    let s = db::get_session(&conn, "s1").unwrap().unwrap();
    assert_eq!(s.title.as_deref(), Some("A title"));
    assert_eq!(s.first_prompt.as_deref(), Some("hello there"));
    assert_eq!(
        (s.cwd.as_deref(), s.git_branch.as_deref(), s.version.as_deref()),
        (Some("/w/app"), Some("main"), Some("2.1.0"))
    );
    assert_eq!(s.started_at.as_deref(), Some("2026-12-01T09:59:00.000Z"));
    assert_eq!(s.ended_at, None, "still live: no end time yet");
    let subs = db::list_subagents(&conn, "s1").unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(
        (subs[0].agent_type.as_deref(), subs[0].description.as_deref(), subs[0].model.as_deref()),
        (Some("general-purpose"), Some("dig"), Some("claude-sonnet-5-5"))
    );

    let buckets = db::list_buckets(&conn, "s1").unwrap();
    let main: Vec<_> = buckets.iter().filter(|b| b.agent_id.is_none()).collect();
    // The 10:00 hour holds m1 once (deduped) and m2; 11:00 holds m3.
    assert_eq!(main.len(), 2);
    assert_eq!(
        (main[0].hour.as_str(), main[0].input_tokens, main[0].output_tokens, main[0].requests),
        ("2026-12-01T10:00:00Z", 30, 3, 2)
    );
    assert_eq!((main[1].hour.as_str(), main[1].input_tokens, main[1].requests), ("2026-12-01T11:00:00Z", 30, 1));
    // Subagent buckets are their own and not in the parent's.
    let sub: Vec<_> = buckets.iter().filter(|b| b.agent_id.as_deref() == Some("A")).collect();
    assert_eq!(
        sub.iter().map(|b| (b.hour.as_str(), b.input_tokens, b.requests)).collect::<Vec<_>>(),
        [("2026-12-01T10:00:00Z", 100, 1), ("2026-12-01T11:00:00Z", 7, 1)]
    );
    assert!(db::get_cursor(&conn, &env.main_path("s1").to_string_lossy()).unwrap().is_some());
    assert_eq!(count(&conn, "sync_queue"), 0);
}

#[test]
fn nothing_is_written_between_flushes() {
    let env = Env::new();
    fixture_session(&env, "s1");
    let mut imp = env.importer();
    imp.set_live(&[live("s1", env.main_path("s1"))], secs(0));
    imp.tick(secs(0));
    append(&env.main_path("s1"), &[msg("m4", T2, 5, 5)]);
    imp.tick(secs(60));
    imp.tick(secs(120));
    let conn = env.conn();
    for table in ["claude_sessions", "claude_subagents", "claude_token_buckets", "claude_import_cursors"] {
        assert_eq!(count(&conn, table), 0, "{table} before the flush");
    }
    imp.tick(secs(300));
    assert_eq!(count(&conn, "claude_sessions"), 1);
    let buckets = db::list_buckets(&conn, "s1").unwrap();
    let late = buckets.iter().find(|b| b.agent_id.is_none() && b.hour == "2026-12-01T11:00:00Z").unwrap();
    assert_eq!((late.input_tokens, late.requests), (35, 2), "the line appended before the flush is in it");
}

#[test]
fn lines_without_usage_are_skipped_without_a_parse() {
    // A broken line with no usage is skipped silently; the usage line after it counts.
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[r#"{"type":"user","message":{"content":"first"}}"#.into(), "{broken".into(), msg("m1", T0, 1, 1)]);
    let mut imp = env.importer();
    imp.set_live(&[live("s1", main)], secs(0));
    imp.tick(secs(0));
    imp.flush_pending();
    assert_eq!(db::list_buckets(&env.conn(), "s1").unwrap().len(), 1);
}

#[test]
fn a_partial_last_line_waits_for_its_newline() {
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[msg("m1", T0, 1, 1)]);
    let whole = msg("m2", T0, 2, 2);
    write!(std::fs::OpenOptions::new().append(true).open(&main).unwrap(), "{}", &whole[..40]).unwrap();
    let mut imp = env.importer();
    imp.set_live(&[live("s1", main.clone())], secs(0));
    imp.tick(secs(0));
    imp.flush_pending();
    assert_eq!(db::list_buckets(&env.conn(), "s1").unwrap()[0].requests, 1);
    // The rest of the line arrives: counted once.
    writeln!(std::fs::OpenOptions::new().append(true).open(&main).unwrap(), "{}", &whole[40..]).unwrap();
    imp.tick(secs(60));
    imp.flush_pending();
    let b = &db::list_buckets(&env.conn(), "s1").unwrap()[0];
    assert_eq!((b.requests, b.input_tokens), (2, 3));
}
