use super::probe::format_proc_start;
use super::test_support::{FakeProcesses, TempDir};
use super::*;
use std::time::Duration;

mod archive;
mod gauges;
mod subagent;
mod tail;
mod usage;

const STARTED: i64 = 1_796_524_775;
/// The fixture's wall clock, epoch ms.
const NOW_MS: i64 = 1_800_000_000_000;

struct Fixture {
    home: TempDir,
    data: TempDir,
    claude_json: PathBuf,
    procs: Arc<FakeProcesses>,
}

impl Fixture {
    fn new() -> Self {
        let home = TempDir::new();
        std::fs::create_dir_all(home.path().join("sessions")).unwrap();
        let data = TempDir::new();
        let claude_json = data.path().join("dot-claude.json");
        Fixture { home, data, claude_json, procs: FakeProcesses::new() }
    }

    fn watcher(&self) -> Watcher {
        Watcher::new(WatcherConfig {
            claude_home: self.home.path().to_path_buf(),
            app_data: self.data.path().to_path_buf(),
            claude_json: self.claude_json.clone(),
            probe: self.procs.clone(),
            now_ms: Arc::new(|| NOW_MS),
        })
    }

    fn pid_file(&self, pid: i32) -> PathBuf {
        self.home.path().join("sessions").join(format!("{pid}.json"))
    }

    fn write_raw(&self, pid: i32, text: &str) {
        std::fs::write(self.pid_file(pid), text).unwrap();
    }

    /// A running session: process alive, pid file written.
    fn run_session(&self, pid: i32, session_id: &str, status: &str) {
        self.procs.start(pid, STARTED);
        self.write_session(pid, session_id, status, 1000);
    }

    fn write_session(&self, pid: i32, session_id: &str, status: &str, updated: i64) {
        self.write_raw(
            pid,
            &format!(
                r#"{{"pid":{pid},"sessionId":"{session_id}","cwd":"/work/app","procStart":"{}","kind":"interactive","name":"n","status":"{status}","statusUpdatedAt":{updated}}}"#,
                format_proc_start(STARTED)
            ),
        );
    }
}

fn changes(events: Vec<Event>) -> Vec<SessionChange> {
    events
        .into_iter()
        .flat_map(|e| match e {
            Event::SessionsChanged { changes, .. } => changes,
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn a_new_pid_file_for_a_live_pid_emits_started() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    assert!(w.scan().is_empty());
    fx.run_session(11, "sess-a", "idle");
    let got = changes(w.scan());
    assert_eq!(got.len(), 1);
    match &got[0] {
        SessionChange::Started(s) => {
            assert_eq!((s.pid, s.session_id.as_str()), (11, "sess-a"));
            assert_eq!(s.cwd.as_deref(), Some("/work/app"));
            assert_eq!(s.status, Some(Status::Idle));
            assert_eq!(s.kind.as_deref(), Some("interactive"));
        }
        other => panic!("expected Started, got {other:?}"),
    }
}

#[test]
fn removing_the_pid_file_emits_ended() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    std::fs::remove_file(fx.pid_file(11)).unwrap();
    assert!(matches!(changes(w.scan()).as_slice(), [SessionChange::Ended(s)] if s.pid == 11));
}

#[test]
fn a_killed_pid_emits_ended() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    fx.procs.kill(11);
    assert!(matches!(changes(w.scan()).as_slice(), [SessionChange::Ended(s)] if s.pid == 11));
}

#[test]
fn a_proc_start_mismatch_is_not_live() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    // The pid was reused by a different process that started later.
    fx.procs.start(11, STARTED + 3600);
    assert!(matches!(changes(w.scan()).as_slice(), [SessionChange::Ended(_)]));
    assert!(w.live().is_empty());
}

#[test]
fn a_dead_pid_with_a_leftover_file_never_starts() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.write_session(11, "sess-a", "idle", 1000);
    assert!(w.scan().is_empty());
}

#[test]
fn a_status_change_emits_one_status_event() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    fx.write_session(11, "sess-a", "busy", 2000);
    match changes(w.scan()).as_slice() {
        [SessionChange::StatusChanged(s)] => {
            assert_eq!(s.status, Some(Status::Busy));
            assert_eq!(s.status_updated_at, Some(2000));
        }
        other => panic!("expected one StatusChanged, got {other:?}"),
    }
}

