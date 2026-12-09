use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, ErrorCode, Mods, Outcome, WheelEvent};
use jait_proto::envelope::{Body, Frame};

async fn start(host: &TestHost, prelude: &str) -> (TestClient, String, Vec<u8>) {
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    let script = format!("stty raw -echo; {prelude} echo READY; exec cat -v");
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script])));
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    let mut seen = Vec::new();
    wait_for(&mut c, &mut seen, "READY").await;
    (c, id, seen)
}

async fn wait_for(c: &mut TestClient, seen: &mut Vec<u8>, needle: &str) {
    while !String::from_utf8_lossy(seen).contains(needle) {
        let b = tokio::time::timeout(std::time::Duration::from_secs(5), c.next_binary())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}; saw {:?}", String::from_utf8_lossy(seen)));
        match Frame::decode(&b).unwrap().body {
            Body::Output(d) => seen.extend(d),
            Body::SnapshotPart { data, .. } => seen.extend(data),
            _ => {}
        }
    }
}

fn wheel(rows: f32) -> WheelEvent {
    WheelEvent { rows, col: 4, row: 2, mods: Mods::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn wheel_is_reported_to_a_program_that_tracks_the_mouse() {
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, r"printf '\033[?1000h\033[?1006h';").await;
    let r = c.call(Call::Wheel { terminal_id: id.clone(), wheel: wheel(1.0) }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    // Button four (wheel up), SGR encoding, 1-based cell.
    wait_for(&mut c, &mut seen, "^[[<64;5;3M").await;
    c.call(Call::Wheel { terminal_id: id, wheel: wheel(-1.0) }).await;
    wait_for(&mut c, &mut seen, "^[[<65;5;3M").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wheel_checks_the_terminal() {
    let host = TestHost::start();
    let (mut c, _id, _) = start(&host, "").await;
    let r = c.call(Call::Wheel { terminal_id: "nope".into(), wheel: wheel(1.0) }).await;
    assert!(matches!(&r.outcome, Outcome::Err(e) if e.code == ErrorCode::NotFound), "{r:?}");
    host.shutdown().await;
}
