use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, ErrorCode, Key, KeyEvent, Mods, Outcome};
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

fn press(key: Key, mods: Mods, text: Option<&str>) -> KeyEvent {
    KeyEvent { key, mods, text: text.map(String::from), option_as_alt: false }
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

async fn key(c: &mut TestClient, id: &str, k: KeyEvent) {
    let r = c.call(Call::Key { terminal_id: id.into(), key: k }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_text_enter_and_ctrl_alt_combos() {
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, "").await;
    key(&mut c, &id, press(Key::Char('q'), Mods::default(), Some("q"))).await;
    wait_for(&mut c, &mut seen, "q").await;
    key(&mut c, &id, press(Key::Enter, Mods::default(), None)).await;
    wait_for(&mut c, &mut seen, "^M").await;
    key(&mut c, &id, press(Key::Char('c'), Mods { ctrl: true, ..Mods::default() }, None)).await;
    wait_for(&mut c, &mut seen, "^C").await;
    // Option-as-alt: Alt+key is ESC-prefixed.
    let mut k = press(Key::Char('y'), Mods { alt: true, ..Mods::default() }, Some("y"));
    k.option_as_alt = true;
    key(&mut c, &id, k).await;
    wait_for(&mut c, &mut seen, "^[y").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn arrows_are_normal_until_a_program_sets_application_cursor_mode() {
    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, "").await;
    key(&mut c, &id, press(Key::ArrowUp, Mods::default(), None)).await;
    wait_for(&mut c, &mut seen, "^[[A").await;
    host.shutdown().await;

    let host = TestHost::start();
    let (mut c, id, mut seen) = start(&host, r"printf '\033[?1h';").await;
    key(&mut c, &id, press(Key::ArrowUp, Mods::default(), None)).await;
    wait_for(&mut c, &mut seen, "^[OA").await;
    key(&mut c, &id, press(Key::ArrowLeft, Mods::default(), None)).await;
    wait_for(&mut c, &mut seen, "^[OD").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_reaches_a_shell_and_echoes_in_the_stream() {
    let host = TestHost::start();
    seed(&host);
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "echo READY; exec cat".into()])));
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    let mut seen = Vec::new();
    wait_for(&mut c, &mut seen, "READY").await;
    for ch in "hi".chars() {
        key(&mut c, &id, press(Key::Char(ch), Mods::default(), Some(&ch.to_string()))).await;
    }
    key(&mut c, &id, press(Key::Enter, Mods::default(), None)).await;
    // The tty echoes the typing, then cat prints the line back.
    wait_for(&mut c, &mut seen, "hi\r\nhi").await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_targets_and_keys_are_errors() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    let code = |o: Outcome| match o {
        Outcome::Err(e) => e.code,
        o => panic!("{o:?}"),
    };
    let k = press(Key::Enter, Mods::default(), None);
    // Stopped Terminal.
    assert_eq!(code(c.call(Call::Key { terminal_id: id.clone(), key: k.clone() }).await.outcome), ErrorCode::Refused);
    assert_eq!(code(c.call(Call::Key { terminal_id: "nope".into(), key: k }).await.outcome), ErrorCode::NotFound);
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 5".into()])));
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    let bad = press(Key::Unknown, Mods::default(), None);
    assert_eq!(code(c.call(Call::Key { terminal_id: id, key: bad }).await.outcome), ErrorCode::Invalid);
    host.shutdown().await;
}
