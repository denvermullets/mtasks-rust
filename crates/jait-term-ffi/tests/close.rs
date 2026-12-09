//! C17 seam: close a Terminal from the phone against a real Host.

#![allow(dead_code)] // rig shared in shape with tests/connection.rs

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
use jait_proto::control::{Call, ClientKind, CreateResult, Event, Outcome, TabInfo, TailnetState};
use jait_proto::hello::Hello;
use jait_term_ffi::{CloseOutcome, TermError, 
    ConnectionState, HostRosterView, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore,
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
    let d = std::env::temp_dir().join(format!("jtf-close-{tag}-{}", std::process::id()));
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
    desktop: TestClient,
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
    Rig { desktop, host: Some(host), host_dir, port, core, secrets, changes }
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


impl Rig {
    async fn tabs(&mut self, ids: &[(&str, &str)]) {
        let tabs = ids.iter().map(|(id, name)| TabInfo { id: (*id).into(), name: (*name).into(), team: None, project: None, cwd: None }).collect();
        let r = self.desktop.call(Call::SetTabs { tabs }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    }

    async fn create(&mut self, tab: &str, name: &str) -> String {
        let r = self
            .desktop
            .call(Call::Create { tab_id: tab.into(), name: name.into(), cwd: None, team_id: None, project_id: None })
            .await;
        r.result_as::<CreateResult>().expect("create").terminal_id
    }

    async fn until(&self, what: &str, ok: impl Fn(&HostRosterView) -> bool) -> HostRosterView {
        for _ in 0..500 {
            let v = self.core.host_roster("mac-1".into());
            if ok(&v) {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never saw {what}: {:?}", self.core.host_roster("mac-1".into()));
    }

    fn roster_changes(&self) -> usize {
        self.changes.0.lock().unwrap().iter().filter(|c| **c == TermChange::Roster).count()
    }
}

impl Rig {
    /// A Terminal the Host thinks is running a program.
    fn make_busy(&self, id: &str) {
        self.host.as_ref().unwrap().ctx().roster.update(id, |e| {
            e.busy = true;
            e.state = jait_proto::control::TerminalState::Working;
            e.sidebar = Some(jait_proto::control::SidebarInfo { program: "vim".into(), ..Default::default() });
        });
    }

    async fn close(&self, id: &str, confirmed: bool) -> Result<CloseOutcome, TermError> {
        let c = self.core.clone();
        let id = id.to_string();
        tokio::task::spawn_blocking(move || c.close("mac-1".into(), id, confirmed)).await.unwrap()
    }
}

async fn two_terminals(tag: &str) -> (Rig, String, String) {
    let mut r = rig(tag).await;
    r.tabs(&[("t1", "Work")]).await;
    let a = r.create("t1", "a").await;
    let b = r.create("t1", "b").await;
    r.core.connect().unwrap();
    r.until("two", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 2).await;
    (r, a, b)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_terminal_closes_and_leaves_every_roster() {
    let (r, a, b) = two_terminals("idle").await;
    assert_eq!(r.close(&a, false).await.unwrap(), CloseOutcome::Closed);
    let v = r.until("a gone", |v| v.tabs[0].terminals.len() == 1).await;
    assert_eq!(v.tabs[0].terminals[0].terminal_id, b);
    // The desktop's own roster agrees.
    let list = r.host.as_ref().unwrap().ctx().roster.get(&a);
    assert!(list.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_terminal_needs_confirmation_then_closes() {
    let (r, a, _b) = two_terminals("busy").await;
    r.make_busy(&a);
    r.until("busy shown", |v| v.tabs[0].terminals.iter().any(|t| t.terminal_id == a && t.busy)).await;

    let first = r.close(&a, false).await.unwrap();
    assert_eq!(first, CloseOutcome::NeedsConfirm { program: Some("vim".into()) });
    // Nothing changed.
    assert_eq!(r.core.host_roster("mac-1".into()).tabs[0].terminals.len(), 2);

    assert_eq!(r.close(&a, true).await.unwrap(), CloseOutcome::Closed);
    r.until("a gone", |v| v.tabs[0].terminals.len() == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_without_a_connection_says_not_connected() {
    let r = rig("offline").await;
    assert!(matches!(r.close("x", false).await, Err(TermError::NotConnected)));
}
