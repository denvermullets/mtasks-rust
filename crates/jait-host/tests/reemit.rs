//! Snapshot version mismatch falls back to VT re-emit (JRST-814, ADR 0009).

use std::collections::BTreeMap;
use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{AttachResult, Call, ClientKind, CreateResult, ResumeResult};
use jait_proto::envelope::{Body, Frame};
use jait_proto::hello::{Hello, HelloAnswer, SnapshotFormat};
use jait_term::engine::emulator::Emulator;
use jait_term::engine::Cmd;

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

fn script(host: &TestHost, body: &str) {
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), body.into()])));
}

fn host_lines(host: &TestHost, id: &str) -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    host.host().ctx().live.with_running(id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().lines());
        })));
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

async fn host_shows(host: &TestHost, id: &str, want: &str) {
    for _ in 0..100 {
        if host_lines(host, id).iter().any(|l| l.trim() == want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("host never showed {want}");
}

/// A client whose hello lists no snapshot format.
async fn old_client(host: &TestHost, resume: BTreeMap<String, u64>) -> TestClient {
    let mut c = TestClient::connect(host.socket_path()).await;
    let mut h = Hello::new(ClientKind::Desktop);
    h.snapshot_formats = vec![];
    h.resume = resume;
    match c.hello(h).await {
        HelloAnswer::Accepted { snapshot_format, .. } => assert_eq!(snapshot_format, SnapshotFormat::VtReemit),
        other => panic!("{other:?}"),
    }
    c
}

/// Read the Resize + VtReemit frames of one catch-up and build the screen.
async fn read_reemit(c: &mut TestClient) -> (Emulator, u64) {
    let f = Frame::decode(&c.next_binary().await).unwrap();
    let Body::Resize(size) = f.body else { panic!("Resize first, got {:?}", f.body) };
    let seq = f.seq;
    let mut emu = Emulator::new(size.cols, size.rows, 1000, &default_theme(), |_| {}, |_| {});
    loop {
        let f = Frame::decode(&c.next_binary().await).unwrap();
        assert_eq!(f.seq, seq, "all parts share the seq");
        let Body::VtReemit { end, data } = f.body else { panic!("re-emit, got {:?}", f.body) };
        emu.feed(&data);
        if end {
            return (emu, seq);
        }
    }
}

fn lines(emu: &mut Emulator) -> Vec<String> {
    emu.invalidate();
    emu.frame(false).unwrap().lines()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_only_reads_reemit_attaches_and_matches_the_host() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "printf 'one\\n\\033[31mred\\033[0m two\\n'; sleep 30");
    let mut setup = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut setup).await;
    // Start it, then let the output land so the screen is not empty.
    setup.call(Call::Attach { terminal_id: id.clone() }).await;
    host_shows(&host, &id, "red two").await;

    let mut c = old_client(&host, BTreeMap::new()).await;
    let r = c.call(Call::Attach { terminal_id: id.clone() }).await;
    assert!(r.result_as::<AttachResult>().unwrap().reemit, "response says the fallback was used");
    let (mut emu, _) = read_reemit(&mut c).await;
    assert_eq!(lines(&mut emu), host_lines(&host, &id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_reads_format_1_is_not_flagged() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo one; sleep 30");
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut c).await;
    let r = c.call(Call::Attach { terminal_id: id }).await;
    assert!(!r.result_as::<AttachResult>().unwrap().reemit);
    let f = Frame::decode(&c.next_binary().await).unwrap();
    assert!(matches!(f.body, Body::SnapshotPart { .. }));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_past_the_ring_uses_the_fallback_too() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo one; sleep 30");
    let mut setup = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut setup).await;
    setup.call(Call::Attach { terminal_id: id.clone() }).await;
    host_shows(&host, &id, "one").await;

    let mut c = old_client(&host, BTreeMap::new()).await;
    // A seq from the future cannot be replayed: a snapshot, as a re-emit.
    let r = c.call(Call::Resume { terminal_id: id.clone(), last_seq: 1_000_000 }).await;
    let r = r.result_as::<ResumeResult>().unwrap();
    assert!(!r.replayed && r.reemit);
    let (mut emu, seq) = read_reemit(&mut c).await;
    assert_eq!(seq, r.seq);
    assert_eq!(lines(&mut emu), host_lines(&host, &id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_resume_past_the_ring_uses_the_fallback_too() {
    let host = TestHost::start();
    seed(&host);
    script(&host, "echo one; sleep 30");
    let mut setup = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = make(&mut setup).await;
    setup.call(Call::Attach { terminal_id: id.clone() }).await;
    host_shows(&host, &id, "one").await;

    let mut c = old_client(&host, BTreeMap::from([(id.clone(), 1_000_000)])).await;
    let (mut emu, _) = read_reemit(&mut c).await;
    assert_eq!(lines(&mut emu), host_lines(&host, &id));
    host.shutdown().await;
}
