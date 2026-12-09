//! C16 seam: rename a Terminal from the phone against a real Host; a desktop
//! client sees it too.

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
use jait_proto::control::{Call, ClientKind, CreateResult, Event, Outcome, RosterResult, TabInfo, TailnetState};
use jait_proto::hello::Hello;
use jait_term_ffi::{
    ConnectionState, HostRosterView, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore, TermError,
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
    let d = std::env::temp_dir().join(format!("jtf-rename-{tag}-{}", std::process::id()));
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

fn names(v: &HostRosterView) -> Vec<(String, Vec<String>)> {
    v.tabs.iter().map(|t| (t.name.clone(), t.terminals.iter().map(|r| r.name.clone()).collect())).collect()
}


#[tokio::test(flavor = "multi_thread")]
async fn rename_reaches_the_phone_roster_and_the_desktop() {
    let mut r = rig("ok").await;
    r.tabs(&[("t1", "Work")]).await;
    let id = r.create("t1", "a1").await;
    r.core.connect().unwrap();
    r.until("row", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 1).await;

    let (c, t) = (r.core.clone(), id.clone());
    tokio::task::spawn_blocking(move || c.rename("mac-1".into(), t, "  build  ".into())).await.unwrap().unwrap();
    r.until("renamed", |v| v.tabs[0].terminals[0].name == "build").await;

    let list = r.desktop.call(Call::List).await;
    let roster = list.result_as::<RosterResult>().expect("roster");
    assert_eq!(roster.terminals.iter().find(|e| e.terminal_id == id).unwrap().name, "build");
}

#[tokio::test(flavor = "multi_thread")]
async fn blank_names_are_refused_before_the_host_is_called() {
    let mut r = rig("blank").await;
    r.tabs(&[("t1", "Work")]).await;
    let id = r.create("t1", "a1").await;
    // Not connected on purpose: an empty name is refused first.
    for name in ["", "   ", "\t\n"] {
        let (c, t) = (r.core.clone(), id.clone());
        let n = name.to_string();
        let e = tokio::task::spawn_blocking(move || c.rename("mac-1".into(), t, n)).await.unwrap();
        assert!(matches!(e, Err(TermError::EmptyName)), "{e:?}");
    }
    r.core.connect().unwrap();
    r.until("row", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 1).await;
    let c = r.core.clone();
    let e = tokio::task::spawn_blocking(move || c.rename("mac-1".into(), id, "  ".into())).await.unwrap();
    assert!(matches!(e, Err(TermError::EmptyName)));
    assert_eq!(r.core.host_roster("mac-1".into()).tabs[0].terminals[0].name, "a1");
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_without_a_connection_or_for_an_unknown_terminal_fails() {
    let mut r = rig("fail").await;
    let c = r.core.clone();
    let e = tokio::task::spawn_blocking(move || c.rename("mac-1".into(), "x".into(), "n".into())).await.unwrap();
    assert!(matches!(e, Err(TermError::NotConnected)), "{e:?}");

    r.tabs(&[("t1", "Work")]).await;
    r.core.connect().unwrap();
    r.until("tabs", |v| v.has_tabs).await;
    let c = r.core.clone();
    let e = tokio::task::spawn_blocking(move || c.rename("mac-1".into(), "nope".into(), "n".into())).await.unwrap();
    assert!(matches!(e, Err(TermError::HostRefused(_))), "{e:?}");
}
