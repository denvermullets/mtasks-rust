use super::probe::format_proc_start;
use super::test_support::{FakeProcesses, TempDir};
use super::*;

const STARTED: i64 = 1_796_524_775;

struct Fixture {
    home: TempDir,
    data: TempDir,
    procs: Arc<FakeProcesses>,
}

impl Fixture {
    fn new() -> Self {
        let home = TempDir::new();
        std::fs::create_dir_all(home.path().join("sessions")).unwrap();
        Fixture { home, data: TempDir::new(), procs: FakeProcesses::new() }
    }

    fn watcher(&self) -> Watcher {
        Watcher::new(WatcherConfig {
            claude_home: self.home.path().to_path_buf(),
            app_data: self.data.path().to_path_buf(),
            probe: self.procs.clone(),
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
    fx.write_raw(11, r#"{"sessionId":"only-id"}"#);
    fx.procs.start(12, STARTED);
    fx.write_raw(12, r#"{"cwd":"/x"}"#);
    let got = changes(w.scan());
    assert!(matches!(got.as_slice(), [SessionChange::Started(s)] if s.session_id == "only-id" && s.status.is_none()));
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
