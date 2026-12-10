use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
use std::sync::Arc;

use jait_host::sleep::Assertions;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{AttachResult, Call, ClientKind, CreateResult, StopAllResult};

/// Counts assertions currently held; never touches the OS.
struct Fake(Arc<AtomicI32>);
impl Assertions for Fake {
    fn take(&self) -> Option<u32> {
        self.0.fetch_add(1, SeqCst);
        Some(1)
    }
    fn release(&self, _id: u32) {
        self.0.fetch_sub(1, SeqCst);
    }
}

async fn make(c: &mut TestClient) -> String {
    c.call(Call::Create { tab_id: "t1".into(), name: "x".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id
}

#[tokio::test(flavor = "multi_thread")]
async fn held_while_any_terminal_is_open_and_released_by_stop_all() {
    let host = TestHost::start();
    let ctx = host.host().ctx();
    {
        let db = ctx.db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    let held = Arc::new(AtomicI32::new(0));
    ctx.sleep.set_backend(Box::new(Fake(held.clone())));
    ctx.live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 60".into()])));
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await;
    let (a, b) = (make(&mut c).await, make(&mut c).await);
    assert_eq!(held.load(SeqCst), 0, "records alone hold nothing");

    c.call(Call::Attach { terminal_id: a.clone() }).await.result_as::<AttachResult>().unwrap();
    assert_eq!(held.load(SeqCst), 1);
    c.call(Call::Attach { terminal_id: b.clone() }).await.result_as::<AttachResult>().unwrap();
    assert_eq!(held.load(SeqCst), 1, "one assertion however many are open");

    assert!(ctx.stop_terminal(&a).await);
    assert_eq!(held.load(SeqCst), 1, "one still open");

    c.call(Call::StopAll).await.result_as::<StopAllResult>().unwrap();
    assert_eq!(held.load(SeqCst), 0);
    assert!(!ctx.sleep.is_held());
    host.shutdown().await;
}