#[test]
fn an_unchanged_tick_emits_nothing() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    assert!(w.scan().is_empty());
    assert!(w.scan().is_empty());
}

#[test]
fn a_malformed_pid_file_is_skipped_and_others_still_load() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.procs.start(12, STARTED);
    fx.write_raw(12, "{ not json");
    fx.procs.start(13, STARTED);
    fx.write_raw(13, "[1,2,3]");
    fx.run_session(11, "sess-a", "idle");
    let got = changes(w.scan());
    assert!(matches!(got.as_slice(), [SessionChange::Started(s)] if s.pid == 11));
}

#[test]
fn every_field_but_the_session_id_is_optional() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.procs.start(11, STARTED);
    // No procStart: a recent status time vouches for the live pid.
    fx.write_raw(11, &format!(r#"{{"sessionId":"only-id","statusUpdatedAt":{NOW_MS}}}"#));
    fx.procs.start(12, STARTED);
    fx.write_raw(12, r#"{"cwd":"/x"}"#);
    let got = changes(w.scan());
    assert!(matches!(got.as_slice(), [SessionChange::Started(s)] if s.session_id == "only-id" && s.status.is_none() && s.cwd.is_none()));
}

#[test]
fn only_numbered_json_files_are_read() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.procs.start(11, STARTED);
    std::fs::write(fx.home.path().join("sessions/11.key"), r#"{"sessionId":"secret"}"#).unwrap();
    std::fs::write(fx.home.path().join("sessions/notes.json"), r#"{"sessionId":"x"}"#).unwrap();
    assert!(w.scan().is_empty());
}

#[test]
fn a_missing_sessions_folder_is_just_no_sessions() {
    let fx = Fixture::new();
    std::fs::remove_dir_all(fx.home.path().join("sessions")).unwrap();
    assert!(fx.watcher().scan().is_empty());
}

#[test]
fn the_event_carries_the_full_live_list() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    fx.run_session(12, "sess-b", "busy");
    match w.scan().as_slice() {
        [Event::SessionsChanged { live, .. }] => {
            assert_eq!(live.iter().map(|s| s.pid).collect::<Vec<_>>(), vec![11, 12]);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn a_new_session_id_for_a_pid_ends_the_old_and_starts_the_new() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "old-id", "busy");
    w.scan();
    fx.write_session(11, "new-id", "idle", 2000);
    match changes(w.scan()).as_slice() {
        [SessionChange::Ended(old), SessionChange::Started(new), SessionChange::NewSessionId { pid, old: o, new: n }] => {
            assert_eq!(old.session_id, "old-id");
            assert_eq!(new.session_id, "new-id");
            assert_eq!((*pid, o.as_str(), n.as_str()), (11, "old-id", "new-id"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn the_pid_file_is_reread_every_scan_never_cached() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "first", "idle");
    w.scan();
    for (i, id) in ["second", "third"].iter().enumerate() {
        fx.write_session(11, id, "idle", 3000 + i as i64);
        w.scan();
        assert_eq!(w.live()[0].session_id, *id);
    }
}

fn write_transcript(fx: &Fixture, folder: &str, id: &str) -> PathBuf {
    let dir = fx.home.path().join("projects").join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{id}.jsonl"));
    std::fs::write(&path, "{}\n").unwrap();
    path
}

#[test]
fn the_transcript_path_comes_from_the_cwd() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    let path = write_transcript(&fx, "-work-app", "sess-a");
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    assert_eq!(w.live()[0].transcript.as_deref(), Some(path.as_path()));
}

#[test]
fn the_glob_fallback_finds_a_transcript_in_a_differently_named_folder() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    let path = write_transcript(&fx, "some-other-encoding", "sess-a");
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    assert_eq!(w.live()[0].transcript.as_deref(), Some(path.as_path()));
}

#[test]
fn a_transcript_created_after_the_session_starts_is_picked_up() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.scan();
    assert_eq!(w.live()[0].transcript, None);
    let path = write_transcript(&fx, "-work-app", "sess-a");
    assert!(matches!(changes(w.scan()).as_slice(), [SessionChange::StatusChanged(_)]));
    assert_eq!(w.live()[0].transcript.as_deref(), Some(path.as_path()));
}

fn recent_transcript_fixture(fx: &Fixture, age_ms: i64) {
    let path = write_transcript(fx, "-work-app", "sess-a");
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis((NOW_MS - age_ms) as u64);
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(at).unwrap();
    fx.procs.start(11, STARTED);
    // No procStart and an old status time: only the transcript can vouch.
    fx.write_raw(11, r#"{"sessionId":"sess-a","cwd":"/work/app","statusUpdatedAt":1000}"#);
}

#[test]
fn without_a_proc_start_a_recent_transcript_vouches_for_a_live_pid() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    recent_transcript_fixture(&fx, 60_000);
    assert!(matches!(changes(w.scan()).as_slice(), [SessionChange::Started(_)]));
}

#[test]
fn without_a_proc_start_a_stale_transcript_does_not() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    recent_transcript_fixture(&fx, 3 * 60 * 60 * 1000);
    assert!(w.scan().is_empty());
}

// Cadence: an injected clock (a Duration since the watcher started).

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The whole seconds in `from..=to` whose tick read the folder. The pid
/// file's status time moves every second, so a read shows up as an event.
fn reads_between(fx: &Fixture, w: &mut Watcher, from: u64, to: u64) -> Vec<u64> {
    let mut at = Vec::new();
    for t in from..=to {
        fx.write_session(11, "sess-a", "idle", 10_000 + t as i64);
        if !w.tick(secs(t)).is_empty() {
            at.push(t);
        }
    }
    at
}

fn screen_cmd(pane: bool) -> Command {
    Command::SetScreen { sessions_on_screen: vec![], any_claude_panel: pane }
}

#[test]
fn with_no_claude_panel_the_folder_is_read_every_10_seconds() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    assert_eq!(reads_between(&fx, &mut w, 0, 30), vec![0, 10, 20, 30]);
}

#[test]
fn with_a_claude_panel_open_it_is_read_every_2_seconds() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    w.tick(secs(0));
    w.command(screen_cmd(true), secs(0));
    assert_eq!(reads_between(&fx, &mut w, 1, 8), vec![2, 4, 6, 8]);
}

