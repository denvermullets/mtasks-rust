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
    tabs::replace_all(&db, &[Tab { id: "tab".into(), name: "tab".into(), team: None, project: None, cwd: None }]).unwrap();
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

#[tokio::test(flavor = "multi_thread")]
async fn closing_an_open_terminal_ends_its_shell_after_the_last_bytes() {
    use jait_proto::control::AttachResult;
    use jait_proto::envelope::{Body, Frame};
    let host = seeded();
    let ctx = host.host().ctx();
    // The shell holds its echo until the test says go, so the session is attached first
    // (bytes printed before the attach would arrive in the snapshot, not as Output).
    // It touches a marker after the echo, so the marker's existence means the bytes are
    // already in the PTY. Conditions to wait on, not sleeps to guess.
    let (go, marker) = (host.data_dir().join("go"), host.data_dir().join("printed"));
    let script = format!(
        "while [ ! -e '{go}' ]; do sleep 0.02; done; echo last-bytes; touch '{m}'; sleep 60",
        go = go.display(),
        m = marker.display()
    );
    ctx.live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script])));
    let mut c = client(&host).await;
    c.call(Call::Attach { terminal_id: "t".into() }).await.result_as::<AttachResult>().unwrap();
    let pid = ctx.live.with_running("t", |r| r.engine.pid()).unwrap() as i32;
    std::fs::write(&go, "").unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !marker.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the shell printed before the close");
    assert!(matches!(c.call(close("t", true)).await.outcome, Outcome::Ok(_)));
    assert!(!ctx.live.is_open("t"));
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "shell process is gone");
    // The removal delta arrives after the last stream bytes: by the time it is
    // read, those frames are already queued.
    loop {
        match c.next_event().await {
            Event::RosterDelta { removed, .. } if !removed.is_empty() => {
                assert_eq!(removed, ["t"]);
                break;
            }
            Event::RosterDelta { .. } | Event::Git { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    let mut text = Vec::new();
    let mut kinds: Vec<String> = Vec::new();
    while let Ok(b) = tokio::time::timeout(Duration::from_millis(50), c.next_binary()).await {
        match Frame::decode(&b) {
            Ok(Frame { body: Body::Output(o), .. }) => text.extend(o),
            Ok(other) => kinds.push(format!("{:?}", other.body).chars().take(60).collect::<String>()),
            Err(_) => {}
        }
    }
    assert!(String::from_utf8_lossy(&text).contains("last-bytes"), "attached client saw the final bytes; other frames: {kinds:?}");
    assert!(!stored(&host));
    host.shutdown().await;
}
