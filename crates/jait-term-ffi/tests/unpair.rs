//! Seam 1: unpair, unpair-all and voiding refusals against jait-host's
//! in-process TestHost with a fake tailnet (never the real Tailscale).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jait_host::admission::WhoIs;
use jait_host::store::devices;
use jait_host::tailnet::{TailStatus, Tailscale, WhoIsError};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, Event, Outcome, TailnetState};
use jait_term_ffi::{
    HostCheck, PairListener, PairProgress, PairTarget, RefuseKind, SecretStore, SecretStoreError, TermChange, TermCore,
    TermListener,
};

const PHONE: &str = "100.64.0.7";

#[derive(Default)]
struct MemorySecrets {
    map: Mutex<HashMap<String, Vec<u8>>>,
    unreadable: AtomicBool,
}
impl SecretStore for MemorySecrets {
    fn get(&self, h: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        if self.unreadable.load(Ordering::SeqCst) {
            return Err(SecretStoreError::Failed("Keystore key gone".into()));
        }
        Ok(self.map.lock().unwrap().get(&h).cloned())
    }
    fn put(&self, h: String, s: Vec<u8>) -> Result<(), SecretStoreError> {
        self.map.lock().unwrap().insert(h, s);
        Ok(())
    }
    fn delete(&self, h: String) -> Result<(), SecretStoreError> {
        self.map.lock().unwrap().remove(&h);
        Ok(())
    }
}
impl MemorySecrets {
    fn has(&self, h: &str) -> bool {
        self.map.lock().unwrap().contains_key(h)
    }
}

