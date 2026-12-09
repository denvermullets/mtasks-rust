use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_host::upgrade::{Config, Upgrader};
use jait_proto::control::{
    AttachResult, Call, ClientKind, CreateResult, Done, ErrorCode, Event, Outcome, RosterEntry, TerminalState,
};

fn replace(exe: &Path, body: &str) {
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, body).unwrap();
    std::fs::rename(&tmp, exe).unwrap();
}

async fn until_waiting(c: &mut TestClient, want: bool) {
    loop {
        match c.event_within(Duration::from_secs(5)).await {
            Some(Event::UpdateWaiting { waiting }) if waiting == want => return,
            Some(_) => {}
            None => panic!("no UpdateWaiting({want})"),
        }
    }
}

fn code(outcome: Outcome) -> ErrorCode {
    match outcome {
        Outcome::Err(e) => e.code,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("jait-r2u-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_stops_every_terminal_and_the_upgrade_runs() {
    let dir = temp("flow");
    let exe = dir.join("jait-host");
    std::fs::write(&exe, "v1").unwrap();

    let host = TestHost::start();
    let ctx = host.host().ctx().clone();
    {
        let db = ctx.db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    ctx.live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 60".into()])));
    let count = Arc::new(AtomicUsize::new(0));
    let c2 = count.clone();
    let mut cfg = Config::new(
        exe.clone(),
        Arc::new(move |_| {
            c2.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    );
    cfg.settle = Duration::from_millis(50);
    let _up = Upgrader::spawn(ctx.clone(), cfg);

    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let t = c
        .call(Call::Create { tab_id: "t1".into(), name: "named".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    c.call(Call::Attach { terminal_id: t.clone() }).await.result_as::<AttachResult>().unwrap();

    // Nothing waiting: refused.
    assert_eq!(code(c.call(Call::RestartToUpdate { confirm: true }).await.outcome), ErrorCode::Refused);

    // A newer binary arrives while the Terminal is Open: clients hear "waiting".
    replace(&exe, "v2 longer");
    until_waiting(&mut c, true).await;
    assert!(ctx.is_update_waiting());
    assert_eq!(count.load(Ordering::SeqCst), 0);

    // A client connecting now is told right after the roster.
    let mut late = TestClient::connect_as(&host, ClientKind::Desktop).await;
    assert!(matches!(late.next_event().await, Event::RosterFull { .. }));
    until_waiting(&mut late, true).await;

    // A device may not.
    let mut dev = TestClient::connect_as(&host, ClientKind::Device).await;
    let _ = dev.next_event().await;
    assert_eq!(code(dev.call(Call::RestartToUpdate { confirm: true }).await.outcome), ErrorCode::LocalOnly);

    // Restart: the Terminal stops (record kept) and the Host execs the new binary.
    c.call(Call::RestartToUpdate { confirm: false }).await.result_as::<Done>().unwrap();
    assert!(ctx.live.open_ids().is_empty());
    let entry = ctx.roster.get(&t).unwrap();
    assert_eq!((entry.state, entry.name.as_str(), entry.tab_id.as_deref()), (TerminalState::Stopped, "named", Some("t1")));
    for _ in 0..100 {
        if count.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(count.load(Ordering::SeqCst) >= 1, "the upgrade should exec");
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_terminal_needs_confirm_and_nothing_changes_without_it() {
    let dir = temp("busy");
    let exe = dir.join("jait-host");
    std::fs::write(&exe, "v1").unwrap();
    let host = TestHost::start();
    let ctx = host.host().ctx().clone();
    ctx.roster.upsert(RosterEntry {
        terminal_id: "b".into(),
        name: "b".into(),
        tab_id: None,
        state: TerminalState::Working,
        busy: true,
        input_holder: None,
        ended: None,
        need: None,
        sidebar: None,
        position: 0,
    });
    let mut cfg = Config::new(exe.clone(), Arc::new(|_| Ok(())));
    cfg.settle = Duration::from_millis(50);
    let _up = Upgrader::spawn(ctx.clone(), cfg);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    replace(&exe, "v2 longer");
    until_waiting(&mut c, true).await;

    assert_eq!(code(c.call(Call::RestartToUpdate { confirm: false }).await.outcome), ErrorCode::NeedsConfirm);
    assert_eq!(ctx.roster.get("b").unwrap().state, TerminalState::Working);
    c.call(Call::RestartToUpdate { confirm: true }).await.result_as::<Done>().unwrap();
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}
