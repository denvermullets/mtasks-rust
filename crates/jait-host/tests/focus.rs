//! Focus (JRST-801, JRST-805): one focused Terminal per client; focus takes
//! the size only when nobody holds input; focus clears Needs you.

use std::time::{Duration, Instant};

use jait_host::status;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, Event, Key, KeyEvent, Mods, NeedKind, Outcome, TerminalState,
};
use jait_proto::envelope::{Body, Frame, Size};

fn size(cols: u16, rows: u16) -> Size {
    Size { cols, rows, cell_w: 8, cell_h: 16 }
}

async fn ok(c: &mut TestClient, call: Call) {
    let r = c.call(call).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
}

async fn report(c: &mut TestClient, id: &str, s: Size) {
    ok(c, Call::ReportSize { terminal_id: id.into(), cols: s.cols, rows: s.rows, cell_w: s.cell_w, cell_h: s.cell_h })
        .await;
}

async fn focus(c: &mut TestClient, id: &str) {
    ok(c, Call::Focus { terminal_id: id.into() }).await;
}

async fn create(c: &mut TestClient, name: &str) -> String {
    c.call(Call::Create { tab_id: "t1".into(), name: name.into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id
}

async fn host_with(script: &str) -> TestHost {
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script.into()])));
    host
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Read binary frames until a Resize arrives.
async fn next_resize(c: &mut TestClient) -> Size {
    loop {
        let b = tokio::time::timeout(Duration::from_secs(5), c.next_binary()).await.expect("resize frame");
        if let Body::Resize(s) = Frame::decode(&b).unwrap().body {
            return s;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn focusing_another_terminal_unfocuses_the_previous_one() {
    let host = host_with("exec cat").await;
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let t1 = create(&mut a, "one").await;
    let t2 = create(&mut a, "two").await;
    let ctx = host.host().ctx();
    focus(&mut a, &t1).await;
    assert!(ctx.input.lock().unwrap().is_focused(&t1));
    focus(&mut a, &t2).await;
    {
        let h = ctx.input.lock().unwrap();
        assert!(!h.is_focused(&t1) && h.is_focused(&t2));
    }
    // Disconnect clears it.
    drop(a);
    until("focus cleared", || !ctx.input.lock().unwrap().is_focused(&t2)).await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blur_clears_focus_so_the_terminal_is_no_longer_watched() {
    let host = host_with("exec cat").await;
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let t1 = create(&mut a, "one").await;
    let ctx = host.host().ctx();
    focus(&mut a, &t1).await;
    focus(&mut b, &t1).await;
    ok(&mut a, Call::Blur {}).await;
    // Another client still watching: still focused.
    assert!(ctx.input.lock().unwrap().is_focused(&t1));
    ok(&mut b, Call::Blur {}).await;
    assert!(!ctx.input.lock().unwrap().is_focused(&t1));
    // Blur with nothing focused is fine.
    ok(&mut b, Call::Blur {}).await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_after_the_holder_leaves_takes_the_holder_and_the_size() {
    let host = host_with("stty raw -echo; exec cat -v").await;
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    let id = create(&mut a, "x").await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    b.call(Call::Attach { terminal_id: id.clone() }).await;
    report(&mut a, &id, size(100, 30)).await;
    report(&mut b, &id, size(40, 20)).await;
    let key = KeyEvent { key: Key::Char('a'), mods: Mods::default(), text: Some("a".into()), option_as_alt: false };
    ok(&mut a, Call::Key { terminal_id: id.clone(), key }).await;
    let ctx = host.host().ctx();
    assert_eq!(ctx.roster.get(&id).unwrap().input_holder.unwrap().kind, ClientKind::Desktop);

    // Attached holder: B's focus changes nothing.
    focus(&mut b, &id).await;
    assert_eq!(ctx.roster.get(&id).unwrap().input_holder.unwrap().kind, ClientKind::Desktop);

    // The holder detaches (disconnects): nobody holds input; the PTY keeps its size.
    drop(a);
    until("holder released", || ctx.roster.get(&id).unwrap().input_holder.is_none()).await;
    assert_eq!(next_resize(&mut b).await, size(100, 30));

    // B focuses again: it becomes the holder and the PTY resizes to it.
    focus(&mut b, &id).await;
    assert_eq!(ctx.roster.get(&id).unwrap().input_holder.unwrap().kind, ClientKind::Device);
    assert_eq!(next_resize(&mut b).await, size(40, 20));
    host.shutdown().await;
}

async fn tick_until_need(host: &TestHost, id: &str) {
    let ctx = host.host().ctx();
    let end = Instant::now() + Duration::from_secs(90);
    while ctx.status.need(id).is_none() {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "no need appeared");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_clears_needs_you_but_attach_alone_does_not() {
    let host = host_with("printf '\\033]9;hello\\007'; sleep 30").await;
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = create(&mut a, "x").await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    tick_until_need(&host, &id).await;
    let ctx = host.host().ctx();
    assert_eq!(ctx.roster.get(&id).unwrap().state, TerminalState::NeedsYou);
    assert_eq!(ctx.roster.get(&id).unwrap().need, Some(NeedKind::Notified));

    // Another client attaches only: still Needs you.
    let mut b = TestClient::connect_as(&host, ClientKind::Device).await;
    b.call(Call::Attach { terminal_id: id.clone() }).await;
    status::tick(ctx, Instant::now());
    assert_eq!(ctx.roster.get(&id).unwrap().state, TerminalState::NeedsYou);

    focus(&mut b, &id).await;
    assert!(ctx.status.need(&id).is_none());
    // The Host's own sampler can be mid-tick while focus lands and write the
    // old need to the roster once; the next tick settles it.
    let end = Instant::now() + Duration::from_secs(90);
    while ctx.roster.get(&id).unwrap().need.is_some() {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "focus did not clear the need on the roster");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(ctx.status.need(&id).is_none());
    assert_ne!(ctx.roster.get(&id).unwrap().state, TerminalState::NeedsYou);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_already_focused_when_the_need_arrives_stays_clear() {
    let host = host_with("sleep 1; printf '\\033]9;hello\\007'; sleep 30").await;
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let id = create(&mut a, "x").await;
    a.call(Call::Attach { terminal_id: id.clone() }).await;
    focus(&mut a, &id).await;
    let ctx = host.host().ctx();
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        status::tick(ctx, Instant::now());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ctx.status.need(&id).is_none());
    assert_ne!(ctx.roster.get(&id).unwrap().state, TerminalState::NeedsYou);
    // No Notify either.
    while let Some(e) = a.event_within(Duration::from_millis(200)).await {
        assert!(!matches!(e, Event::Notify { .. }), "{e:?}");
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_on_an_unknown_terminal_is_not_found() {
    let host = host_with("exec cat").await;
    let mut a = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = a.call(Call::Focus { terminal_id: "nope".into() }).await;
    assert!(matches!(r.outcome, Outcome::Err(_)), "{r:?}");
    host.shutdown().await;
}
