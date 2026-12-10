use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{AttachResult, Call, ClientKind, CreateResult, ErrorCode, Event, Outcome, TerminalState};
use jait_proto::envelope::{Assembler, Body, Frame, Progress};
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

/// Snapshot frames, then output frames until the mirror shows `want`.
async fn mirror(c: &mut TestClient, want: &str) -> (Emulator, u64, u64) {
    let mut asm = Assembler::new();
    let (snap_seq, bytes);
    loop {
        let f = Frame::decode(&c.next_binary().await).unwrap();
        match f.body {
            Body::SnapshotPart { .. } => {
                if let Progress::Done(b) = asm.push(&f).unwrap() {
                    bytes = b;
                    snap_seq = f.seq;
                    break;
                }
            }
            other => panic!("expected snapshot first, got {other:?}"),
        }
    }
    let mut emu = Emulator::from_snapshot(&bytes, 1000, &default_theme(), |_| {}, |_| {}).unwrap();
    let mut last = snap_seq;
    loop {
        emu.invalidate();
        if emu.frame(false).is_some_and(|f| f.contains_line(want)) {
            return (emu, snap_seq, last);
        }
        let f = Frame::decode(&c.next_binary().await).unwrap();
        assert_eq!(f.seq, last + 1, "seq rises with no gaps");
        last = f.seq;
        match f.body {
            Body::Output(b) => emu.feed(&b),
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn attach_starts_the_terminal_and_the_mirror_matches_the_host_screen() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "sleep 0.3; echo one; sleep 0.3; echo two; sleep 30");
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let id = make(&mut c).await;
    let _ = c.next_event().await;
    let r = c.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    assert!(host.host().ctx().live.is_open(&id));
    match c.next_event().await {
        Event::RosterDelta { upserted, .. } => assert_ne!(upserted[0].state, TerminalState::Stopped),
        other => panic!("{other:?}"),
    }
    let (mut mirror_emu, snap_seq, _) = mirror(&mut c, "two").await;
    assert_eq!(snap_seq, r.seq);
    let (tx, rx) = std::sync::mpsc::channel();
    host.host().ctx().live.with_running(&id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().lines());
        })));
    });
    let host_lines = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    mirror_emu.invalidate();
    assert_eq!(mirror_emu.frame(false).unwrap().lines(), host_lines);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_attach_gets_a_snapshot_with_a_nonzero_seq() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo early; sleep 0.5; echo late; sleep 30");
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let id = make(&mut a).await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    let _ = mirror(&mut a, "late").await;
    let r = b.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    assert!(r.seq > 0);
    let (_, snap_seq, _) = mirror(&mut b, "late").await;
    assert_eq!(snap_seq, r.seq);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_that_exits_goes_back_to_stopped() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo bye");
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    for _ in 0..50 {
        if !host.host().ctx().live.is_open(&id)
            && host.host().ctx().roster.get(&id).unwrap().state == TerminalState::Stopped
        {
            host.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("terminal never went back to Stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn attaching_an_unknown_terminal_is_not_found() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = c.call(Call::Attach { terminal_id: "nope".into() }).await;
    match r.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
        o => panic!("{o:?}"),
    }
    host.shutdown().await;
}
