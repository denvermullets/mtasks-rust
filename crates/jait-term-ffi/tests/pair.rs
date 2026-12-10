//! Seam 1: TermCore pairing as a Paired device against jait-host's in-process
//! TestHost, with a fake tailnet backend (never the real Tailscale).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jait_host::admission::WhoIs;
use jait_host::store::devices;
use jait_host::tailnet::{TailStatus, Tailscale, WhoIsError};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, Event, Outcome, TailnetState};
use jait_term_ffi::{
    PairListener, PairProgress, PairTarget, RefuseKind, SecretStore, SecretStoreError, TermChange, TermCore,
    TermError, TermListener,
};

const PHONE: &str = "100.64.0.7";
const MAC: &str = "me@example.com";

#[derive(Default)]
struct MemorySecrets(Mutex<HashMap<String, Vec<u8>>>);
impl SecretStore for MemorySecrets {
    fn get(&self, h: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(&h).cloned())
    }
    fn put(&self, h: String, s: Vec<u8>) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(h, s);
        Ok(())
    }
    fn delete(&self, h: String) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(&h);
        Ok(())
    }
}

struct Fake;
impl Tailscale for Fake {
    fn status(&self) -> Option<TailStatus> {
        Some(TailStatus { address: "mac.tail1.ts.net".into(), login: Some(MAC.into()) })
    }
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        if ip == PHONE.parse::<IpAddr>().unwrap() {
            Ok(WhoIs {
                login: MAC.into(),
                stable_id: "nPHONE".into(),
                tagged: false,
                shared_in: false,
                node_name: "Denver's Pixel".into(),
            })
        } else {
            Err(WhoIsError::NotFound)
        }
    }
    fn serve(&self, _: u16) -> Result<(), String> {
        Ok(())
    }
    fn unserve(&self, _: u16) {}
}

