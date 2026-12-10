//! JRST-871: the desktop's light/dark reaches the Host's emulators.

use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, ErrorCode, Outcome, ThemeInfo};
use jait_proto::envelope::{Body, Frame};

fn theme(light: bool) -> ThemeInfo {
    ThemeInfo {
        fg: [1, 2, 3],
        bg: [4, 5, 6],
        cursor: [7, 8, 9],
        selection: [10, 11, 12],
        light,
        ansi: vec![[0, 0, 0]; 16],
    }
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

fn seed(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
}

/// Attach a Terminal running `prelude` then a raw-mode `cat -v`, which shows
/// the replies typed into the PTY as `^[...`.
async fn start(host: &TestHost, c: &mut TestClient, prelude: &str) -> Vec<u8> {
    seed(host);
    let script = format!("stty raw -echo; {prelude} echo READY; exec cat -v");
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script])));
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id }).await;
    let mut seen = Vec::new();
    wait_for(c, &mut seen, "READY").await;
    seen
}

async fn set(c: &mut TestClient, light: bool) {
    let r = c.call(Call::SetTheme { theme: theme(light) }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

async fn connect(host: &TestHost) -> TestClient {
    TestClient::connect_as(host, ClientKind::Desktop).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_light_desktop_is_answered_light() {
    let host = TestHost::start();
    let mut c = connect(&host).await;
    set(&mut c, true).await;
    let mut seen = start(&host, &mut c, r"printf '\033[?996n'; sleep 0.3;").await;
    wait_for(&mut c, &mut seen, "^[[?997;2n").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_is_dark() {
    let host = TestHost::start();
    let mut c = connect(&host).await;
    let mut seen = start(&host, &mut c, r"printf '\033[?996n'; sleep 0.3;").await;
    wait_for(&mut c, &mut seen, "^[[?997;1n").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheme_report_subscriber_is_told_on_change() {
    let host = TestHost::start();
    let mut c = connect(&host).await;
    let mut seen = start(&host, &mut c, r"printf '\033[?2031h';").await;
    set(&mut c, true).await;
    wait_for(&mut c, &mut seen, "^[[?997;2n").await;
    set(&mut c, false).await;
    wait_for(&mut c, &mut seen, "^[[?997;1n").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_already_open_terminal_is_answered_with_the_pushed_theme() {
    let host = TestHost::start();
    let mut c = connect(&host).await;
    seed(&host);
    // Query only after the theme was pushed (the shell waits a second).
    let script = r"stty raw -echo; printf STARTED; sleep 1; printf '\033[?996n'; sleep 0.3; echo READY; exec cat -v";
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script.into()])));
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id }).await;
    let mut seen = Vec::new();
    wait_for(&mut c, &mut seen, "STARTED").await;
    set(&mut c, true).await;
    wait_for(&mut c, &mut seen, "^[[?997;2n").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_palette_without_sixteen_colours_is_invalid() {
    let host = TestHost::start();
    let mut c = connect(&host).await;
    let mut t = theme(true);
    t.ansi.pop();
    let r = c.call(Call::SetTheme { theme: t }).await;
    match r.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::Invalid),
        other => panic!("{other:?}"),
    }
    host.shutdown().await;
}
