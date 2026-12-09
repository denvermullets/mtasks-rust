use std::collections::BTreeMap;
use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{AttachResult, Call, ClientKind, CreateResult, ErrorCode, Outcome, TerminalState};
use jait_proto::envelope::{Body, Frame};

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

/// A shell that prints a numbered line every 50 ms for a while.
fn ticking(host: &TestHost) {
    host.host().ctx().live.set_program(Some((
        "/bin/sh".into(),
        vec!["-c".into(), "i=0; while [ $i -lt 400 ]; do echo tick$i; i=$((i+1)); sleep 0.05; done".into()],
    )));
}

async fn binary_within(c: &mut TestClient, wait: Duration) -> Option<Vec<u8>> {
    tokio::time::timeout(wait, c.next_binary()).await.ok()
}

/// Output frames (seq -> bytes) read from `c` for `wait`.
async fn collect_output(c: &mut TestClient, wait: Duration) -> BTreeMap<u64, Vec<u8>> {
    let end = tokio::time::Instant::now() + wait;
    let mut out = BTreeMap::new();
    while let Some(left) = end.checked_duration_since(tokio::time::Instant::now()) {
        let Some(b) = binary_within(c, left).await else { break };
        let f = Frame::decode(&b).unwrap();
        if let Body::Output(bytes) = f.body {
            out.insert(f.seq, bytes);
        }
    }
    out
}

fn attached(host: &TestHost, id: &str) -> usize {
    host.host().ctx().live.with_running(id, |r| r.stream.lock().unwrap().sessions.len()).unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn after_detach_no_more_frames_arrive_and_the_terminal_keeps_running() {
    let host = TestHost::start();
    seed(&host);
    ticking(&host);
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let id = make(&mut a).await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    b.call(Call::Attach { terminal_id: id.clone() }).await;
    assert!(binary_within(&mut a, Duration::from_secs(5)).await.is_some());

    let r = a.call(Call::Detach { terminal_id: id.clone() }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)));
    // Frames queued before the detach may still arrive; let them drain.
    while binary_within(&mut a, Duration::from_millis(300)).await.is_some() {}
    // B keeps getting output, A gets none.
    let from_b = collect_output(&mut b, Duration::from_millis(600)).await;
    assert!(!from_b.is_empty(), "the Terminal keeps running");
    assert!(binary_within(&mut a, Duration::from_millis(300)).await.is_none());
    assert_eq!(host.host().ctx().roster.get(&id).unwrap().state, TerminalState::Idle);
    assert!(host.host().ctx().live.is_open(&id));
    assert_eq!(attached(&host, &id), 1);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn detaching_when_not_attached_or_stopped_is_fine_and_unknown_is_not_found() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    // Stopped Terminal.
    assert!(matches!(c.call(Call::Detach { terminal_id: id.clone() }).await.outcome, Outcome::Ok(_)));
    match c.call(Call::Detach { terminal_id: "nope".into() }).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
        o => panic!("{o:?}"),
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_can_reattach_after_detaching() {
    let host = TestHost::start();
    seed(&host);
    ticking(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    c.call(Call::Detach { terminal_id: id.clone() }).await;
    assert_eq!(attached(&host, &id), 0);
    let r = c.call(Call::Attach { terminal_id: id.clone() }).await.result_as::<AttachResult>().unwrap();
    assert!(r.seq > 0 || attached(&host, &id) == 1);
    assert_eq!(attached(&host, &id), 1);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_clients_see_identical_seqs_for_identical_output() {
    let host = TestHost::start();
    seed(&host);
    ticking(&host);
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let id = make(&mut a).await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    b.call(Call::Attach { terminal_id: id.clone() }).await;
    let (out_a, out_b) = (
        collect_output(&mut a, Duration::from_millis(1200)).await,
        collect_output(&mut b, Duration::from_millis(1200)).await,
    );
    let common: Vec<_> = out_a.keys().filter(|s| out_b.contains_key(s)).collect();
    assert!(common.len() >= 5, "clients overlap on several frames: {}", common.len());
    for s in common {
        assert_eq!(out_a[s], out_b[s], "seq {s} carries the same bytes for both");
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_socket_detaches_everything_that_client_had() {
    let host = TestHost::start();
    seed(&host);
    ticking(&host);
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let id = make(&mut a).await;
    let id2 = make(&mut a).await;
    for t in [&id, &id2] {
        a.call(Call::Attach { terminal_id: t.clone() }).await;
    }
    b.call(Call::Attach { terminal_id: id.clone() }).await;
    assert_eq!(attached(&host, &id), 2);
    drop(a);
    for _ in 0..50 {
        if attached(&host, &id) == 1 && attached(&host, &id2) == 0 {
            // B still streams, and the Terminals keep running.
            assert!(!collect_output(&mut b, Duration::from_millis(400)).await.is_empty());
            assert!(host.host().ctx().live.is_open(&id));
            assert!(host.host().ctx().live.is_open(&id2));
            host.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the closed client was never detached");
}
