//! Files that change underneath the archive: shrunk, rewritten, folded copies.

use super::fixture::*;
use super::tests::{fixture_session, secs, T0, T1, T2};
use super::SCAN_EVERY;
use crate::db::claude_archive as db;

fn totals(env: &Env, id: &str) -> (i64, i64, i64) {
    let b = db::list_buckets(&env.conn(), id).unwrap();
    (b.iter().map(|b| b.input_tokens).sum(), b.iter().map(|b| b.output_tokens).sum(), b.iter().map(|b| b.requests).sum())
}

#[test]
fn truncating_and_rewriting_a_file_gives_the_new_totals_without_double_counting() {
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[msg("m1", T0, 10, 1), msg("m2", T1, 20, 2), msg("m3", T2, 30, 3)]);
    let mut imp = env.importer();
    imp.tick(secs(0));
    assert_eq!(totals(&env, "s1"), (60, 6, 3));

    // Rewritten shorter: m1 and a new m4.
    write(&main, &[msg("m1", T0, 10, 1), msg("m4", T1, 5, 5)]);
    imp.tick(SCAN_EVERY);
    assert_eq!(totals(&env, "s1"), (15, 6, 2));
    // The cursor follows the new file: a further append is just added.
    append(&main, &[msg("m5", T2, 1, 1)]);
    imp.tick(SCAN_EVERY * 2);
    assert_eq!(totals(&env, "s1"), (16, 7, 3));
}

#[test]
fn changing_the_first_bytes_reimports_even_when_the_file_grew() {
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[msg("m1", T0, 10, 1), msg("m2", T1, 20, 2)]);
    let mut imp = env.importer();
    imp.tick(secs(0));
    // Same session, a different history that is longer than before.
    write(&main, &[msg("n1", T0, 1, 1), msg("n2", T1, 2, 1), msg("n3", T2, 3, 1), msg("n4", T2, 4, 1)]);
    imp.tick(SCAN_EVERY);
    assert_eq!(totals(&env, "s1"), (10, 4, 4));
}

#[test]
fn a_rewrite_found_after_a_restart_is_reimported_too() {
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[msg("m1", T0, 10, 1), msg("m2", T1, 20, 2)]);
    env.importer().tick(secs(0));
    write(&main, &[msg("z1", T0, 7, 7)]);
    env.importer().tick(secs(0));
    assert_eq!(totals(&env, "s1"), (7, 7, 1));
}

#[test]
fn a_superseded_file_folds_into_its_session_without_double_counting() {
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[msg("m1", T0, 10, 1), msg("m2", T1, 20, 2)]);
    let mut imp = env.importer();
    imp.tick(secs(0));
    // Claude Code set an older copy aside: it holds m2 (also in the live file) and m0.
    let old = main.with_file_name("s1.jsonl.superseded-1700000000");
    append(&old, &[msg("m0", T0, 100, 1), msg("m2", T1, 20, 2)]);
    imp.tick(SCAN_EVERY);
    assert_eq!(totals(&env, "s1"), (130, 4, 3), "m0 added; m2 counted once");
    let orphan = main.with_file_name("s1.jsonl.orphaned-1700000001");
    append(&orphan, &[msg("o1", T2, 1000, 1)]);
    imp.tick(SCAN_EVERY * 2);
    assert_eq!(totals(&env, "s1"), (1130, 5, 4));
    assert_eq!(db::list_sessions(&env.conn()).unwrap().len(), 1, "same session, no new one");
}

#[test]
fn a_folded_copy_found_after_a_restart_does_not_double_count_shared_responses() {
    let env = Env::new();
    let main = env.main_path("s1");
    append(&main, &[msg("m1", T0, 10, 1), msg("m2", T1, 20, 2)]);
    env.importer().tick(secs(0));
    append(&main.with_file_name("s1.jsonl.superseded-1"), &[msg("m2", T1, 20, 2), msg("m0", T0, 1, 1)]);
    env.importer().tick(secs(0));
    assert_eq!(totals(&env, "s1"), (31, 4, 3));
}

#[test]
fn a_swept_file_leaves_its_archive_rows_alone() {
    let env = Env::new();
    fixture_session(&env, "gone");
    let mut imp = env.importer();
    imp.tick(secs(0));
    let before = totals(&env, "gone");
    std::fs::remove_dir_all(env.main_path("gone").parent().unwrap()).unwrap();
    imp.tick(SCAN_EVERY);
    env.importer().tick(secs(0));
    assert_eq!(totals(&env, "gone"), before);
    assert!(db::get_session(&env.conn(), "gone").unwrap().is_some());
    assert_eq!(db::list_subagents(&env.conn(), "gone").unwrap().len(), 1);
}

#[test]
fn reimporting_existing_files_keeps_totals_and_spares_swept_sessions() {
    let env = Env::new();
    fixture_session(&env, "kept");
    fixture_session(&env, "swept");
    let mut imp = env.importer();
    imp.tick(secs(0));
    let (kept, swept) = (totals(&env, "kept"), totals(&env, "swept"));
    std::fs::remove_file(env.main_path("swept")).unwrap();
    std::fs::remove_dir_all(env.sub_path("swept", "A").parent().unwrap().parent().unwrap()).unwrap();

    imp.reimport_existing();
    imp.tick(secs(1));
    assert_eq!(totals(&env, "kept"), kept, "read again, not counted twice");
    assert_eq!(totals(&env, "swept"), swept, "no file left to re-read: what was extracted stays");
}

#[test]
fn an_archive_built_by_an_older_parser_is_rebuilt_once_and_a_current_one_is_left_alone() {
    let env = Env::new();
    fixture_session(&env, "kept");
    env.importer().tick(secs(0));
    assert_eq!(db::parser_version(&env.conn()).unwrap(), super::PARSER_VERSION, "a first run stamps the version");
    let before = totals(&env, "kept");

    // The same version again: nothing is read.
    let mut same = env.importer();
    same.tick(secs(0));
    assert_eq!(same.stats().bytes_read, 0);

    // Built by an older parser: what it missed is extracted on this launch.
    let conn = env.conn();
    db::set_parser_version(&conn, super::PARSER_VERSION - 1).unwrap();
    conn.execute("UPDATE claude_sessions SET title = NULL, first_prompt = NULL", []).unwrap();
    let mut newer = env.importer();
    newer.tick(secs(0));
    assert!(newer.stats().bytes_read > 0);
    assert_eq!(db::get_session(&env.conn(), "kept").unwrap().unwrap().title.as_deref(), Some("A title"));
    assert_eq!(totals(&env, "kept"), before, "rebuilt, not counted twice");
    assert_eq!(db::parser_version(&env.conn()).unwrap(), super::PARSER_VERSION);
}
