//! A shell that exits by itself leaves its Terminal Stopped with an `exited`
//! reason and its last screen; attach shows it and starts nothing; restart
//! starts it again in its working directory (JRST-869).

use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, EndedReason, TerminalState};
use jait_proto::envelope::{Assembler, Body, Frame, Progress};
use jait_term::engine::emulator::Emulator;

fn script(host: &TestHost, body: &str) {
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), body.into()])));
}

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

async fn wait_for(host: &TestHost, id: &str, f: impl Fn(TerminalState, Option<EndedReason>) -> bool) {
    for _ in 0..80 {
        let e = host.host().ctx().roster.get(id).unwrap();
        if f(e.state, e.ended) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the roster never reached the expected state");
}

/// Read one snapshot off the client and report whether its screen shows `want`.
async fn screen_shows(c: &mut TestClient, want: &str) -> bool {
    let mut asm = Assembler::new();
    loop {
        let f = Frame::decode(&c.next_binary().await).unwrap();
        assert!(matches!(f.body, Body::SnapshotPart { .. }), "a snapshot first, got {:?}", f.body);
        if let Progress::Done(bytes) = asm.push(&f).unwrap() {
            let mut emu = Emulator::from_snapshot(&bytes, 1000, &default_theme(), |_| {}, |_| {}).unwrap();
            emu.invalidate();
            return emu.frame(false).is_some_and(|fr| fr.contains_line(want));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exited_shell_stays_stopped_with_its_screen_until_restart() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo bye");
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut a).await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    wait_for(&host, &id, |s, e| s == TerminalState::Stopped && e == Some(EndedReason::Exited)).await;
    assert!(!host.host().ctx().live.is_open(&id));

    // A later attach gets the last screen and starts nothing.
    let mut b = TestClient::connect_as(&host, ClientKind::Desktop).await;
    b.call(Call::Attach { terminal_id: id.clone() }).await;
    assert!(screen_shows(&mut b, "bye").await, "the last screen is sent");
    assert!(!host.host().ctx().live.is_open(&id), "attach started no shell");
    let e = host.host().ctx().roster.get(&id).unwrap();
    assert_eq!((e.state, e.ended), (TerminalState::Stopped, Some(EndedReason::Exited)));

    // Restart starts it in its working directory and clears the reason.
    script(&host, "echo in:$(basename $(pwd -P)); sleep 30");
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    c.call(Call::Restart { terminal_id: id.clone() }).await;
    assert!(host.host().ctx().live.is_open(&id));
    let e = host.host().ctx().roster.get(&id).unwrap();
    assert_ne!(e.state, TerminalState::Stopped);
    assert_eq!(e.ended, None);
    assert!(!host.host().ctx().live.has_exited(&id), "the kept screen is dropped");
    tokio::time::sleep(Duration::from_millis(700)).await;
    let mut d = TestClient::connect_as(&host, ClientKind::Desktop).await;
    d.call(Call::Attach { terminal_id: id.clone() }).await;
    assert!(screen_shows(&mut d, "in:tmp").await, "it started in the record's working directory");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_an_exited_terminal_drops_its_screen() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo bye");
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut a).await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    wait_for(&host, &id, |s, e| s == TerminalState::Stopped && e == Some(EndedReason::Exited)).await;
    a.call(Call::Close { terminal_id: id.clone(), confirm: true }).await;
    assert!(!host.host().ctx().live.has_exited(&id));
    host.shutdown().await;
}
