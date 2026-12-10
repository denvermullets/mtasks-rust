//! Replay ring and resume (JRST-802): hello `resume` and `Call::Resume`.

use std::collections::BTreeMap;
use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, ErrorCode, Outcome, ResumeResult};
use jait_proto::envelope::{Assembler, Body, Frame, Progress};
use jait_proto::hello::Hello;
use jait_term::engine::emulator::Emulator;
use jait_term::engine::Cmd;

fn seed(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
}

async fn make(c: &mut TestClient) -> String {
    c.call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id
}

fn script(host: &TestHost, body: &str) {
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), body.into()])));
}

/// A shell script that runs `before`, then holds until the test creates the returned
/// `go` file, then runs `after`. The test releases it once the client is attached or
/// has left, so what arrives "while away" or "live" never depends on the clock.
fn gated(host: &TestHost, before: &str, after: &str) -> std::path::PathBuf {
    let go = host.data_dir().join("go");
    let body = format!("{before}; while [ ! -e '{}' ]; do sleep 0.02; done; {after}", go.display());
    script(host, &body);
    go
}

/// Wait (generous deadline, only matters when broken) until the Host's screen shows `want`.
async fn host_eventually_shows(host: &TestHost, id: &str, want: &str) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !host_shows(host, id, want) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the Host's screen shows {want:?}"));
}

fn new_emu(snapshot: &[u8]) -> Emulator {
    Emulator::from_snapshot(snapshot, 1000, &default_theme(), |_| {}, |_| {}).unwrap()
}

/// Read a snapshot (all parts) then follow Output until the screen shows `want`.
/// Returns the emulator and the last seq applied.
async fn from_snapshot(c: &mut TestClient, want: &str) -> (Emulator, u64) {
    let mut asm = Assembler::new();
    let (bytes, mut last);
    loop {
        let f = Frame::decode(&c.next_binary().await).unwrap();
        assert!(matches!(f.body, Body::SnapshotPart { .. }), "snapshot first, got {:?}", f.body);
        if let Progress::Done(b) = asm.push(&f).unwrap() {
            bytes = b;
            last = f.seq;
            break;
        }
    }
    let mut emu = new_emu(&bytes);
    loop {
        emu.invalidate();
        if emu.frame(false).is_some_and(|f| f.contains_line(want)) {
            return (emu, last);
        }
        let f = Frame::decode(&c.next_binary().await).unwrap();
        assert_eq!(f.seq, last + 1);
        last = f.seq;
        if let Body::Output(b) = f.body {
            emu.feed(&b);
        }
    }
}

fn host_lines(host: &TestHost, id: &str) -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    host.host().ctx().live.with_running(id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().lines());
        })));
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap().into_iter().map(|l| format!("{l:?}")).collect()
}

fn host_shows(host: &TestHost, id: &str, want: &str) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let want = want.to_string();
    host.host().ctx().live.with_running(id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().contains_line(&want));
        })));
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

fn lines(emu: &mut Emulator) -> Vec<String> {
    emu.invalidate();
    emu.frame(false).unwrap().lines().into_iter().map(|l| format!("{l:?}")).collect()
}

