//! Seam 1: the long-lived Host connection against jait-host (a real Host on a
//! fixed port so it can go away and come back), with a fake tailnet.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jait_host::admission::WhoIs;
use jait_host::host::Host;
use jait_host::store::DataDir;
use jait_host::tailnet::{TailStatus, Tailscale, WhoIsError};
use jait_host::testing::TestClient;
use jait_proto::control::{Call, ClientKind, Event, Outcome, TailnetState};
use jait_proto::hello::Hello;
use jait_term_ffi::{
    ConnectionState, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore,
    TermListener,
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

#[derive(Default)]
struct Changes(Mutex<Vec<TermChange>>);
impl TermListener for Changes {
    fn on_changes(&self, c: Vec<TermChange>) {
        self.0.lock().unwrap().extend(c);
    }
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("jtf-conn-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn start_host(data: &PathBuf, port: u16) -> Host {
    Host::start_with(DataDir::at(data), Some((Arc::new(Fake), port))).expect("start host")
}

async fn host_port(host: &Host) -> u16 {
    loop {
        if let TailnetState::Ready { port, .. } = host.ctx().tailnet.state() {
            return port;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

struct Rig {
    host: Option<Host>,
    host_dir: PathBuf,
    port: u16,
    core: Arc<TermCore>,
    secrets: Arc<MemorySecrets>,
    changes: Arc<Changes>,
}

/// A Host and a phone already paired with it.
async fn rig(tag: &str) -> Rig {
    let host_dir = dir(&format!("{tag}-host"));
    let host = start_host(&host_dir, 0);
    let port = host_port(&host).await;
    let secrets = Arc::new(MemorySecrets::default());
    let core = TermCore::new(dir(&format!("{tag}-phone")).to_string_lossy().into(), secrets.clone()).unwrap();
    core.use_plain_endpoint_for_tests(port, PHONE);
    let changes = Arc::new(Changes::default());
    core.set_listener(Some(changes.clone()));

    let mut desktop = TestClient::connect(host.socket_path()).await;
    desktop.hello(Hello::new(ClientKind::Desktop)).await;
    let token = host.ctx().pairing.begin().token;
    let target = PairTarget { address: "mac.tail1.ts.net".into(), host_id: Some("mac-1".into()), token, name: "Mac".into() };
    let c = core.clone();
    let pair = tokio::task::spawn_blocking(move || c.pair(target, Arc::new(Quiet)));
    let pairing_id = loop {
        if let Event::Pairing { pairing_id, .. } = desktop.next_event().await {
            break pairing_id;
        }
    };
    let r = desktop.call(Call::ApprovePairing { pairing_id }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)));
    assert!(matches!(pair.await.unwrap().unwrap(), PairProgress::Paired { .. }));
    core.set_backoff_for_tests(Duration::from_millis(40), Duration::from_millis(160), 3);
    Rig { host: Some(host), host_dir, port, core, secrets, changes }
}

impl Rig {
    fn state(&self) -> ConnectionState {
        self.core.host_connections()[0].state.clone()
    }

    async fn wait_for(&self, want: impl Fn(&ConnectionState) -> bool, what: &str) {
        for _ in 0..500 {
            if want(&self.state()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never reached {what}; state is {:?}", self.state());
    }

    async fn stop_host(&mut self) {
        self.host.take().unwrap().shutdown().await;
    }

    fn restart_host(&mut self, data: Option<PathBuf>) {
        if let Some(d) = data {
            self.host_dir = d;
        }
        self.host = Some(start_host(&self.host_dir, self.port));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_brings_every_paired_host_up_and_disconnect_stops_it() {
    let r = rig("up").await;
    assert_eq!(r.state(), ConnectionState::Idle);
    r.core.connect().unwrap();
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected").await;
    let hc = &r.core.host_connections()[0];
    assert!(hc.last_connected.is_some());
    assert_eq!(r.core.hosts()[0].last_connected, hc.last_connected);
    assert!(r.changes.0.lock().unwrap().contains(&TermChange::Connection));
    // connect() twice keeps the one socket.
    r.core.connect().unwrap();
    assert_eq!(r.host.as_ref().unwrap().ctx().device_sessions.count(), 1);

    r.core.disconnect();
    assert_eq!(r.state(), ConnectionState::Idle);
    assert!(r.core.hosts()[0].last_connected.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn host_shutdown_is_reconnecting_then_cant_reach_and_back_to_connected() {
    let mut r = rig("down").await;
    r.core.connect().unwrap();
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected").await;
    r.stop_host().await;
    r.wait_for(|s| *s == ConnectionState::Reconnecting, "Reconnecting").await;
    r.wait_for(|s| *s == ConnectionState::CantReach, "CantReach").await;
    r.restart_host(None);
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected again").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_host_that_rails_says_is_asleep_is_asleep() {
    let mut r = rig("asleep").await;
    r.core.connect().unwrap();
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected").await;
    r.core.note_host_asleep("mac-1".into(), true);
    r.stop_host().await;
    r.wait_for(|s| *s == ConnectionState::Asleep, "Asleep").await;
    r.restart_host(None);
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected again").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_now_skips_the_backoff() {
    let mut r = rig("nudge").await;
    r.core.set_backoff_for_tests(Duration::from_secs(60), Duration::from_secs(60), 3);
    r.core.connect().unwrap();
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected").await;
    r.stop_host().await;
    r.wait_for(|s| *s != ConnectionState::Connected, "down").await;
    // The retry failed and now waits a minute.
    tokio::time::sleep(Duration::from_millis(300)).await;
    r.restart_host(None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_ne!(r.state(), ConnectionState::Connected);
    r.core.reconnect_now();
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected after reconnect_now").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_forgot_this_phone_is_not_paired_and_stops_retrying() {
    let mut r = rig("void").await;
    r.core.connect().unwrap();
    r.wait_for(|s| *s == ConnectionState::Connected, "Connected").await;
    r.stop_host().await;
    // The same Mac address with a fresh device list: the secret is unknown.
    r.restart_host(Some(dir("void-fresh")));
    r.wait_for(|s| *s == ConnectionState::NotPaired, "NotPaired").await;
    assert!(r.core.hosts()[0].not_paired);
    assert!(r.secrets.get("mac-1".into()).unwrap().is_none());
    assert_eq!(r.core.host_connections()[0].state, ConnectionState::NotPaired);
}
