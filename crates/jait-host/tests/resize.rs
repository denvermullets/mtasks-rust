use std::time::Duration;

use jait_host::live::default_theme;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult};
use jait_proto::envelope::{Assembler, Body, Frame, Progress, Size};
use jait_term::engine::emulator::Emulator;
use jait_term::engine::Cmd;

const LONG: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

async fn next_frame(c: &mut TestClient) -> Frame {
    Frame::decode(&c.next_binary().await).unwrap()
}

fn lines_of_host(host: &TestHost, id: &str) -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    host.host().ctx().live.with_running(id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            emu.invalidate();
            let _ = tx.send(emu.frame(false).unwrap().lines());
        })));
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap()
}

fn apply(emu: &mut Emulator, f: &Frame) {
    match &f.body {
        Body::Output(b) => emu.feed(b),
        Body::Resize(s) => {
            emu.resize(s.cols, s.rows, s.cell_w as f32, s.cell_h as f32);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resize_travels_in_seq_order_and_the_mirror_stays_equal() {
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    let script = format!("echo one; sleep 1.5; echo {LONG}; sleep 30");
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script])));
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = c
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: id.clone() }).await;

    let mut asm = Assembler::new();
    let (mut emu, mut last) = loop {
        let f = next_frame(&mut c).await;
        if let Progress::Done(b) = asm.push(&f).unwrap() {
            break (Emulator::from_snapshot(&b, 1000, &default_theme(), |_| {}, |_| {}).unwrap(), f.seq);
        }
    };

    let mut seen_one = false;
    let mut resized_at = None;
    loop {
        emu.invalidate();
        let text = emu.frame(false).map(|f| f.lines()).unwrap_or_default();
        if !seen_one && text.iter().any(|l| l.contains("one")) {
            seen_one = true;
            let phone = Size { cols: 20, rows: 30, cell_w: 9, cell_h: 18 };
            assert!(host.host().ctx().resize_terminal(&id, phone));
        }
        if resized_at.is_some() && text.iter().any(|l| l.contains("uvwxyz0123456789")) {
            break;
        }
        let f = next_frame(&mut c).await;
        assert_eq!(f.seq, last + 1, "seq rises with no gaps");
        last = f.seq;
        if matches!(f.body, Body::Resize(_)) {
            assert!(seen_one, "the resize comes after the output before it");
            resized_at = Some(f.seq);
        }
        apply(&mut emu, &f);
    }
    emu.invalidate();
    assert_eq!(emu.frame(false).unwrap().lines(), lines_of_host(&host, &id));
    host.shutdown().await;
}
