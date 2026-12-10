//! Catch-up snapshot past the 256 KB unsent-backlog cap (JRST-803).

use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult};
use jait_proto::envelope::{Assembler, Body, Frame, Progress};
use jait_term::engine::emulator::Emulator;
use jait_term::engine::Cmd;

fn seed(host: &TestHost) {
    let db = host.host().ctx().db.lock().unwrap();
    tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
}

/// Create a Terminal that runs `body`, and attach `c` to it.
async fn open(host: &TestHost, c: &mut TestClient, body: &str) -> String {
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), body.into()])));
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    id
}

fn host_lines(host: &TestHost, id: &str) -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    host.host().ctx().live.with_running(id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().lines());
        })));
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap().into_iter().map(|l| format!("{l:?}")).collect()
}

fn host_shows(host: &TestHost, id: &str, want: &str) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let want = want.to_string();
    host.host().ctx().live.with_running(id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().contains_line(&want));
        })));
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

async fn wait_host_shows(host: &TestHost, id: &str, want: &str) {
    for _ in 0..600 {
        if host_shows(host, id, want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("Host never showed {want:?}");
}

/// What a client does with one Terminal's frames: a mirror that rebuilds from
/// each snapshot and follows Output while it is in sequence.
struct Mirror {
    id: String,
    asm: Assembler,
    emu: Option<Emulator>,
    last: u64,
    snapshots: usize,
    bytes: usize,
}

impl Mirror {
    fn new(id: &str) -> Mirror {
        Mirror { id: id.to_string(), asm: Assembler::new(), emu: None, last: 0, snapshots: 0, bytes: 0 }
    }

    /// Apply a frame if it is this Terminal's; false if it belongs to another.
    fn apply(&mut self, f: &Frame, len: usize) -> bool {
        if f.terminal_id != self.id {
            return false;
        }
        self.bytes += len;
        match &f.body {
            Body::SnapshotPart { .. } => {
                if let Progress::Done(b) = self.asm.push(f).unwrap() {
                    self.asm = Assembler::new();
                    self.emu = Some(Emulator::from_snapshot(&b, 1000, &default_theme(), |_| {}, |_| {}).unwrap());
                    self.last = f.seq;
                    self.snapshots += 1;
                }
            }
            Body::Output(b) => {
                // A gap (dropped backlog) means: wait for the next snapshot.
                if f.seq == self.last + 1 {
                    if let Some(e) = self.emu.as_mut() {
                        e.feed(b);
                    }
                    self.last = f.seq;
                }
            }
            _ => {}
        }
        true
    }

    fn shows(&mut self, want: &str) -> bool {
        self.emu.as_mut().is_some_and(|e| {
            e.invalidate();
            e.frame(false).is_some_and(|f| f.contains_line(want))
        })
    }

    fn lines(&mut self) -> Vec<String> {
        let e = self.emu.as_mut().unwrap();
        e.invalidate();
        e.frame(false).unwrap().lines().into_iter().map(|l| format!("{l:?}")).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_stops_reading_gets_a_catch_up_snapshot_and_ends_equal_to_the_host() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = open(&host, &mut c, "sleep 1; seq 1 200000; echo flood-done; sleep 30").await;

    // Not reading while the flood runs.
    wait_host_shows(&host, &id, "flood-done").await;

    let mut m = Mirror::new(&id);
    while !m.shows("flood-done") {
        let b = c.next_binary().await;
        let f = Frame::decode(&b).unwrap();
        m.apply(&f, b.len());
    }
    assert!(m.snapshots >= 2, "a catch-up snapshot after the initial one, got {}", m.snapshots);
    assert!(m.bytes < 1024 * 1024, "the backlog was dropped, not delivered ({} bytes)", m.bytes);
    assert_eq!(m.lines(), host_lines(&host, &id));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_terminal_on_the_socket_keeps_flowing() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let a = open(&host, &mut c, "sleep 1; seq 1 200000; echo flood-done; sleep 30").await;
    let b = open(&host, &mut c, "sleep 2; echo bee-one; sleep 30").await;
    wait_host_shows(&host, &a, "flood-done").await;
    wait_host_shows(&host, &b, "bee-one").await;

    let (mut ma, mut mb) = (Mirror::new(&a), Mirror::new(&b));
    while !(ma.shows("flood-done") && mb.shows("bee-one")) {
        let bytes = c.next_binary().await;
        let f = Frame::decode(&bytes).unwrap();
        if !ma.apply(&f, bytes.len()) {
            mb.apply(&f, bytes.len());
        }
    }
    assert!(ma.snapshots >= 2);
    // B never needed a catch-up and A's flood did not queue in front of it.
    assert_eq!(mb.snapshots, 1);
    assert!(ma.bytes < 1024 * 1024, "A's backlog was dropped ({} bytes)", ma.bytes);
    assert_eq!(ma.lines(), host_lines(&host, &a));
    assert_eq!(mb.lines(), host_lines(&host, &b));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_keeps_up_never_gets_a_catch_up_snapshot() {
    let host = TestHost::start();
    seed(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = open(&host, &mut c, "sleep 0.5; i=0; while [ $i -lt 300 ]; do echo line-$i; i=$((i+1)); done; echo steady-done; sleep 30").await;
    let mut m = Mirror::new(&id);
    while !m.shows("steady-done") {
        let b = c.next_binary().await;
        let f = Frame::decode(&b).unwrap();
        m.apply(&f, b.len());
    }
    assert_eq!(m.snapshots, 1, "only the attach snapshot");
    host.shutdown().await;
}
