//! C6 seam: the roster grouped by desktop Tab. A desktop client (local socket)
//! sets Tabs and creates Terminals on a real Host; the phone core reads `roster()`.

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
use jait_term_ffi::{
    ConnectionState, HostRosterView, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore, TermState,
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
    let d = std::env::temp_dir().join(format!("jtf-roster-{tag}-{}", std::process::id()));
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

    /// Callbacks are delivered on the dispatcher thread after the view has already changed,
    /// so a count read right after `until` can lag: wait for it to pass `above`.
    async fn changes_above(&self, above: usize, what: &str) -> usize {
        for _ in 0..500 {
            let n = self.roster_changes();
            if n > above {
                return n;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no Roster callback for {what}: still {} (needed > {above})", self.roster_changes());
    }

    fn roster_changes(&self) -> usize {
        self.changes.0.lock().unwrap().iter().filter(|c| **c == TermChange::Roster).count()
    }
}

fn names(v: &HostRosterView) -> Vec<(String, Vec<String>)> {
    v.tabs.iter().map(|t| (t.name.clone(), t.terminals.iter().map(|r| r.name.clone()).collect())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn terminals_are_grouped_by_tab_in_desktop_order() {
    let mut r = rig("group").await;
    r.tabs(&[("t1", "Work"), ("t2", "Home")]).await;
    r.create("t2", "b1").await;
    r.create("t1", "a1").await;
    r.create("t1", "a2").await;
    r.core.connect().unwrap();
    let v = r.until("grouped", |v| v.tabs.iter().map(|t| t.terminals.len()).sum::<usize>() == 3).await;
    assert!(v.has_tabs && v.loaded);
    assert_eq!(names(&v), [("Work".to_string(), vec!["a1".to_string(), "a2".into()]), ("Home".into(), vec!["b1".into()])]);
    assert_eq!(v.tabs[0].tab_id, "t1");
    let row = &v.tabs[0].terminals[0];
    assert_eq!((row.state, row.busy, row.position), (TermState::Stopped, false, 0));
    assert_eq!(v.tabs[0].terminals[1].position, 1);
    assert_eq!(r.core.roster(), vec![v]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_tab_hides_its_terminals_and_they_return_with_it() {
    let mut r = rig("hide").await;
    r.tabs(&[("t1", "Work"), ("t2", "Home")]).await;
    r.create("t1", "a1").await;
    r.create("t2", "b1").await;
    r.core.connect().unwrap();
    r.until("both", |v| v.tabs.len() == 2 && v.tabs[1].terminals.len() == 1).await;

    r.tabs(&[("t1", "Work")]).await;
    let v = r.until("t2 hidden", |v| v.tabs.len() == 1).await;
    assert_eq!(names(&v), [("Work".to_string(), vec!["a1".to_string()])]);

    r.tabs(&[("t1", "Work"), ("t2", "Home again")]).await;
    let v = r.until("t2 back", |v| v.tabs.len() == 2).await;
    assert_eq!(names(&v)[1], ("Home again".to_string(), vec!["b1".to_string()]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_never_had_tabs_is_flagged() {
    let r = rig("notabs").await;
    r.core.connect().unwrap();
    let v = r.until("loaded", |v| v.loaded).await;
    assert!(!v.has_tabs);
    assert!(v.tabs.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn live_changes_fire_the_callback_and_update_the_view() {
    let mut r = rig("live").await;
    r.tabs(&[("t1", "Work")]).await;
    r.core.connect().unwrap();
    r.until("tabs", |v| v.has_tabs && v.tabs.len() == 1).await;
    let before = r.changes_above(0, "the first roster").await;

    let id = r.create("t1", "a1").await;
    r.until("created", |v| v.tabs[0].terminals.len() == 1).await;
    r.changes_above(before, "the created terminal").await;

    let r2 = r.desktop.call(Call::Rename { terminal_id: id.clone(), name: "renamed".into() }).await;
    assert!(matches!(r2.outcome, Outcome::Ok(_)));
    r.until("renamed", |v| v.tabs[0].terminals.first().map(|t| t.name.as_str()) == Some("renamed")).await;

    let r3 = r.desktop.call(Call::Close { terminal_id: id, confirm: true }).await;
    assert!(matches!(r3.outcome, Outcome::Ok(_)));
    r.until("closed", |v| v.tabs[0].terminals.is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_roster_survives_a_reconnect_and_forgets_an_unpaired_host() {
    let mut r = rig("recon").await;
    r.tabs(&[("t1", "Work")]).await;
    r.create("t1", "a1").await;
    r.core.connect().unwrap();
    r.until("one", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 1).await;
    // The last roster stays up while the Host is away.
    r.core.reconnect_now();
    let v = r.core.host_roster("mac-1".into());
    assert!(v.loaded);
    r.until("still one", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 1).await;

    let c = r.core.clone();
    tokio::task::spawn_blocking(move || c.unpair("mac-1".into())).await.unwrap().unwrap();
    let v = r.core.host_roster("mac-1".into());
    assert!(!v.loaded && v.tabs.is_empty());
}
