use std::time::{Duration, Instant};

use jait_host::status;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, NeedKind, TerminalState};
use jait_term::engine::Cmd;

/// Every wait polls a condition; this is only how long a broken Host takes to
/// fail, so it is generous for a loaded machine. Programs that must stay up
/// sleep far past it (`sleep 600`, killed at shutdown), so a failure showing
/// `ended: Some(Exited)` means the shell died early, not that it ran out.
const DEADLINE: Duration = Duration::from_secs(90);

async fn open(host: &TestHost, program: Vec<&str>) -> (TestClient, String) {
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    let args = program[1..].iter().map(|s| s.to_string()).collect();
    host.host().ctx().live.set_program(Some((program[0].into(), args)));
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    (c, id)
}

/// Tick (real clock) until `want` holds on the roster entry, or panic.
async fn until(host: &TestHost, id: &str, what: &str, want: impl Fn(TerminalState, bool) -> bool) {
    let ctx = host.host().ctx();
    let end = Instant::now() + DEADLINE;
    loop {
        status::tick(ctx, Instant::now());
        let e = ctx.roster.get(id).unwrap();
        if want(e.state, e.busy) {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}; roster {e:?}; need {:?}", ctx.status.need(id));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A file a test creates to end a program that waits for it (never wall-clock).
fn gate_path(host: &TestHost) -> String {
    host.data_dir().join("gate").to_string_lossy().into_owned()
}

fn type_line(host: &TestHost, id: &str, line: &str) {
    host.host().ctx().live.with_running(id, |r| r.engine.send(Cmd::Paste(format!("{line}\r")))).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_program_is_busy_then_not_busy() {
    let host = TestHost::start();
    let (_c, id) = open(&host, vec!["/bin/sh", "-i"]).await;
    until(&host, &id, "idle shell", |s, b| s == TerminalState::Idle && !b).await;
    // The program runs until the test opens the gate, so no load can make it
    // finish before it has been seen busy.
    let gate = gate_path(&host);
    type_line(&host, &id, &format!("sh -c 'until [ -e {gate} ]; do sleep 0.1; done'"));
    until(&host, &id, "busy", |_, b| b).await;
    std::fs::write(&gate, "").unwrap();
    until(&host, &id, "not busy after the gate opens", |_, b| !b).await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cpu_busy_program_is_working_then_idle() {
    let host = TestHost::start();
    let (_c, id) = open(&host, vec!["/bin/sh", "-i"]).await;
    let gate = gate_path(&host);
    type_line(&host, &id, &format!("perl -e '1 until -e $ARGV[0]' {gate}"));
    until(&host, &id, "working", |s, b| s == TerminalState::Working && b).await;
    std::fs::write(&gate, "").unwrap();
    // The program ends: back at the prompt; Working lingers up to 10 s, then Idle.
    until(&host, &id, "idle again", |s, b| s == TerminalState::Idle && !b).await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_program_is_idle() {
    let host = TestHost::start();
    let (_c, id) = open(&host, vec!["/bin/sh", "-i"]).await;
    type_line(&host, &id, "sleep 30");
    until(&host, &id, "busy", |_, b| b).await;
    // The first reading of a new group can read active; let it settle past the linger.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let far = Instant::now() + Duration::from_secs(60);
    status::tick(host.host().ctx(), far);
    assert_eq!(host.host().ctx().roster.get(&id).unwrap().state, TerminalState::Idle);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notification_from_an_unattached_terminal_needs_you() {
    let host = TestHost::start();
    let (mut c, id) = open(&host, vec!["/bin/sh", "-c", "printf '\\033]9;hello\\007'; sleep 600"]).await;
    c.call(Call::Detach { terminal_id: id.clone() }).await;
    until(&host, &id, "needs you", |s, _| s == TerminalState::NeedsYou).await;
    assert!(host.host().ctx().status.need(&id).is_some());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_sampled_with_no_open_terminal() {
    let host = TestHost::start();
    let ctx = host.host().ctx();
    status::tick(ctx, Instant::now());
    assert_eq!(ctx.status.tracked(), 0);
    let (_c, id) = open(&host, vec!["/bin/sh", "-i"]).await;
    until(&host, &id, "idle shell", |s, _| s == TerminalState::Idle).await;
    assert_eq!(ctx.status.tracked(), 1);
    assert!(ctx.stop_terminal(&id).await);
    // The Host's own sampler can be mid-tick when the Terminal stops and put
    // it back for one tick; it must be gone once the next tick has run.
    let end = Instant::now() + DEADLINE;
    while ctx.status.tracked() != 0 {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "a stopped terminal is still tracked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    status::tick(ctx, Instant::now());
    assert_eq!(ctx.status.tracked(), 0);
    assert_eq!(ctx.roster.get(&id).unwrap().state, TerminalState::Stopped);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notification_puts_its_need_kind_on_the_roster() {
    let host = TestHost::start();
    let (mut c, id) = open(&host, vec!["/bin/sh", "-c", "printf '\\033]9;hello\\007'; sleep 600"]).await;
    c.call(Call::Detach { terminal_id: id.clone() }).await;
    until(&host, &id, "needs you", |s, _| s == TerminalState::NeedsYou).await;
    assert_eq!(host.host().ctx().roster.get(&id).unwrap().need, Some(NeedKind::Notified));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bell_is_a_need_kind_but_stays_idle() {
    let host = TestHost::start();
    let (mut c, id) = open(&host, vec!["/bin/sh", "-c", "printf '\\007'; sleep 600"]).await;
    c.call(Call::Detach { terminal_id: id.clone() }).await;
    let ctx = host.host().ctx();
    let end = Instant::now() + DEADLINE;
    while ctx.roster.get(&id).unwrap().need != Some(NeedKind::Bell) {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "timed out waiting for the bell need");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(ctx.roster.get(&id).unwrap().state, TerminalState::Idle);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_report_puts_its_title_and_name_on_the_roster() {
    let host = TestHost::start();
    let script = "printf '\\033]7501;state=working:app=claude-code:title=Rml4IGxvZ2lu\\033\\\\'; sleep 600";
    let (_c, id) = open(&host, vec!["/bin/sh", "-c", script]).await;
    let ctx = host.host().ctx();
    let end = Instant::now() + DEADLINE;
    loop {
        status::tick(ctx, Instant::now());
        if let Some(s) = ctx.roster.get(&id).unwrap().sidebar {
            if s.title == "Fix login" {
                assert!(!s.program.is_empty(), "the foreground program has a name");
                assert!(s.claude, "an app named claude-code is Claude");
                break;
            }
        }
        assert!(Instant::now() < end, "timed out waiting for the program title");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_at_its_prompt_names_itself_and_a_stopped_terminal_shows_nothing() {
    let host = TestHost::start();
    let (mut c, id) = open(&host, vec!["/bin/sh", "-i"]).await;
    let ctx = host.host().ctx();
    until(&host, &id, "idle shell", |s, b| s == TerminalState::Idle && !b).await;
    let end = Instant::now() + DEADLINE;
    while ctx.roster.get(&id).unwrap().sidebar.is_none() {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "timed out waiting for the shell's name");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s = ctx.roster.get(&id).unwrap().sidebar.unwrap();
    assert!(!s.program.is_empty(), "the shell names itself");
    assert!(!s.claude);
    assert_eq!(s.title, "");
    c.call(Call::Stop { terminal_id: id.clone(), confirm: true }).await;
    assert_eq!(ctx.roster.get(&id).unwrap().sidebar, None);
    host.shutdown().await;
}

#[test]
fn every_need_maps_to_its_roster_kind() {
    use jait_term::attention::Need;
    use jait_term::BlockKind;
    assert_eq!(status::need_kind(Need::Blocked(BlockKind::Auth)), NeedKind::Blocked);
    assert_eq!(status::need_kind(Need::Error), NeedKind::Error);
    assert_eq!(status::need_kind(Need::Done), NeedKind::Done);
    assert_eq!(status::need_kind(Need::Notified), NeedKind::Notified);
    assert_eq!(status::need_kind(Need::Bell), NeedKind::Bell);
}
