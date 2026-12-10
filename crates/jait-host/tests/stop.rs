//! JRST-870: `stop` ends one Terminal's shell and keeps its record Stopped.

use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::store::terminals;
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{AttachResult, Call, ClientKind, CreateResult, ErrorCode, Outcome, TerminalState};

fn stop(id: &str, confirm: bool) -> Call {
    Call::Stop { terminal_id: id.into(), confirm }
}

async fn make(c: &mut TestClient) -> String {
    c.call(Call::Create { tab_id: "tab".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id
}

fn seeded() -> TestHost {
    let host = TestHost::start();
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "tab".into(), name: "tab".into(), team: None, project: None, cwd: None }]).unwrap();
    drop(db);
    host
}

async fn desktop(host: &TestHost) -> TestClient {
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let _ = c.next_event().await; // RosterFull
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_the_shell_and_keeps_the_record_and_tab() {
    let host = seeded();
    let ctx = host.host().ctx();
    ctx.live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 60".into()])));
    let mut c = desktop(&host).await;
    let id = make(&mut c).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    let pid = ctx.live.with_running(&id, |r| r.engine.pid()).unwrap() as i32;

    assert!(matches!(c.call(stop(&id, false)).await.outcome, Outcome::Ok(_)));
    assert!(!ctx.live.is_open(&id));
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "shell gone");
    assert_eq!(ctx.roster.get(&id).unwrap().state, TerminalState::Stopped);
    {
        let db = ctx.db.lock().unwrap();
        assert!(terminals::get(&db, &id).unwrap().is_some(), "record stays");
        assert_eq!(tabs::list(&db).unwrap().len(), 1, "Tab stays");
    }
    // Stopping again is fine, and attaching starts it again.
    assert!(matches!(c.call(stop(&id, false)).await.outcome, Outcome::Ok(_)));
    c.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    assert!(ctx.live.is_open(&id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_of_a_busy_terminal_needs_confirm() {
    let host = seeded();
    let ctx = host.host().ctx();
    let mut c = desktop(&host).await;
    let id = make(&mut c).await;
    ctx.roster.update(&id, |e| {
        e.state = TerminalState::Working;
        e.busy = true;
    });
    assert!(ctx.is_busy(&id));
    while c.event_within(Duration::from_millis(100)).await.is_some() {}
    match c.call(stop(&id, false)).await.outcome {
        Outcome::Err(e) => {
            assert_eq!(e.code, ErrorCode::NeedsConfirm);
            assert_eq!(e.message, "busy");
        }
        other => panic!("expected error, got {other:?}"),
    }
    assert!(c.event_within(Duration::from_millis(200)).await.is_none());
    assert!(matches!(c.call(stop(&id, true)).await.outcome, Outcome::Ok(_)));
    let db = ctx.db.lock().unwrap();
    assert!(terminals::get(&db, &id).unwrap().is_some());
    drop(db);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_of_an_unknown_terminal_is_not_found() {
    let host = seeded();
    let mut c = desktop(&host).await;
    match c.call(stop("nope", false)).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
        other => panic!("expected NotFound, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_client_cannot_stop() {
    let host = seeded();
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = c.next_event().await;
    match c.call(stop("t", false)).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected LocalOnly, got {other:?}"),
    }
    host.shutdown().await;
}