/// Attach, follow to "one", then drop the connection; returns the mirror and last seq.
async fn attach_and_leave(host: &TestHost, id: &str, want: &str) -> (Emulator, u64) {
    let mut a = TestClient::connect_as(host, ClientKind::Desktop).await;
    a.call(Call::Attach { terminal_id: id.to_string() }).await;
    from_snapshot(&mut a, want).await
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_resume_within_the_ring_replays_exactly_the_missing_frames() {
    let host = TestHost::start();
    seed(&host);
    let go = gated(&host, "echo one", "echo two; echo three; sleep 30");
    let mut setup = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut setup).await;
    let (mut emu, last) = attach_and_leave(&host, &id, "one").await;
    // Output while the client is away: release the shell and wait for it to land.
    std::fs::write(&go, "").unwrap();
    host_eventually_shows(&host, &id, "three").await;
    let newest = host.host().ctx().live.with_running(&id, |r| r.stream.lock().unwrap().seq).unwrap();
    assert!(newest > last, "output arrived while away");

    let mut h = Hello::new(ClientKind::Desktop);
    h.resume = BTreeMap::from([(id.clone(), last)]);
    let mut b = TestClient::connect(host.socket_path()).await;
    b.hello(h).await;
    let mut seen = Vec::new();
    while seen.last().copied().unwrap_or(last) < newest {
        let f = Frame::decode(&b.next_binary().await).unwrap();
        let Body::Output(bytes) = f.body else { panic!("no snapshot on a replay, got {:?}", f.body) };
        emu.feed(&bytes);
        seen.push(f.seq);
    }
    let want: Vec<u64> = (last + 1..=newest).collect();
    assert_eq!(seen, want, "no gap, no repeat");
    assert_eq!(lines(&mut emu), host_lines(&host, &id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_call_past_the_ring_gets_a_snapshot_then_live_stream() {
    let host = TestHost::start();
    seed(&host);
    host.host().ctx().live.set_ring_bytes(32 * 1024);
    // ~120 KB of output (more than the 32 KB ring set below) between "one" and "end".
    let go = gated(&host, "echo one", "head -c 120000 /dev/zero | tr '\\000' x; echo; echo end; sleep 30");
    let mut setup = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut setup).await;
    let (_, last) = attach_and_leave(&host, &id, "one").await;
    std::fs::write(&go, "").unwrap();
    // Let the output finish ("end" on the Host's screen) so the snapshot is not
    // queued behind seconds of parsing.
    host_eventually_shows(&host, &id, "end").await;
    let past = host
        .host()
        .ctx()
        .live
        .with_running(&id, |r| r.stream.lock().unwrap().ring.since(last).is_none())
        .unwrap();
    assert!(past, "the ring no longer holds last + 1");

    let mut b = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = b.call(Call::Resume { terminal_id: id.clone(), last_seq: last }).await;
    let r = r.result_as::<ResumeResult>().unwrap();
    assert!(!r.replayed, "ring no longer holds last_seq + 1");
    let (mut emu, _) = from_snapshot(&mut b, "end").await;
    assert_eq!(lines(&mut emu), host_lines(&host, &id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_call_when_already_current_replays_nothing_and_then_follows_live() {
    let host = TestHost::start();
    seed(&host);
    let go = gated(&host, "echo one", "echo two; sleep 30");
    let mut setup = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut setup).await;
    let (mut emu, last) = attach_and_leave(&host, &id, "one").await;
    let mut b = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = b.call(Call::Resume { terminal_id: id.clone(), last_seq: last }).await;
    let r = r.result_as::<ResumeResult>().unwrap();
    assert!(r.replayed);
    assert_eq!(r.seq, last);
    // Only now let the shell print "two".
    std::fs::write(&go, "").unwrap();
    // The live frame for "two" arrives as last + 1 (the stream resumes there).
    let f = Frame::decode(&b.next_binary().await).unwrap();
    assert_eq!(f.seq, last + 1);
    let Body::Output(bytes) = f.body else { panic!() };
    emu.feed(&bytes);
    assert_eq!(lines(&mut emu), host_lines(&host, &id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_last_seq_from_the_future_falls_back_to_a_snapshot() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo one; sleep 30");
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut a).await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    let _ = from_snapshot(&mut a, "one").await;
    let mut b = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = b.call(Call::Resume { terminal_id: id.clone(), last_seq: 1_000_000 }).await;
    assert!(!r.result_as::<ResumeResult>().unwrap().replayed);
    let _ = from_snapshot(&mut b, "one").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resuming_a_stopped_or_unknown_terminal_is_not_found() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    for t in [id, "nope".to_string()] {
        let r = c.call(Call::Resume { terminal_id: t, last_seq: 0 }).await;
        match r.outcome {
            Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
            other => panic!("{other:?}"),
        }
    }
    host.shutdown().await;
}
