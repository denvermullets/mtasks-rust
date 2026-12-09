use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::store::terminals::{self, NewTerminal};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, ErrorCode, Event, Outcome};

fn rename(id: &str, name: &str) -> Call {
    Call::Rename { terminal_id: id.into(), name: name.into() }
}

fn seeded() -> TestHost {
    let host = TestHost::start();
    let ctx = host.host().ctx();
    let db = ctx.db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "tab".into(), name: "tab".into(), team: None, project: None, cwd: None }]).unwrap();
    let new = NewTerminal { id: "t".into(), name: "old".into(), tab_id: "tab".into(), cwd: None, start_label: None };
    terminals::insert(&db, &new).unwrap();
    let rec = terminals::get(&db, "t").unwrap().unwrap();
    drop(db);
    ctx.roster.upsert(jait_host::roster::stopped_entry(&rec));
    host
}

async fn client(host: &TestHost) -> TestClient {
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let _ = c.next_event().await; // RosterFull
    c
}

fn stored_name(host: &TestHost) -> String {
    let db = host.host().ctx().db.lock().unwrap();
    terminals::get(&db, "t").unwrap().unwrap().name
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_updates_the_store_and_every_roster() {
    let host = seeded();
    let mut a = client(&host).await;
    let mut b = client(&host).await;
    assert!(matches!(a.call(rename("t", "build")).await.outcome, Outcome::Ok(_)));
    for c in [&mut a, &mut b] {
        match c.next_event().await {
            Event::RosterDelta { upserted, .. } => {
                assert_eq!(upserted.len(), 1);
                assert_eq!(upserted[0].name, "build");
            }
            other => panic!("expected delta, got {other:?}"),
        }
    }
    assert_eq!(stored_name(&host), "build");
    assert_eq!(host.host().ctx().roster.get("t").unwrap().name, "build");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_name_is_refused_and_changes_nothing() {
    let host = seeded();
    let mut c = client(&host).await;
    for name in ["", "   "] {
        match c.call(rename("t", name)).await.outcome {
            Outcome::Err(e) => assert_eq!(e.code, ErrorCode::Invalid),
            other => panic!("expected error, got {other:?}"),
        }
    }
    assert!(c.event_within(Duration::from_millis(200)).await.is_none());
    assert_eq!(stored_name(&host), "old");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_an_unknown_terminal_is_not_found() {
    let host = seeded();
    let mut c = client(&host).await;
    match c.call(rename("nope", "x")).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
        other => panic!("expected error, got {other:?}"),
    }
    host.shutdown().await;
}
