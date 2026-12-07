use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::store::terminals::{self, NewTerminal};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, ErrorCode, Event, Outcome};

fn close(id: &str, confirm: bool) -> Call {
    Call::Close { terminal_id: id.into(), confirm }
}

/// A Host with one stored, rostered Terminal "t" in Tab "tab".
fn seeded() -> TestHost {
    let host = TestHost::start();
    let ctx = host.host().ctx();
    let db = ctx.db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "tab".into(), name: "tab".into(), team: None, project: None }]).unwrap();
    let new = NewTerminal { id: "t".into(), name: "t".into(), tab_id: "tab".into(), cwd: None, start_label: None };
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

fn stored(host: &TestHost) -> bool {
    let db = host.host().ctx().db.lock().unwrap();
    terminals::get(&db, "t").unwrap().is_some()
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_an_idle_terminal_works_without_confirm() {
    let host = seeded();
    let mut a = client(&host).await;
    let mut b = client(&host).await;
    assert!(matches!(a.call(close("t", false)).await.outcome, Outcome::Ok(_)));
    for c in [&mut a, &mut b] {
        match c.next_event().await {
            Event::RosterDelta { removed, .. } => assert_eq!(removed, ["t"]),
            other => panic!("expected delta, got {other:?}"),
        }
    }
    assert!(!stored(&host));
    assert!(host.host().ctx().roster.get("t").is_none());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_a_busy_terminal_needs_confirm() {
    let host = seeded();
    let ctx = host.host().ctx();
    // The seam: JRST-795/804 will set this from the PTY.
    ctx.roster.update("t", |e| {
        e.state = jait_proto::control::TerminalState::Working;
        e.busy = true;
    });
    assert!(ctx.is_busy("t"));
    let mut c = client(&host).await;
    match c.call(close("t", false)).await.outcome {
        Outcome::Err(e) => {
            assert_eq!(e.code, ErrorCode::NeedsConfirm);
            assert_eq!(e.message, "busy");
        }
        other => panic!("expected error, got {other:?}"),
    }
    assert!(c.event_within(Duration::from_millis(200)).await.is_none());
    assert!(stored(&host));
    assert!(ctx.roster.get("t").is_some());

    assert!(matches!(c.call(close("t", true)).await.outcome, Outcome::Ok(_)));
    assert!(matches!(c.next_event().await, Event::RosterDelta { .. }));
    assert!(!stored(&host));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_terminal_is_never_busy() {
    let host = seeded();
    let ctx = host.host().ctx();
    ctx.roster.update("t", |e| e.busy = true);
    assert!(!ctx.is_busy("t"));
    let mut c = client(&host).await;
    assert!(matches!(c.call(close("t", false)).await.outcome, Outcome::Ok(_)));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_an_unknown_terminal_is_not_found() {
    let host = seeded();
    let mut c = client(&host).await;
    match c.call(close("nope", true)).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
        other => panic!("expected error, got {other:?}"),
    }
    assert!(stored(&host));
    host.shutdown().await;
}
