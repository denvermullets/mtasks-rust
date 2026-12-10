//! A re-emit client past the backlog cap gets a re-emit catch-up, never a
//! binary snapshot (JRST-803 + JRST-814).

use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult};
use jait_proto::envelope::{Body, Frame};
use jait_proto::hello::{Hello, HelloAnswer, SnapshotFormat};
use jait_term::engine::emulator::Emulator;
use jait_term::engine::Cmd;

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

#[tokio::test(flavor = "multi_thread")]
async fn a_reemit_client_that_stops_reading_gets_a_reemit_catch_up() {
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    let mut c = TestClient::connect(host.socket_path()).await;
    let mut h = Hello::new(ClientKind::Desktop);
    h.snapshot_formats = vec![];
    match c.hello(h).await {
        HelloAnswer::Accepted { snapshot_format, .. } => assert_eq!(snapshot_format, SnapshotFormat::VtReemit),
        other => panic!("{other:?}"),
    }
    host.host().ctx().live.set_program(Some((
        "/bin/sh".into(),
        vec!["-c".into(), "sleep 1; seq 1 200000; echo flood-done; sleep 30".into()],
    )));
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id.clone() }).await;

    // Not reading while the flood runs.
    for _ in 0..600 {
        if host_shows(&host, &id, "flood-done") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let mut emu: Option<Emulator> = None;
    let mut pending: Option<Emulator> = None;
    let (mut last, mut screens, mut size) = (0u64, 0usize, None);
    loop {
        let f = Frame::decode(&c.next_binary().await).unwrap();
        match f.body {
            Body::SnapshotPart { .. } => panic!("a re-emit client must never get a binary snapshot"),
            Body::Resize(s) => {
                size = Some(s);
                pending = Some(Emulator::new(s.cols, s.rows, 1000, &default_theme(), |_| {}, |_| {}));
            }
            Body::VtReemit { end, data } => {
                let e = pending.as_mut().expect("Resize precedes re-emit parts");
                e.feed(&data);
                if end {
                    emu = pending.take();
                    last = f.seq;
                    screens += 1;
                }
            }
            Body::Output(b) => {
                if f.seq == last + 1 {
                    if let Some(e) = emu.as_mut() {
                        e.feed(&b);
                    }
                    last = f.seq;
                }
            }
        }
        let shows = emu.as_mut().is_some_and(|e| {
            e.invalidate();
            e.frame(false).is_some_and(|fr| fr.contains_line("flood-done"))
        });
        if shows {
            break;
        }
    }
    assert!(size.is_some());
    assert!(screens >= 2, "a re-emit catch-up after the initial one, got {screens}");
    host.shutdown().await;
}