#[test]
fn closing_the_last_claude_panel_slows_back_to_10_seconds() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    w.command(screen_cmd(true), secs(0));
    w.tick(secs(0));
    w.command(screen_cmd(false), secs(1));
    assert_eq!(reads_between(&fx, &mut w, 1, 20), vec![10, 20]);
}

#[test]
fn an_unfocused_window_reads_once_a_minute_even_with_a_pane_open() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    w.command(screen_cmd(true), secs(0));
    w.tick(secs(0));
    w.command(Command::SetWindowFocus(false), secs(1));
    assert_eq!(reads_between(&fx, &mut w, 1, 125), vec![60, 120]);
}

#[test]
fn regaining_focus_catches_up_at_once() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    w.tick(secs(0));
    w.command(Command::SetWindowFocus(false), secs(1));
    fx.write_session(11, "sess-a", "busy", 99_000);
    assert!(w.tick(secs(5)).is_empty());
    w.command(Command::SetWindowFocus(true), secs(5));
    assert!(matches!(changes(w.tick(secs(5))).as_slice(), [SessionChange::StatusChanged(_)]));
}

#[test]
fn opening_a_claude_panel_reads_soon_rather_than_after_the_old_interval() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    w.tick(secs(0));
    fx.write_session(11, "sess-a", "busy", 99_000);
    w.command(screen_cmd(true), secs(3));
    assert_eq!(w.next_due(), secs(2));
    assert!(!w.tick(secs(3)).is_empty());
}

#[test]
fn an_idle_app_produces_no_events_and_a_tick_before_it_is_due_does_not_read() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let mut w = fx.watcher();
    assert!(!w.tick(secs(0)).is_empty());
    for t in 1..=300 {
        assert!(w.tick(secs(t)).is_empty(), "event at {t}s");
    }
    fx.write_session(11, "sess-a", "busy", 5);
    assert!(w.tick(secs(305)).is_empty());
}

