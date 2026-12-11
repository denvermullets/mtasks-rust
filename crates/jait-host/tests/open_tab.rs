use std::time::Duration;

use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, ErrorCode, Event, OpenTabResult, Outcome, TabInfo,
};

fn refused(outcome: &Outcome) -> &str {
    match outcome {
        Outcome::Err(e) if e.code == ErrorCode::Refused => &e.message,
        other => panic!("expected Refused, got {other:?}"),
    }
}

fn open(team: &str, project: Option<i64>) -> Call {
    Call::OpenTab { team_key: team.into(), project_remote_id: project }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_opens_the_tab_and_the_device_can_start_a_terminal_in_it() {
    let host = TestHost::start();
    let mut desk = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut phone = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = desk.next_event().await;
    let _ = phone.next_event().await;

    let asked = phone.send(open("JRAN", Some(7))).await;
    let (request_id, team_key, project) = match desk.next_event().await {
        Event::OpenTab { request_id, team_key, project_remote_id } => (request_id, team_key, project_remote_id),
        other => panic!("expected OpenTab, got {other:?}"),
    };
    assert_eq!((team_key.as_str(), project), ("JRAN", Some(7)));
    let tab = TabInfo { id: "t9".into(), name: "JRAN".into(), team: Some("team".into()), project: None, cwd: None };
    desk.call(Call::SetTabs { tabs: vec![tab] }).await;
    let done = desk.call(Call::TabOpened { request_id, tab_id: Some("t9".into()), error: None }).await;
    assert!(matches!(done.outcome, Outcome::Ok(_)));

    let r = phone.response(asked).await.result_as::<OpenTabResult>();
    assert_eq!(r, Some(OpenTabResult { tab_id: "t9".into() }));
    let create = Call::Create { tab_id: "t9".into(), name: "JRAN".into(), cwd: None, team_id: None, project_id: None };
    assert!(phone.call(create).await.result_as::<CreateResult>().is_some());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_desktop_connected_is_refused_at_once() {
    let host = TestHost::start();
    let mut phone = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = phone.next_event().await;
    let r = phone.call(open("JRAN", None)).await;
    assert!(refused(&r.outcome).contains("Open JAIT"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktops_refusal_reaches_the_device() {
    let host = TestHost::start();
    let mut desk = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut phone = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = desk.next_event().await;
    let _ = phone.next_event().await;
    let asked = phone.send(open("NOPE", None)).await;
    let Event::OpenTab { request_id, .. } = desk.next_event().await else { panic!("expected OpenTab") };
    desk.call(Call::TabOpened { request_id, tab_id: None, error: Some("No team NOPE on this Mac".into()) }).await;
    assert_eq!(refused(&phone.response(asked).await.outcome), "No team NOPE on this Mac");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_desktop_times_out_and_a_late_answer_finds_nothing() {
    let host = TestHost::start();
    host.host().ctx().tab_requests.set_answer_within(Duration::from_millis(200));
    let mut desk = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut phone = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = desk.next_event().await;
    let _ = phone.next_event().await;
    let r = phone.call(open("JRAN", None)).await;
    assert!(refused(&r.outcome).contains("didn't open"));
    let Event::OpenTab { request_id, .. } = desk.next_event().await else { panic!("expected OpenTab") };
    let late = desk.call(Call::TabOpened { request_id, tab_id: Some("t".into()), error: None }).await;
    assert!(matches!(late.outcome, Outcome::Err(ref e) if e.code == ErrorCode::NotFound));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_never_see_the_request_nor_may_answer_it() {
    let host = TestHost::start();
    let _desk = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut phone = TestClient::connect_as(&host, ClientKind::Device).await;
    let mut other = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = phone.next_event().await;
    let _ = other.next_event().await;
    host.host().ctx().tab_requests.set_answer_within(Duration::from_millis(200));
    let _ = phone.call(open("JRAN", None)).await;
    assert_eq!(other.event_within(Duration::from_millis(100)).await, None);
    let r = other.call(Call::TabOpened { request_id: "x".into(), tab_id: Some("t".into()), error: None }).await;
    assert!(matches!(r.outcome, Outcome::Err(ref e) if e.code == ErrorCode::LocalOnly));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desktop_that_left_no_longer_counts() {
    let host = TestHost::start();
    let desk = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut phone = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = phone.next_event().await;
    drop(desk);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while host.host().ctx().tab_requests.desktop_present() {
        assert!(tokio::time::Instant::now() < deadline, "desktop still counted");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let r = phone.call(open("JRAN", None)).await;
    assert!(refused(&r.outcome).contains("Open JAIT"));
    host.shutdown().await;
}
