use std::time::Duration;

use jait_host::host::Host;
use jait_host::store::tabs::{self, Tab};
use jait_host::store::DataDir;
use jait_proto::hello::Hello;
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, ErrorCode, Event, Outcome, TerminalState};

fn tab(id: &str) -> Tab {
    Tab { id: id.into(), name: id.into(), team: None, project: None, cwd: None }
}

fn create(tab_id: &str) -> Call {
    Call::Create {
        tab_id: tab_id.into(),
        name: "build".into(),
        cwd: Some("/tmp".into()),
        team_id: Some("team".into()),
        project_id: None,
    }
}

fn seed_tab(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[tab("t1")]).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn create_returns_id_and_every_client_gets_the_delta() {
    let host = TestHost::start();
    seed_tab(&host);
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = a.next_event().await;
    let _ = b.next_event().await;
    let r = a.call(create("t1")).await.result_as::<CreateResult>().unwrap();
    for c in [&mut a, &mut b] {
        match c.next_event().await {
            Event::RosterDelta { upserted, .. } => {
                assert_eq!(upserted.len(), 1);
                assert_eq!(upserted[0].terminal_id, r.terminal_id);
                assert_eq!(upserted[0].tab_id.as_deref(), Some("t1"));
                assert_eq!(upserted[0].state, TerminalState::Stopped);
            }
            other => panic!("expected delta, got {other:?}"),
        }
    }
    let db = host.host().ctx().db.lock().unwrap();
    let rec = jait_host::store::terminals::get(&db, &r.terminal_id).unwrap().unwrap();
    assert_eq!(rec.start_label.as_deref(), Some("team"));
    assert_eq!(rec.cwd.as_deref(), Some("/tmp"));
    drop(db);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn create_in_an_unknown_tab_is_not_found_and_changes_nothing() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    match c.call(create("nope")).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
        other => panic!("expected error, got {other:?}"),
    }
    assert!(c.event_within(Duration::from_millis(200)).await.is_none());
    assert!(host.host().ctx().roster.snapshot().terminals.is_empty());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn created_terminals_append_in_order_and_survive_restart_stopped() {
    // Own data dir: `TestHost` deletes its dir on shutdown.
    let dir = std::env::temp_dir().join(format!("jh-create-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host = Host::start(DataDir::at(&dir)).unwrap();
    tabs::replace_all(&host.ctx().db.lock().unwrap(), &[tab("t1")]).unwrap();
    let mut c = TestClient::connect(host.socket_path()).await;
    c.hello(Hello::new(ClientKind::Desktop)).await;
    let first = c.call(create("t1")).await.result_as::<CreateResult>().unwrap();
    let second = c.call(create("t1")).await.result_as::<CreateResult>().unwrap();
    assert_ne!(first.terminal_id, second.terminal_id);
    host.shutdown().await;

    let again = Host::start(DataDir::at(&dir)).unwrap();
    let snap = again.ctx().roster.snapshot();
    let ids: Vec<_> = snap.terminals.iter().map(|e| e.terminal_id.clone()).collect();
    assert_eq!(ids, [first.terminal_id, second.terminal_id]);
    assert!(snap.terminals.iter().all(|e| e.state == TerminalState::Stopped));
    again.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
