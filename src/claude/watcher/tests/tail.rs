//! Tailing sessions on screen into Transcript rows, Subagents and gauges.

use super::*;
use crate::claude::transcript::rows::Row;

pub fn at(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

pub fn prompt(text: &str, sec: u32) -> String {
    format!(
        r#"{{"type":"user","timestamp":"2026-12-01T10:00:{sec:02}Z","message":{{"content":"{text}"}}}}"#
    ) + "\n"
}

impl Fixture {
    /// `projects/-work-app/<id>.jsonl` for a session whose cwd is `/work/app`.
    pub fn transcript(&self, session_id: &str) -> PathBuf {
        let dir = self.home.path().join("projects").join("-work-app");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("{session_id}.jsonl"))
    }

    pub fn append(&self, path: &std::path::Path, text: &str) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    pub fn show(&self, w: &mut Watcher, ids: &[&str], now: Duration) {
        w.command(
            Command::SetScreen {
                sessions_on_screen: ids.iter().map(|s| s.to_string()).collect(),
                any_claude_panel: !ids.is_empty(),
            },
            now,
        );
    }
}

pub fn rows_events(events: &[Event]) -> Vec<&TranscriptRows> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TranscriptRows(r) => Some(r),
            _ => None,
        })
        .collect()
}

pub fn texts(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Prompt { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn opening_a_session_emits_all_rows_then_only_new_ones() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(prompt("one", 1) + &prompt("two", 2)));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    let got = rows_events(&events);
    assert_eq!(got.len(), 1);
    assert!(got[0].reset && got[0].agent_id.is_none());
    assert_eq!(texts(&got[0].appended), ["one", "two"]);

    fx.append(&file, &prompt("three", 3));
    assert!(rows_events(&w.tick(at(0))).is_empty(), "not due before a second has passed");
    let events = w.tick(at(1));
    let got = rows_events(&events);
    assert_eq!(got.len(), 1);
    assert!(!got[0].reset);
    assert_eq!(texts(&got[0].appended), ["three"]);
}

#[test]
fn a_partial_last_line_is_emitted_once_completed() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    let whole = prompt("later", 2);
    let (head, tail) = whole.split_at(30);
    fx.append(&file, &(prompt("first", 1) + head));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    assert_eq!(texts(&rows_events(&events)[0].appended), ["first"]);
    assert!(rows_events(&w.tick(at(1))).is_empty());
    fx.append(&file, tail);
    let events = w.tick(at(2));
    assert_eq!(texts(&rows_events(&events)[0].appended), ["later"]);
}

#[test]
fn an_unchanged_file_produces_no_event() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &prompt("one", 1));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    assert_eq!(rows_events(&w.tick(at(0))).len(), 1);
    for s in 1..5 {
        assert!(rows_events(&w.tick(at(s))).is_empty());
    }
}

#[test]
fn an_unchanged_file_is_not_opened() {
    use super::super::tail::FileTail;
    let fx = Fixture::new();
    let file = fx.transcript("sess-a");
    fx.append(&file, &prompt("one", 1));
    let mut tail = FileTail::new(file.clone());
    assert!(tail.poll().is_some());
    // Same size, content swapped: a poll that opened the file would still
    // find nothing new, so check by making it unopenable instead.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = std::fs::File::open(&file).is_err();
    assert!(tail.poll().is_none());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    if unreadable {
        // Growth needs the file: now it can be opened and read.
        fx.append(&file, &prompt("two", 2));
        assert!(tail.poll().is_some());
    }
}

#[test]
fn leaving_the_screen_stops_events_and_drops_rows() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &prompt("one", 1));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    w.tick(at(0));
    fx.show(&mut w, &[], at(1));
    assert!(w.open.is_empty());
    fx.append(&file, &prompt("two", 2));
    assert!(rows_events(&w.tick(at(2))).is_empty());
    assert!(rows_events(&w.tick(at(70))).is_empty());
    // Back on screen: read again from the start.
    fx.show(&mut w, &["sess-a"], at(71));
    let events = w.tick(at(71));
    let got = rows_events(&events);
    assert!(got[0].reset);
    assert_eq!(texts(&got[0].appended), ["one", "two"]);
}

#[test]
fn next_due_wakes_for_a_visible_session() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    w.tick(at(0));
    fx.show(&mut w, &["sess-a"], at(1));
    w.tick(at(1));
    assert_eq!(w.next_due(), at(2));
}

#[test]
fn a_rewritten_shorter_file_is_read_again_from_the_start() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(prompt("one", 1) + &prompt("two", 2)));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    w.tick(at(0));
    std::fs::write(&file, prompt("new", 3)).unwrap();
    let events = w.tick(at(1));
    let got = rows_events(&events);
    assert!(got[0].reset);
    assert_eq!(texts(&got[0].appended), ["new"]);
}