#[test]
fn repeating_the_same_screen_does_not_move_the_schedule() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    w.tick(secs(0));
    let due = w.next_due();
    w.command(screen_cmd(false), secs(4));
    w.command(Command::SetWindowFocus(true), secs(4));
    assert_eq!(w.next_due(), due);
}

// Terminals: foreground pid -> session.

fn tab(n: u128) -> TabRef {
    uuid::Uuid::from_u128(n)
}

fn term(tab: TabRef, terminal: u64, pid: Option<i32>, focused: bool) -> TerminalFg {
    TerminalFg { tab, terminal, foreground_pid: pid, focused_in_tab: focused }
}

fn only_live(w: &Watcher) -> LiveSession {
    let live = w.live();
    assert_eq!(live.len(), 1);
    live[0].clone()
}

#[test]
fn a_session_whose_pid_is_a_terminals_foreground_pid_is_attributed_to_it() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.command(
        Command::SetTerminals(vec![term(tab(1), 7, Some(11), true), term(tab(2), 8, Some(99), true)]),
        secs(0),
    );
    w.tick(secs(0));
    let s = only_live(&w);
    let place = TerminalPlace { tab: tab(1), terminal: 7 };
    assert_eq!(s.terminal, Some(place));
    assert_eq!(s.class_for(&tab(1)), SessionClass::ThisTab(7));
    assert_eq!(s.class_for(&tab(2)), SessionClass::OtherTab(place));
    assert_eq!(w.focused_session(&tab(1)).map(|s| s.pid), Some(11));
    assert_eq!(w.focused_session(&tab(2)), None);
}

#[test]
fn a_session_with_no_matching_terminal_is_outside_the_app() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.command(Command::SetTerminals(vec![term(tab(1), 7, Some(50), true), term(tab(1), 8, None, false)]), secs(0));
    w.tick(secs(0));
    let s = only_live(&w);
    assert_eq!(s.terminal, None);
    assert_eq!(s.class_for(&tab(1)), SessionClass::Outside);
}

#[test]
fn only_the_focused_terminal_of_a_tab_is_its_focused_session() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.command(Command::SetTerminals(vec![term(tab(1), 7, Some(11), false), term(tab(1), 8, Some(50), true)]), secs(0));
    w.tick(secs(0));
    assert_eq!(w.focused_session(&tab(1)), None);
}

#[test]
fn moving_a_terminal_to_another_tab_reattributes_on_the_next_tick() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    w.command(Command::SetTerminals(vec![term(tab(1), 7, Some(11), true)]), secs(0));
    w.tick(secs(0));
    // Mid-interval (10s reads): the move is reported by the very next tick.
    w.command(Command::SetTerminals(vec![term(tab(2), 7, Some(11), true)]), secs(3));
    match changes(w.tick(secs(3))).as_slice() {
        [SessionChange::StatusChanged(s)] => {
            assert_eq!(s.class_for(&tab(2)), SessionClass::ThisTab(7));
            assert_eq!(s.class_for(&tab(1)), SessionClass::OtherTab(TerminalPlace { tab: tab(2), terminal: 7 }));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn resending_the_same_terminals_costs_nothing() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "sess-a", "idle");
    let terminals = vec![term(tab(1), 7, Some(11), true)];
    w.command(Command::SetTerminals(terminals.clone()), secs(0));
    w.tick(secs(0));
    let due = w.next_due();
    w.command(Command::SetTerminals(terminals), secs(3));
    assert_eq!(w.next_due(), due);
    assert!(w.tick(secs(3)).is_empty());
}

#[test]
fn clear_in_a_terminal_keeps_the_terminal_and_changes_the_session() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    fx.run_session(11, "old-id", "idle");
    w.command(Command::SetTerminals(vec![term(tab(1), 7, Some(11), true)]), secs(0));
    w.tick(secs(0));
    fx.write_session(11, "new-id", "idle", 5000);
    w.tick(secs(10));
    assert_eq!(w.focused_session(&tab(1)).map(|s| s.session_id), Some("new-id".to_string()));
}
