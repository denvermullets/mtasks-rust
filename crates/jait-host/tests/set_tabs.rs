use jait_host::store::tabs;
use jait_host::store::terminals;
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, ErrorCode, Event, Outcome, SetTabsResult, TabInfo, TabsResult,
};

fn info(id: &str, team: Option<&str>, project: Option<&str>) -> TabInfo {
    TabInfo {
        id: id.into(),
        name: format!("Tab {id}"),
        team: team.map(Into::into),
        project: project.map(Into::into),
        cwd: None,
    }
}

fn create(tab_id: &str, team: Option<&str>, project: Option<&str>) -> Call {
    Call::Create {
        tab_id: tab_id.into(),
        name: "sh".into(),
        cwd: None,
        team_id: team.map(Into::into),
        project_id: project.map(Into::into),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn set_tabs_replaces_the_list_and_every_client_sees_it() {
    let host = TestHost::start();
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = a.next_event().await;
    let _ = b.next_event().await;
    let first = vec![info("t1", Some("x"), None), info("t2", None, None)];
    let r = a.call(Call::SetTabs { tabs: first.clone() }).await.result_as::<SetTabsResult>();
    assert_eq!(r, Some(SetTabsResult { count: 2 }));
    for c in [&mut a, &mut b] {
        assert_eq!(c.next_event().await, Event::Tabs { tabs: first.clone() });
    }
    let second = vec![info("t3", None, Some("p"))];
    a.call(Call::SetTabs { tabs: second.clone() }).await;
    assert_eq!(b.next_event().await, Event::Tabs { tabs: second.clone() });
    let got = b.call(Call::ListTabs).await.result_as::<TabsResult>().unwrap();
    assert_eq!(got.tabs, second);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn device_clients_get_local_only() {
    let host = TestHost::start();
    let mut d = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = d.next_event().await;
    let resp = d.call(Call::SetTabs { tabs: vec![info("t1", None, None)] }).await;
    match resp.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected error, got {other:?}"),
    }
    let db = host.host().ctx().db.lock().unwrap();
    assert!(tabs::list(&db).unwrap().is_empty());
    drop(db);
    host.shutdown().await;
}

async fn created_label(host: &TestHost, c: &mut TestClient, call: Call) -> Option<String> {
    let r = c.call(call).await.result_as::<CreateResult>().unwrap();
    let db = host.host().ctx().db.lock().unwrap();
    terminals::get(&db, &r.terminal_id).unwrap().unwrap().start_label
}

#[tokio::test(flavor = "multi_thread")]
async fn create_inherits_the_tabs_start_label_unless_it_has_its_own() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let tabs = vec![info("t1", Some("team"), Some("proj")), info("t2", None, None)];
    c.call(Call::SetTabs { tabs }).await;
    let _ = c.next_event().await; // Tabs
    assert_eq!(created_label(&host, &mut c, create("t1", None, None)).await.as_deref(), Some("team/proj"));
    assert_eq!(created_label(&host, &mut c, create("t1", Some("mine"), None)).await.as_deref(), Some("mine"));
    assert_eq!(created_label(&host, &mut c, create("t1", None, Some("p2"))).await.as_deref(), Some("/p2"));
    assert_eq!(created_label(&host, &mut c, create("t2", None, None)).await, None);
    host.shutdown().await;
}

fn info_cwd(id: &str, cwd: Option<&str>) -> TabInfo {
    TabInfo { cwd: cwd.map(Into::into), ..info(id, None, None) }
}

fn create_cwd(tab_id: &str, cwd: Option<&str>) -> Call {
    Call::Create {
        tab_id: tab_id.into(),
        name: "sh".into(),
        cwd: cwd.map(Into::into),
        team_id: None,
        project_id: None,
    }
}

async fn created_cwd(c: &mut TestClient, host: &TestHost, call: Call) -> Option<String> {
    let r = c.call(call).await.result_as::<CreateResult>().unwrap();
    let db = host.host().ctx().db.lock().unwrap();
    terminals::get(&db, &r.terminal_id).unwrap().unwrap().cwd
}

#[tokio::test(flavor = "multi_thread")]
async fn create_starts_in_the_tabs_folder_unless_it_names_its_own() {
    let host = TestHost::start();
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = a.next_event().await;
    let tabs = vec![info_cwd("t1", Some("/work/t1")), info_cwd("old", None)];
    a.call(Call::SetTabs { tabs: tabs.clone() }).await;
    // The Tab's folder is broadcast and listed.
    let got = a.call(Call::ListTabs).await.result_as::<TabsResult>().unwrap();
    assert_eq!(got.tabs, tabs);
    // No cwd on create: the Tab's.
    assert_eq!(created_cwd(&mut a, &host, create_cwd("t1", None)).await.as_deref(), Some("/work/t1"));
    // A cwd on create wins.
    assert_eq!(created_cwd(&mut a, &host, create_cwd("t1", Some("/x"))).await.as_deref(), Some("/x"));
    // A Tab with no folder (older desktop): the Host's default.
    assert_eq!(created_cwd(&mut a, &host, create_cwd("old", None)).await, None);
    host.shutdown().await;
}
