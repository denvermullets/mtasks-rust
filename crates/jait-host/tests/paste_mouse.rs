use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, ErrorCode, Mods, MouseAction, MouseButton, MouseEvent, Outcome,
};
use jait_proto::envelope::{Body, Frame};

fn seed(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
}

async fn make(c: &mut TestClient) -> String {
    c.call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id
}

/// Read frames until everything seen so far contains `needle`.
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

/// A raw-mode `cat -v` (shows control bytes as ^X), optionally after `prelude`.
async fn start(host: &TestHost, prelude: &str) -> (TestClient, String, Vec<u8>) {
    seed(host);
    let script = format!("stty raw -echo; {prelude} echo READY; exec cat -v");
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script])));
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    let mut seen = Vec::new();
    wait_for(&mut c, &mut seen, "READY").await;
    (c, id, seen)
}

async fn paste(c: &mut TestClient, id: &str, text: &str) {
    let r = c.call(Call::Paste { terminal_id: id.into(), text: text.into() }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

async fn mouse(c: &mut TestClient, id: &str, action: MouseAction, col: i32, row: i32) {
    let mouse = MouseEvent { action, col, row, mods: Mods::default() };
    let r = c.call(Call::Mouse { terminal_id: id.into(), mouse }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

fn text(seen: &[u8]) -> String {
    String::from_utf8_lossy(seen).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn paste_is_bracketed_only_when_the_program_asked() {
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, "").await;
    paste(&mut c, &id, "plain").await;
    wait_for(&mut c, &mut seen, "plain").await;
    assert!(!text(&seen).contains("^[[200~"), "{:?}", text(&seen));
    host.shutdown().await;

    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, r"printf '\033[?2004h';").await;
    paste(&mut c, &id, "wrapped").await;
    wait_for(&mut c, &mut seen, "^[[200~wrapped^[[201~").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mouse_is_reported_in_the_encoding_the_program_asked_for() {
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, r"printf '\033[?1000h\033[?1006h';").await;
    mouse(&mut c, &id, MouseAction::Press(MouseButton::Left), 4, 2).await;
    wait_for(&mut c, &mut seen, "^[[<0;5;3M").await;
    mouse(&mut c, &id, MouseAction::Release(MouseButton::Left), 4, 2).await;
    wait_for(&mut c, &mut seen, "^[[<0;5;3m").await;
    host.shutdown().await;

    // Without SGR the classic encoding: ESC [ M, then button, col, row each + 32.
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, r"printf '\033[?1000h';").await;
    mouse(&mut c, &id, MouseAction::Press(MouseButton::Left), 4, 2).await;
    wait_for(&mut c, &mut seen, "^[[M %#").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mouse_is_dropped_when_the_program_is_not_tracking() {
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, "").await;
    mouse(&mut c, &id, MouseAction::Press(MouseButton::Left), 4, 2).await;
    mouse(&mut c, &id, MouseAction::Release(MouseButton::Left), 4, 2).await;
    // A later paste proves the earlier events were already handled.
    paste(&mut c, &id, "after").await;
    wait_for(&mut c, &mut seen, "after").await;
    assert!(!text(&seen).contains("^[["), "{:?}", text(&seen));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn paste_and_mouse_check_the_terminal() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await; // created, never attached: Stopped
    let r = c.call(Call::Paste { terminal_id: id.clone(), text: "x".into() }).await;
    assert!(matches!(&r.outcome, Outcome::Err(e) if e.code == ErrorCode::Refused), "{r:?}");
    let m = MouseEvent { action: MouseAction::Move, col: 0, row: 0, mods: Mods::default() };
    let r = c.call(Call::Mouse { terminal_id: id, mouse: m }).await;
    assert!(matches!(&r.outcome, Outcome::Err(e) if e.code == ErrorCode::Refused), "{r:?}");
    let r = c.call(Call::Paste { terminal_id: "nope".into(), text: "x".into() }).await;
    assert!(matches!(&r.outcome, Outcome::Err(e) if e.code == ErrorCode::NotFound), "{r:?}");
    let r = c.call(Call::Mouse { terminal_id: "nope".into(), mouse: m }).await;
    assert!(matches!(&r.outcome, Outcome::Err(e) if e.code == ErrorCode::NotFound), "{r:?}");
    host.shutdown().await;
}
