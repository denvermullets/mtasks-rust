//! Input holder (JRST-800, ADR 0011): typing takes it, the PTY follows the
//! holder's reported size, a non-holder's report only updates its own entry.

use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, Event, Key, KeyEvent, Mods, Outcome, RosterEntry,
};
use jait_proto::envelope::{Body, Frame, Size};

fn size(cols: u16, rows: u16) -> Size {
    Size { cols, rows, cell_w: 8, cell_h: 16 }
}

async fn report(c: &mut TestClient, id: &str, s: Size) {
    let r = c
        .call(Call::ReportSize { terminal_id: id.into(), cols: s.cols, rows: s.rows, cell_w: s.cell_w, cell_h: s.cell_h })
        .await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

async fn type_char(c: &mut TestClient, id: &str, ch: char) {
    let key = KeyEvent { key: Key::Char(ch), mods: Mods::default(), text: Some(ch.to_string()), option_as_alt: false };
    let r = c.call(Call::Key { terminal_id: id.into(), key }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

/// What one client has seen of a Terminal's stream.
#[derive(Default)]
struct Seen {
    output: Vec<u8>,
    resizes: Vec<(u64, Size)>,
}

/// Read frames until the output contains `needle`.
async fn pump(c: &mut TestClient, seen: &mut Seen, needle: &str) {
    while !String::from_utf8_lossy(&seen.output).contains(needle) {
        let b = tokio::time::timeout(Duration::from_secs(5), c.next_binary())
            .await
            .unwrap_or_else(|_| panic!("timed out for {needle:?}: {:?}", String::from_utf8_lossy(&seen.output)));
        let f = Frame::decode(&b).unwrap();
        match f.body {
            Body::Output(d) => seen.output.extend(d),
            Body::SnapshotPart { data, .. } => seen.output.extend(data),
            Body::Resize(s) => seen.resizes.push((f.seq, s)),
            _ => {}
        }
    }
}

/// Wait for the roster delta that makes a `kind` client the holder.
async fn next_holder(c: &mut TestClient, id: &str, kind: ClientKind) -> RosterEntry {
    loop {
        match c.event_within(Duration::from_secs(5)).await.expect("roster delta") {
            Event::RosterDelta { upserted, .. } => {
                if let Some(e) = upserted
                    .into_iter()
                    .find(|e| e.terminal_id == id && e.input_holder.as_ref().is_some_and(|h| h.kind == kind))
                {
                    return e;
                }
            }
            _ => {}
        }
    }
}

async fn setup() -> (TestHost, TestClient, TestClient, String) {
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    host.host().ctx().live.set_program(Some((
        "/bin/sh".into(),
        vec!["-c".into(), "stty raw -echo; echo READY; exec cat -v".into()],
    )));
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut device = TestClient::connect_as(&host, ClientKind::Device).await;
    let id = desktop
        .call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    desktop.call(Call::Attach { terminal_id: id.clone() }).await;
    device.call(Call::Attach { terminal_id: id.clone() }).await;
    (host, desktop, device, id)
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_moves_the_holder_and_the_pty_follows_its_size() {
    let (host, mut a, mut b, id) = setup().await;
    let (mut sa, mut sb) = (Seen::default(), Seen::default());
    report(&mut a, &id, size(100, 30)).await;
    report(&mut b, &id, size(40, 20)).await;
    assert!(host.host().ctx().roster.get(&id).unwrap().input_holder.is_none());

    type_char(&mut a, &id, 'a').await;
    next_holder(&mut b, &id, ClientKind::Desktop).await;

    type_char(&mut b, &id, 'b').await;
    next_holder(&mut a, &id, ClientKind::Device).await;
    let holder = host.host().ctx().roster.get(&id).unwrap().input_holder.unwrap();
    assert_eq!(holder.kind, ClientKind::Device);

    // Typing again as the holder changes nothing; wait for the echo on both.
    type_char(&mut b, &id, 'z').await;
    pump(&mut a, &mut sa, "abz").await;
    pump(&mut b, &mut sb, "abz").await;

    // Handoff A then B: 100x30, then 40x20, in the same order for both clients.
    let sizes = |s: &Seen| s.resizes.iter().map(|(_, s)| *s).collect::<Vec<_>>();
    assert_eq!(sizes(&sa), vec![size(100, 30), size(40, 20)]);
    assert_eq!(sa.resizes, sb.resizes, "both clients saw the same resizes at the same seqs");
    assert_eq!(sa.output, sb.output, "both clients saw the same bytes");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_non_holder_size_report_does_not_resize_the_pty() {
    let (host, mut a, mut b, id) = setup().await;
    let (mut sa, mut sb) = (Seen::default(), Seen::default());
    report(&mut b, &id, size(40, 20)).await;
    type_char(&mut b, &id, 'b').await;
    // A is not the holder: its report (and a later one) must not resize.
    report(&mut a, &id, size(90, 25)).await;
    report(&mut a, &id, size(91, 26)).await;
    type_char(&mut b, &id, 'c').await;
    pump(&mut a, &mut sa, "bc").await;
    pump(&mut b, &mut sb, "bc").await;
    let sizes = |s: &Seen| s.resizes.iter().map(|(_, s)| *s).collect::<Vec<_>>();
    assert_eq!(sizes(&sa), vec![size(40, 20)]);
    assert_eq!(sa.resizes, sb.resizes);

    // The holder's own later report does resize.
    report(&mut b, &id, size(50, 21)).await;
    type_char(&mut b, &id, 'd').await;
    pump(&mut a, &mut sa, "bcd").await;
    // The resize is ordered before the byte typed after it.
    assert_eq!(sizes(&sa), vec![size(40, 20), size(50, 21)]);
    host.shutdown().await;
}
