use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{AttachResult, Call, ClientKind, CreateResult, ErrorCode, Outcome, StopAllResult, TerminalState};

async fn make(c: &mut TestClient) -> String {
    c.call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id
}

fn seed(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_all_ends_every_open_terminal_and_the_host_keeps_serving() {
    let host = TestHost::start();
    seed(&host);
    let ctx = host.host().ctx();
    ctx.live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 60".into()])));
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let (a, b, idle) = (make(&mut c).await, make(&mut c).await, make(&mut c).await);
    for id in [&a, &b] {
        c.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    }
    let pids: Vec<i32> =
        [&a, &b].iter().map(|id| ctx.live.with_running(id, |r| r.engine.pid()).unwrap() as i32).collect();

    let r = c.call(Call::StopAll).await.result_as::<StopAllResult>().unwrap();
    assert_eq!(r.stopped, 2);
    assert!(ctx.live.open_ids().is_empty());
    for pid in pids {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "shell gone");
    }
    // Records stay, all Stopped.
    for id in [&a, &b, &idle] {
        assert_eq!(ctx.roster.get(id).unwrap().state, TerminalState::Stopped);
    }
    let db = ctx.db.lock().unwrap();
    assert_eq!(jait_host::store::terminals::list(&db).unwrap().len(), 3);
    drop(db);

    // Nothing open: a second call is a no-op.
    assert_eq!(c.call(Call::StopAll).await.result_as::<StopAllResult>().unwrap().stopped, 0);

    // The Host still accepts connections, and attaching starts a Terminal again.
    let mut d = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = d.next_event().await;
    d.call(Call::Attach { terminal_id: a.clone() }).await.result_as::<AttachResult>().unwrap();
    assert!(ctx.live.is_open(&a));
    assert_ne!(ctx.roster.get(&a).unwrap().state, TerminalState::Stopped);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_client_cannot_stop_all() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = c.next_event().await;
    match c.call(Call::StopAll).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected LocalOnly, got {other:?}"),
    }
    assert!(c.event_within(Duration::from_millis(100)).await.is_none());
    host.shutdown().await;
}
