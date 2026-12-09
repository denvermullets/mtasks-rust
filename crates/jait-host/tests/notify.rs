use std::time::{Duration, Instant};

use jait_host::status;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, Event};

async fn open(host: &TestHost, script: &str) -> (TestClient, TestClient, String) {
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script.into()])));
    let mut a = TestClient::connect_as(host, ClientKind::Desktop).await;
    let b = TestClient::connect_as(host, ClientKind::Desktop).await;
    let id = a
        .call(Call::Create { tab_id: "t1".into(), name: "build".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    a.call(Call::Detach { terminal_id: id.clone() }).await;
    (a, b, id)
}

/// Tick until the Terminal's need shows up (its signal was read).
async fn tick_until_need(host: &TestHost, id: &str) {
    let ctx = host.host().ctx();
    let end = Instant::now() + Duration::from_secs(10);
    while ctx.status.need(id).is_none() {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "no need appeared");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn next_notify(c: &mut TestClient, wait: Duration) -> Option<Event> {
    let end = Instant::now() + wait;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match c.event_within(left).await {
            Some(e @ Event::Notify { .. }) => return Some(e),
            Some(_) => {}
            None => return None,
        }
    }
    None
}

#[tokio::test(flavor = "multi_thread")]
async fn osc9_sends_one_notify_to_every_client_and_does_not_repeat() {
    let host = TestHost::start();
    let (mut a, mut b, id) = open(&host, "printf '\\033]9;hello\\007'; sleep 30").await;
    tick_until_need(&host, &id).await;
    for c in [&mut a, &mut b] {
        match next_notify(c, Duration::from_secs(5)).await {
            Some(Event::Notify { terminal_id, title, body }) => {
                assert_eq!(terminal_id, id);
                assert!(title.contains("build"), "{title}");
                assert_eq!(body, "hello");
            }
            other => panic!("expected notify, got {other:?}"),
        }
    }
    // More ticks with the same need: no second notify.
    let ctx = host.host().ctx();
    for _ in 0..3 {
        status::tick(ctx, Instant::now());
    }
    for c in [&mut a, &mut b] {
        assert!(next_notify(c, Duration::from_millis(500)).await.is_none());
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_notify_for_a_terminal_someone_is_watching() {
    let host = TestHost::start();
    // The program waits so the watched mark is set before its output.
    let (mut a, _b, id) = open(&host, "sleep 1; printf '\\033]9;hello\\007'; sleep 30").await;
    let ctx = host.host().ctx();
    ctx.status.set_watched(&id, true);
    // Watched: the signal is read but flags nothing (JRST-805), so no banner.
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        status::tick(ctx, Instant::now());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ctx.status.need(&id).is_none());
    assert!(next_notify(&mut a, Duration::from_millis(500)).await.is_none());
    host.shutdown().await;
}
