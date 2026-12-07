use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, ErrorCode, ImportResult, ImportTerminal, Outcome, RosterResult, TerminalState};

fn rec(key: &str, tab: &str) -> ImportTerminal {
    ImportTerminal {
        key: key.into(),
        name: format!("name-{key}"),
        tab_id: tab.into(),
        cwd: Some("/tmp".into()),
        team_id: Some("team".into()),
        project_id: Some("proj".into()),
    }
}

fn code(r: jait_proto::control::Response) -> ErrorCode {
    match r.outcome {
        Outcome::Err(e) => e.code,
        other => panic!("expected error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn import_into_empty_host_keeps_keys_and_shows_stopped() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _full = c.next_event().await;
    let call = Call::Import { terminals: vec![rec("a", "t1"), rec("b", "t1"), rec("c", "t2")] };
    let r = c.call(call).await.result_as::<ImportResult>().unwrap();
    assert_eq!(r.imported, 3);
    let roster = c.call(Call::List).await.result_as::<RosterResult>().unwrap();
    let mut ids: Vec<_> = roster.terminals.iter().map(|e| e.terminal_id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["a", "b", "c"]);
    assert!(roster.terminals.iter().all(|e| e.state == TerminalState::Stopped));
    let db = host.host().ctx().db.lock().unwrap();
    let a = jait_host::store::terminals::get(&db, "a").unwrap().unwrap();
    assert_eq!(a.start_label.as_deref(), Some("team/proj"));
    assert_eq!(a.cwd.as_deref(), Some("/tmp"));
    drop(db);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn second_import_is_refused_and_changes_nothing() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    c.call(Call::Import { terminals: vec![rec("a", "t1")] }).await;
    let r = c.call(Call::Import { terminals: vec![rec("z", "t1")] }).await;
    assert_eq!(code(r), ErrorCode::Refused);
    let roster = c.call(Call::List).await.result_as::<RosterResult>().unwrap();
    assert_eq!(roster.terminals.len(), 1);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn import_after_a_create_is_refused() {
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        jait_host::store::terminals::insert(
            &db,
            &jait_host::store::terminals::NewTerminal {
                id: "x".into(),
                name: "x".into(),
                tab_id: "t".into(),
                cwd: None,
                start_label: None,
            },
        )
        .unwrap();
    }
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = c.call(Call::Import { terminals: vec![rec("a", "t1")] }).await;
    assert_eq!(code(r), ErrorCode::Refused);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn device_client_is_refused() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    let r = c.call(Call::Import { terminals: vec![rec("a", "t1")] }).await;
    assert_eq!(code(r), ErrorCode::LocalOnly);
    assert!(host.host().ctx().roster.snapshot().terminals.is_empty());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_keys_are_invalid() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = c.call(Call::Import { terminals: vec![rec("a", "t1"), rec("a", "t1")] }).await;
    assert_eq!(code(r), ErrorCode::Invalid);
    host.shutdown().await;
}
