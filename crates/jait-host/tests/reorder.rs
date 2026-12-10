use std::time::Duration;

use jait_host::host::Host;
use jait_host::store::tabs::{self, Tab};
use jait_host::store::{terminals, DataDir};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, ErrorCode, Event, Outcome, RosterEntry, TerminalState,
};
use jait_proto::hello::Hello;

fn tab(id: &str) -> Tab {
    Tab { id: id.into(), name: id.into(), team: None, project: None, cwd: None }
}

fn create(tab_id: &str, name: &str) -> Call {
    Call::Create {
        tab_id: tab_id.into(),
        name: name.into(),
        cwd: None,
        team_id: Some("team".into()),
        project_id: Some("proj".into()),
    }
}

fn reorder(id: &str, index: u32) -> Call {
    Call::Reorder { terminal_id: id.into(), index }
}

fn move_to(id: &str, tab_id: &str) -> Call {
    Call::MoveToTab { terminal_id: id.into(), tab_id: tab_id.into() }
}

/// Terminal ids of a Tab in the order a client would show them.
fn order(entries: &[RosterEntry], tab_id: &str) -> Vec<String> {
    let mut v: Vec<_> = entries.iter().filter(|e| e.tab_id.as_deref() == Some(tab_id)).collect();
    v.sort_by_key(|e| e.position);
    v.into_iter().map(|e| e.terminal_id.clone()).collect()
}

async fn desktop(host: &TestHost) -> TestClient {
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let _ = c.next_event().await; // RosterFull
    c
}

/// Two Tabs; "a" holds three Terminals a1 a2 a3. Create deltas are drained.
async fn seeded(c: &mut TestClient, host: &TestHost) -> Vec<String> {
    tabs::replace_all(&host.host().ctx().db.lock().unwrap(), &[tab("a"), tab("b")]).unwrap();
    let mut ids = Vec::new();
    for n in ["a1", "a2", "a3"] {
        ids.push(c.call(create("a", n)).await.result_as::<CreateResult>().unwrap().terminal_id);
        let _ = c.next_event().await;
    }
    ids
}

#[tokio::test(flavor = "multi_thread")]
async fn reorder_is_stored_and_reaches_every_client() {
    let host = TestHost::start();
    let mut a = desktop(&host).await;
    let ids = seeded(&mut a, &host).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = b.next_event().await; // RosterFull

    assert!(matches!(a.call(reorder(&ids[2], 0)).await.outcome, Outcome::Ok(_)));
    for c in [&mut a, &mut b] {
        match c.next_event().await {
            Event::RosterDelta { upserted, .. } => assert_eq!(upserted.len(), 3),
            other => panic!("expected delta, got {other:?}"),
        }
    }
    let want = [ids[2].clone(), ids[0].clone(), ids[1].clone()];
    let snap = host.host().ctx().roster.snapshot();
    assert_eq!(order(&snap.terminals, "a"), want);
    let db = host.host().ctx().db.lock().unwrap();
    let stored: Vec<_> = terminals::list_for_tab(&db, "a").unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(stored, want);
    drop(db);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reorder_that_changes_nothing_sends_nothing() {
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    let ids = seeded(&mut c, &host).await;
    let rev = host.host().ctx().roster.revision();
    assert!(matches!(c.call(reorder(&ids[0], 0)).await.outcome, Outcome::Ok(_)));
    assert!(c.event_within(Duration::from_millis(200)).await.is_none());
    assert_eq!(host.host().ctx().roster.revision(), rev);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn move_keeps_state_and_start_label_and_lands_at_the_end() {
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    let ids = seeded(&mut c, &host).await;
    let other = c.call(create("b", "b1")).await.result_as::<CreateResult>().unwrap().terminal_id;
    let _ = c.next_event().await;
    host.host().ctx().roster.update(&ids[0], |e| {
        e.state = TerminalState::Working;
        e.busy = true;
    });
    let _ = c.next_event().await;

    assert!(matches!(c.call(move_to(&ids[0], "b")).await.outcome, Outcome::Ok(_)));
    match c.next_event().await {
        Event::RosterDelta { upserted, removed, .. } => {
            assert!(removed.is_empty());
            let moved = upserted.iter().find(|e| e.terminal_id == ids[0]).unwrap();
            assert_eq!(moved.tab_id.as_deref(), Some("b"));
            assert_eq!(moved.state, TerminalState::Working);
            assert!(moved.busy);
        }
        other => panic!("expected delta, got {other:?}"),
    }
    let snap = host.host().ctx().roster.snapshot();
    assert_eq!(order(&snap.terminals, "b"), [other, ids[0].clone()]);
    assert_eq!(order(&snap.terminals, "a"), [ids[1].clone(), ids[2].clone()]);
    let db = host.host().ctx().db.lock().unwrap();
    let rec = terminals::get(&db, &ids[0]).unwrap().unwrap();
    assert_eq!(rec.tab_id, "b");
    assert_eq!(rec.start_label.as_deref(), Some("team/proj"));
    drop(db);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_terminal_or_tab_is_not_found_and_devices_are_refused() {
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    let ids = seeded(&mut c, &host).await;
    for call in [reorder("nope", 0), move_to("nope", "b"), move_to(&ids[0], "nope")] {
        match c.call(call).await.outcome {
            Outcome::Err(e) => assert_eq!(e.code, ErrorCode::NotFound),
            other => panic!("expected error, got {other:?}"),
        }
    }
    assert!(c.event_within(Duration::from_millis(200)).await.is_none());
    let mut d = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = d.next_event().await;
    for call in [reorder(&ids[0], 1), move_to(&ids[0], "b")] {
        match d.call(call).await.outcome {
            Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
            other => panic!("expected error, got {other:?}"),
        }
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn order_and_tab_survive_a_host_restart() {
    let dir = std::env::temp_dir().join(format!("jh-reorder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host = Host::start(DataDir::at(&dir)).unwrap();
    tabs::replace_all(&host.ctx().db.lock().unwrap(), &[tab("a"), tab("b")]).unwrap();
    let mut c = TestClient::connect(host.socket_path()).await;
    c.hello(Hello::new(ClientKind::Desktop)).await;
    let mut ids = Vec::new();
    for n in ["a1", "a2", "a3"] {
        ids.push(c.call(create("a", n)).await.result_as::<CreateResult>().unwrap().terminal_id);
    }
    assert!(matches!(c.call(reorder(&ids[2], 0)).await.outcome, Outcome::Ok(_)));
    assert!(matches!(c.call(move_to(&ids[1], "b")).await.outcome, Outcome::Ok(_)));
    host.shutdown().await;

    let again = Host::start(DataDir::at(&dir)).unwrap();
    let snap = again.ctx().roster.snapshot();
    assert_eq!(order(&snap.terminals, "a"), [ids[2].clone(), ids[0].clone()]);
    assert_eq!(order(&snap.terminals, "b"), [ids[1].clone()]);
    let db = again.ctx().db.lock().unwrap();
    assert_eq!(terminals::get(&db, &ids[1]).unwrap().unwrap().start_label.as_deref(), Some("team/proj"));
    drop(db);
    again.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
