use jait_host::store::tabs::{self, Tab};
use jait_host::store::terminals;
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, ErrorCode, Outcome, RetargetResult};

fn retarget(start: Option<&str>, old: Option<&str>, new: Option<&str>) -> Call {
    Call::Retarget { start: start.map(Into::into), old_cwd: old.map(Into::into), new_cwd: new.map(Into::into) }
}

fn seed(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    let tab = |id: &str| Tab { id: id.into(), name: id.into(), team: None, project: None, cwd: None };
    tabs::replace_all(&db, &[tab("t1"), tab("t2")]).unwrap();
    let rows = [
        ("a", "t1", Some("x/p"), Some("/old")),
        ("b", "t2", Some("x/p"), Some("/old")),
        ("c", "t1", Some("x/p"), Some("/other")),
        ("d", "t1", Some("x"), Some("/old")),
        ("e", "t1", Some("x/p"), None),
    ];
    for (id, tab_id, label, cwd) in rows {
        terminals::insert(
            &db,
            &terminals::NewTerminal {
                id: id.into(),
                name: id.into(),
                tab_id: tab_id.into(),
                cwd: cwd.map(Into::into),
                start_label: label.map(Into::into),
            },
        )
        .unwrap();
    }
}

fn cwd_of(host: &TestHost, id: &str) -> Option<String> {
    terminals::get(&host.host().ctx().db.lock().unwrap(), id).unwrap().unwrap().cwd
}

#[tokio::test(flavor = "multi_thread")]
async fn only_matching_records_follow() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let r = c.call(retarget(Some("x/p"), Some("/old"), Some("/new"))).await;
    assert_eq!(r.result_as::<RetargetResult>(), Some(RetargetResult { updated: 2 }));
    assert_eq!(cwd_of(&host, "a").as_deref(), Some("/new"));
    assert_eq!(cwd_of(&host, "b").as_deref(), Some("/new"));
    assert_eq!(cwd_of(&host, "c").as_deref(), Some("/other"));
    assert_eq!(cwd_of(&host, "d").as_deref(), Some("/old"));
    assert_eq!(cwd_of(&host, "e"), None);
    // Nothing matches any more.
    let r = c.call(retarget(Some("x/p"), Some("/old"), Some("/new"))).await;
    assert_eq!(r.result_as::<RetargetResult>(), Some(RetargetResult { updated: 0 }));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_matches_records_without_one() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let r = c.call(retarget(Some("x/p"), None, Some("/set"))).await;
    assert_eq!(r.result_as::<RetargetResult>(), Some(RetargetResult { updated: 1 }));
    assert_eq!(cwd_of(&host, "e").as_deref(), Some("/set"));
    assert_eq!(cwd_of(&host, "a").as_deref(), Some("/old"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn device_clients_get_local_only() {
    let host = TestHost::start();
    seed(&host);
    let mut d = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = d.next_event().await;
    match d.call(retarget(Some("x/p"), Some("/old"), Some("/new"))).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected error, got {other:?}"),
    }
    assert_eq!(cwd_of(&host, "a").as_deref(), Some("/old"));
    host.shutdown().await;
}