/// The fake tailnet: the Mac's login and the phone's node can be changed.
struct Fake {
    login: Mutex<String>,
    stable_id: Mutex<String>,
    shared_in: AtomicBool,
}
impl Tailscale for Fake {
    fn status(&self) -> Option<TailStatus> {
        Some(TailStatus { address: "mac.tail1.ts.net".into(), login: Some(self.login.lock().unwrap().clone()) })
    }
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        if ip == PHONE.parse::<IpAddr>().unwrap() {
            Ok(WhoIs {
                login: self.login.lock().unwrap().clone(),
                stable_id: self.stable_id.lock().unwrap().clone(),
                tagged: false,
                shared_in: self.shared_in.load(Ordering::SeqCst),
                node_name: "Pixel".into(),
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

struct Quiet;
impl PairListener for Quiet {
    fn on_progress(&self, _: PairProgress) {}
}

struct Changes(Mutex<Vec<TermChange>>);
impl TermListener for Changes {
    fn on_changes(&self, c: Vec<TermChange>) {
        self.0.lock().unwrap().extend(c);
    }
}

struct Mac {
    host: TestHost,
    fake: Arc<Fake>,
    port: u16,
    desktop: TestClient,
}

async fn mac() -> Mac {
    let fake = Arc::new(Fake { login: Mutex::new("me@example.com".into()), stable_id: Mutex::new("nPHONE".into()), shared_in: AtomicBool::new(false) });
    let host = TestHost::start_with(Some(fake.clone()));
    let port = loop {
        if let TailnetState::Ready { port, .. } = host.host().ctx().tailnet.state() {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    Mac { host, fake, port, desktop }
}

impl Mac {
    fn devices(&self) -> usize {
        devices::list(&self.host.host().ctx().db.lock().unwrap()).unwrap().len()
    }

    /// Pair `core` with this Mac under `host_id`.
    async fn pair(&mut self, core: &Arc<TermCore>, host_id: &str) {
        self.pair_at(core, host_id, "mac.tail1.ts.net").await
    }

    async fn pair_at(&mut self, core: &Arc<TermCore>, host_id: &str, address: &str) {
        core.use_plain_endpoint_for_tests(self.port, PHONE);
        let token = self.host.host().ctx().pairing.begin().token;
        let target = PairTarget {
            address: address.into(),
            host_id: Some(host_id.into()),
            token,
            name: format!("Mac {host_id}"),
        };
        let c = core.clone();
        let join = tokio::task::spawn_blocking(move || c.pair(target, Arc::new(Quiet)));
        let pairing_id = loop {
            if let Event::Pairing { pairing_id, .. } = self.desktop.next_event().await {
                break pairing_id;
            }
        };
        let r = self.desktop.call(Call::ApprovePairing { pairing_id }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)));
        assert!(matches!(join.await.unwrap().unwrap(), PairProgress::Paired { .. }));
    }
}

fn core(tag: &str) -> (Arc<TermCore>, Arc<MemorySecrets>) {
    let d = std::env::temp_dir().join(format!("jtf-unpair-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let secrets = Arc::new(MemorySecrets::default());
    (TermCore::new(d.to_string_lossy().into(), secrets.clone()).unwrap(), secrets)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn unpair_tells_a_reachable_host_then_forgets_it() {
    let mut m = mac().await;
    let (core, secrets) = core("reach");
    m.pair(&core, "h1").await;
    assert_eq!(m.devices(), 1);
    let changes = Arc::new(Changes(Mutex::new(vec![])));
    core.set_listener(Some(changes.clone()));

    let c = core.clone();
    assert!(blocking(move || c.unpair("h1".into())).await.unwrap());
    assert_eq!(m.devices(), 0, "the Host dropped this phone's row");
    assert!(core.hosts().is_empty());
    assert!(!secrets.has("h1"));
    for _ in 0..200 {
        if changes.0.lock().unwrap().contains(&TermChange::Hosts) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no Hosts change");
}

#[tokio::test(flavor = "multi_thread")]
async fn unpair_of_an_unreachable_host_still_forgets_it() {
    let mut m = mac().await;
    let (core, secrets) = core("unreach");
    m.pair(&core, "h1").await;
    core.use_plain_endpoint_for_tests(free_port(), PHONE);

    let c = core.clone();
    assert!(!blocking(move || c.unpair("h1".into())).await.unwrap());
    assert!(core.hosts().is_empty());
    assert!(!secrets.has("h1"));
    assert_eq!(m.devices(), 1, "the Host was never told");
}

#[tokio::test(flavor = "multi_thread")]
async fn unpair_of_an_unknown_host_is_false() {
    let (core, _) = core("unknown");
    let c = core.clone();
    assert!(!blocking(move || c.unpair("nope".into())).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn unpair_all_reports_the_macs_it_could_not_tell() {
    let mut a = mac().await;
    let mut b = mac().await;
    let (core, secrets) = core("all");
    a.pair(&core, "a").await;
    b.pair_at(&core, "b", "mac-b.tail1.ts.net").await;
    // Only Mac A is dialed (the test endpoint is single), and B's secret is not
    // one A knows, so B counts as not reachable.
    core.use_plain_endpoint_for_tests(a.port, PHONE);
    let c = core.clone();
    let report = blocking(move || c.unpair_all()).await.unwrap();
    assert_eq!(report.told.iter().map(|h| h.host_id.as_str()).collect::<Vec<_>>(), vec!["a"]);
    assert_eq!(report.not_told.iter().map(|h| h.host_id.as_str()).collect::<Vec<_>>(), vec!["b"]);
    assert!(core.hosts().is_empty());
    assert!(!secrets.has("a") && !secrets.has("b"));
    assert_eq!(a.devices(), 0);
}

async fn expect_voided(core: &Arc<TermCore>, secrets: &MemorySecrets, mac: &Mac) {
    let c = core.clone();
    assert_eq!(blocking(move || c.check_host("h1".into())).await.unwrap(), HostCheck::NotPaired);
    let hosts = core.hosts();
    assert_eq!(hosts.len(), 1, "the entry stays so the app can offer Pair again");
    assert!(hosts[0].not_paired);
    assert!(!secrets.has("h1"));
    // Reopening keeps the mark.
    let reopened = TermCore::new(core.data_dir().to_string_lossy().into(), Arc::new(MemorySecrets::default())).unwrap();
    assert!(reopened.hosts()[0].not_paired);
    let _ = mac;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_healthy_pairing_is_reachable() {
    let mut m = mac().await;
    let (core, secrets) = core("ok");
    m.pair(&core, "h1").await;
    let c = core.clone();
    assert_eq!(blocking(move || c.check_host("h1".into())).await.unwrap(), HostCheck::Reachable);
    assert!(!core.hosts()[0].not_paired);
    assert!(secrets.has("h1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_secret_voids_the_pairing() {
    let mut m = mac().await;
    let (core, secrets) = core("unknown-secret");
    m.pair(&core, "h1").await;
    let id = devices::list(&m.host.host().ctx().db.lock().unwrap()).unwrap()[0].id.clone();
    let r = m.desktop.call(Call::RemoveDevice { device_id: id }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)));
    expect_voided(&core, &secrets, &m).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_void_when_the_macs_account_changed() {
    let mut m = mac().await;
    let (core, secrets) = core("void");
    m.pair(&core, "h1").await;
    *m.fake.login.lock().unwrap() = "other@example.com".into();
    expect_voided(&core, &secrets, &m).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_node_voids_the_pairing() {
    let mut m = mac().await;
    let (core, secrets) = core("node");
    m.pair(&core, "h1").await;
    *m.fake.stable_id.lock().unwrap() = "nOTHER".into();
    expect_voided(&core, &secrets, &m).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn other_refusals_leave_the_pairing_alone() {
    let mut m = mac().await;
    let (core, secrets) = core("other");
    m.pair(&core, "h1").await;
    // The phone's node is now shared in from another tailnet: refused, but not a voiding code.
    m.fake.shared_in.store(true, Ordering::SeqCst);
    let c = core.clone();
    let check = blocking(move || c.check_host("h1".into())).await.unwrap();
    let HostCheck::Refused { code, .. } = check else { panic!("{check:?}") };
    assert_eq!(code, RefuseKind::SharedIn);
    assert!(!core.hosts()[0].not_paired);
    assert!(secrets.has("h1"));
    // And a Host that cannot be reached changes nothing either.
    core.use_plain_endpoint_for_tests(free_port(), PHONE);
    let c = core.clone();
    assert!(matches!(blocking(move || c.check_host("h1".into())).await.unwrap(), HostCheck::CantReach { .. }));
    assert!(!core.hosts()[0].not_paired);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_secret_marks_the_host_not_paired() {
    let mut m = mac().await;
    let (core, secrets) = core("unreadable");
    m.pair(&core, "h1").await;
    secrets.unreadable.store(true, Ordering::SeqCst);
    expect_voided(&core, &secrets, &m).await;
    // Unpairing it afterwards just removes the entry, telling nobody.
    let c = core.clone();
    assert!(!blocking(move || c.unpair("h1".into())).await.unwrap());
    assert!(core.hosts().is_empty());
}

/// K9: pairing records the name the Host gave this phone, before any connect;
/// unpair and unpair-all forget it.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_records_the_name_the_host_gave_and_unpair_forgets_it() {
    let mut m = mac().await;
    let (core, _) = core("k9name");
    m.pair(&core, "h1").await;
    assert_eq!(core.own_name_for_tests("h1".into()).as_deref(), Some("Pixel"), "known without a connect");
    let c = core.clone();
    blocking(move || c.unpair("h1".into())).await.unwrap();
    assert_eq!(core.own_name_for_tests("h1".into()), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn unpair_all_forgets_every_hosts_name() {
    let mut a = mac().await;
    let (core, _) = core("k9all");
    a.pair(&core, "a").await;
    assert_eq!(core.own_name_for_tests("a".into()).as_deref(), Some("Pixel"));
    let c = core.clone();
    blocking(move || c.unpair_all()).await.unwrap();
    assert_eq!(core.own_name_for_tests("a".into()), None);
}
