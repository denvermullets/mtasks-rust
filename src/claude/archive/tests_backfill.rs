//! The first backfill: chunked, resumable, with progress.

use std::time::Duration;

use super::fixture::*;
use super::tests::fixture_session;
use super::{BackfillProgress, BACKFILL_GAP};
use crate::db::claude_archive as db;

fn at(n: u32) -> Duration {
    BACKFILL_GAP * n
}

fn big_folder(env: &Env, sessions: usize) {
    for i in 0..sessions {
        fixture_session(env, &format!("s{i}"));
    }
}

fn total_requests(env: &Env, sessions: usize) -> Vec<i64> {
    let c = env.conn();
    (0..sessions)
        .map(|i| db::list_buckets(&c, &format!("s{i}")).unwrap().iter().map(|b| b.requests).sum())
        .collect()
}

#[test]
fn backfill_works_through_the_folder_in_chunks_and_reports_files_done_of_total() {
    let env = Env::new();
    big_folder(&env, 3); // 6 files: 3 mains and 3 Subagents
    let mut imp = env.importer().with_chunk(1); // about one file per chunk
    let mut seen = Vec::new();
    for n in 0..20 {
        seen.extend(imp.tick(at(n)));
    }
    assert_eq!(seen.first(), Some(&BackfillProgress { done: 0, total: 6 }));
    assert_eq!(seen.last(), Some(&BackfillProgress { done: 6, total: 6 }));
    assert!(seen.windows(2).all(|w| w[0].done <= w[1].done), "{seen:?}");
    assert!(seen.len() > 3, "progress arrives chunk by chunk: {seen:?}");
    // Nothing more once finished.
    assert!(imp.tick(at(30)).is_empty());
    assert_eq!(total_requests(&env, 3), [5, 5, 5]);
}

#[test]
fn a_chunk_stays_within_its_budget_of_files() {
    let env = Env::new();
    big_folder(&env, 4);
    let mut imp = env.importer().with_chunk(1);
    imp.tick(at(0));
    assert!(imp.stats().writes <= 1, "one file per chunk: {:?}", imp.stats());
    // Not due again before the gap.
    let before = imp.stats();
    imp.tick(at(0) + BACKFILL_GAP / 2);
    assert_eq!(imp.stats(), before);
}

#[test]
fn stopping_mid_backfill_and_restarting_imports_each_file_exactly_once() {
    let env = Env::new();
    big_folder(&env, 4);
    let mut first = env.importer().with_chunk(1);
    first.tick(at(0));
    first.tick(at(1));
    first.tick(at(2));
    drop(first); // quit or crash part way
    assert!(total_requests(&env, 4).iter().any(|r| *r == 0), "it really was interrupted");

    let mut second = env.importer().with_chunk(1);
    for n in 0..20 {
        second.tick(at(n));
    }
    assert_eq!(total_requests(&env, 4), [5, 5, 5, 5]);
}
