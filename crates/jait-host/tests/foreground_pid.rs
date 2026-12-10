use std::time::{Duration, Instant};

use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    AttachResult, Call, ClientKind, CreateResult, ErrorCode, ForegroundPidResult, Outcome,
};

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

async fn pids(c: &mut TestClient, ids: &[&String]) -> Vec<Option<i32>> {
    let call = Call::ForegroundPid { terminal_ids: ids.iter().map(|s| s.to_string()).collect() };
    c.call(call).await.result_as::<ForegroundPidResult>().unwrap().terminals.into_iter().map(|e| e.pid).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn open_terminals_have_a_pid_and_stopped_ones_none() {
    let host = TestHost::start();
    seed(&host);
    let ctx = host.host().ctx();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let (open, stopped) = (make(&mut c).await, make(&mut c).await);
    c.call(Call::Attach { terminal_id: open.clone() }).await.result_as::<AttachResult>().unwrap();
    let shell = ctx.live.with_running(&open, |r| r.engine.pid()).unwrap() as i32;

    let got = pids(&mut c, &[&open, &stopped]).await;
    assert_eq!(got, vec![Some(shell), None]);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_program_is_reported_not_the_shell() {
    let host = TestHost::start();
    seed(&host);
    let ctx = host.host().ctx();
    // Interactive shell: job control gives the program its own process group.
    ctx.live.set_program(Some(("/bin/sh".into(), vec!["-i".into()])));
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let id = make(&mut c).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    let shell = ctx.live.with_running(&id, |r| r.engine.pid()).unwrap() as i32;
    assert_eq!(pids(&mut c, &[&id]).await, vec![Some(shell)]);

    ctx.live
        .with_running(&id, |r| r.engine.send(jait_term::engine::Cmd::Paste("sleep 100\n".into())))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let got = loop {
        let got = pids(&mut c, &[&id]).await[0];
        if got != Some(shell) || Instant::now() > deadline {
            break got;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let sleep_pid = got.expect("a foreground pid");
    assert_ne!(sleep_pid, shell, "the program, not the shell");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_client_cannot_ask() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = c.next_event().await;
    match c.call(Call::ForegroundPid { terminal_ids: vec!["x".into()] }).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected LocalOnly, got {other:?}"),
    }
    host.shutdown().await;
}