#[derive(Default)]
struct Progress(Mutex<Vec<PairProgress>>);
impl PairListener for Progress {
    fn on_progress(&self, p: PairProgress) {
        self.0.lock().unwrap().push(p);
    }
}
impl Progress {
    fn seen(&self) -> Vec<PairProgress> {
        self.0.lock().unwrap().clone()
    }
    async fn wait_for_pending(&self) {
        for _ in 0..500 {
            if self.seen().iter().any(|p| matches!(p, PairProgress::Pending { .. })) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never pending: {:?}", self.seen());
    }
}

struct Changes(Mutex<Vec<TermChange>>);
impl TermListener for Changes {
    fn on_changes(&self, c: Vec<TermChange>) {
        self.0.lock().unwrap().extend(c);
    }
}

struct Rig {
    host: TestHost,
    port: u16,
    desktop: TestClient,
    core: Arc<TermCore>,
    secrets: Arc<MemorySecrets>,
    dir: std::path::PathBuf,
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("jtf-pair-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

async fn rig(tag: &str) -> Rig {
    let host = TestHost::start_with(Some(Arc::new(Fake)));
    let port = loop {
        if let TailnetState::Ready { port, .. } = host.host().ctx().tailnet.state() {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let secrets = Arc::new(MemorySecrets::default());
    let dir = temp_dir(tag);
    let core = TermCore::new(dir.to_string_lossy().into(), secrets.clone()).unwrap();
    core.use_plain_endpoint_for_tests(port, PHONE);
    Rig { host, port, desktop, core, secrets, dir }
}

impl Rig {
    fn target(&self, token: &str) -> PairTarget {
        PairTarget {
            address: "mac.tail1.ts.net".into(),
            host_id: Some("host-from-qr".into()),
            token: token.into(),
            name: "Studio Mac".into(),
        }
    }

    fn start_pair(&self, token: &str) -> (Arc<Progress>, tokio::task::JoinHandle<Result<PairProgress, TermError>>) {
        let progress = Arc::new(Progress::default());
        let (core, target, p) = (self.core.clone(), self.target(token), progress.clone());
        (progress, tokio::task::spawn_blocking(move || core.pair(target, p)))
    }

    async fn pairing_id(&mut self) -> String {
        loop {
            if let Event::Pairing { pairing_id, .. } = self.desktop.next_event().await {
                return pairing_id;
            }
        }
    }

    async fn approve(&mut self) {
        let pairing_id = self.pairing_id().await;
        let r = self.desktop.call(Call::ApprovePairing { pairing_id }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn approve_pairs_stores_the_secret_and_the_host() {
    let mut r = rig("approve").await;
    let changes = Arc::new(Changes(Mutex::new(vec![])));
    r.core.set_listener(Some(changes.clone()));
    let token = r.host.host().ctx().pairing.begin().token;
    let (progress, join) = r.start_pair(&token);
    progress.wait_for_pending().await;
    r.approve().await;

    let end = join.await.unwrap().unwrap();
    let PairProgress::Paired { host } = &end else { panic!("{end:?}") };
    assert_eq!(host.name, "Studio Mac");
    assert_eq!(host.tailnet_name, "mac.tail1.ts.net");
    assert!(host.paired_at > 0);
    // The Host sent no host_id (not registered), so the QR's is kept.
    assert_eq!(host.host_id, "host-from-qr");
    let seen = progress.seen();
    assert_eq!(seen[0], PairProgress::Connecting);
    assert_eq!(seen[1], PairProgress::Pending { host_name: "Studio Mac".into() });
    assert_eq!(seen[2], end);

    let secret = r.secrets.get("host-from-qr".into()).unwrap().unwrap();
    assert_eq!(secret.len(), 64);
    assert_eq!(r.core.hosts(), vec![host.clone()]);
    // It survives a reopen, and the Host stored only the hash of that secret.
    let reopened = TermCore::new(r.dir.to_string_lossy().into(), r.secrets.clone()).unwrap();
    assert_eq!(reopened.hosts(), vec![host.clone()]);
    let rows = devices::list(&r.host.host().ctx().db.lock().unwrap()).unwrap();
    assert!(rows[0].secret_matches(std::str::from_utf8(&secret).unwrap()));
    for _ in 0..200 {
        if changes.0.lock().unwrap().contains(&TermChange::Hosts) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(changes.0.lock().unwrap().contains(&TermChange::Hosts));
}

#[tokio::test(flavor = "multi_thread")]
async fn deny_is_refused_and_stores_nothing() {
    let mut r = rig("deny").await;
    let token = r.host.host().ctx().pairing.begin().token;
    let (progress, join) = r.start_pair(&token);
    progress.wait_for_pending().await;
    let pairing_id = r.pairing_id().await;
    r.desktop.call(Call::DenyPairing { pairing_id }).await;

    let end = join.await.unwrap().unwrap();
    let PairProgress::Refused { code, reason } = end else { panic!("{end:?}") };
    assert_eq!(code, RefuseKind::Denied);
    assert!(!reason.is_empty());
    assert!(r.core.hosts().is_empty());
    assert!(r.secrets.0.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_timeout_is_refused() {
    let r = rig("timeout").await;
    r.host.host().ctx().pairing.set_approval_timeout(Duration::from_millis(200));
    let token = r.host.host().ctx().pairing.begin().token;
    let (_, join) = r.start_pair(&token);
    let PairProgress::Refused { code, .. } = join.await.unwrap().unwrap() else { panic!("refused") };
    assert_eq!(code, RefuseKind::ApprovalTimedOut);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_voided_or_unknown_or_used_code_is_code_expired() {
    let r = rig("expired").await;
    let token = r.host.host().ctx().pairing.begin().token;
    r.host.host().ctx().pairing.void();
    let (_, join) = r.start_pair(&token);
    assert_eq!(join.await.unwrap().unwrap(), PairProgress::CodeExpired);
    let (_, join) = r.start_pair("not-a-token");
    assert_eq!(join.await.unwrap().unwrap(), PairProgress::CodeExpired);
    assert!(r.core.hosts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_listening_is_cant_reach() {
    let r = rig("unreachable").await;
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    r.core.use_plain_endpoint_for_tests(free, PHONE);
    let (progress, join) = r.start_pair("whatever");
    assert!(matches!(join.await.unwrap().unwrap(), PairProgress::CantReach { .. }));
    assert_eq!(progress.seen()[0], PairProgress::Connecting);
    assert!(r.core.hosts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_never_answers_is_cant_reach_after_the_timeout() {
    let r = rig("silent").await;
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    // Accepts the TCP connection and never speaks.
    tokio::spawn(async move {
        let mut held = vec![];
        while let Ok(c) = silent.accept().await {
            held.push(c);
        }
    });
    r.core.use_plain_endpoint_for_tests(port, PHONE);
    r.core.set_connect_timeout_for_tests(Duration::from_millis(300));
    let (_, join) = r.start_pair("whatever");
    let PairProgress::CantReach { detail } = join.await.unwrap().unwrap() else { panic!("cant reach") };
    assert!(detail.contains("timed out"), "{detail}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_while_pending_stores_nothing_and_drops_the_connection() {
    let mut r = rig("cancel").await;
    let token = r.host.host().ctx().pairing.begin().token;
    let (progress, join) = r.start_pair(&token);
    progress.wait_for_pending().await;
    let pairing_id = r.pairing_id().await;
    r.core.cancel_pairing();
    assert_eq!(join.await.unwrap().unwrap(), PairProgress::Cancelled);
    // The Host sees the device leave and forgets the pairing.
    loop {
        if let Event::PairingEnded { pairing_id: p } = r.desktop.next_event().await {
            assert_eq!(p, pairing_id);
            break;
        }
    }
    assert!(r.core.hosts().is_empty());
    assert!(r.secrets.0.lock().unwrap().is_empty());
    // Cancelling with nothing running is harmless, and a new pairing may start.
    r.core.cancel_pairing();
    let _ = r.port;
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_again_replaces_the_entry_and_the_secret() {
    let mut r = rig("repair").await;
    let mut secrets = vec![];
    for _ in 0..2 {
        let token = r.host.host().ctx().pairing.begin().token;
        let (progress, join) = r.start_pair(&token);
        progress.wait_for_pending().await;
        r.approve().await;
        assert!(matches!(join.await.unwrap().unwrap(), PairProgress::Paired { .. }));
        secrets.push(r.secrets.get("host-from-qr".into()).unwrap().unwrap());
    }
    assert_eq!(r.core.hosts().len(), 1);
    assert_ne!(secrets[0], secrets[1]);
}
