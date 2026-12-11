//! C15 seam: start a Terminal in a desktop Tab from the phone core. A real Host,
//! a desktop client (local socket) that sets Tabs, and a paired phone core.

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
    let d = std::env::temp_dir().join(format!("jtf-create-{tag}-{}", std::process::id()));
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

impl Rig {
    async fn tab_with(&mut self, id: &str, name: &str, cwd: Option<&str>) {
        let tabs = vec![TabInfo { id: id.into(), name: name.into(), team: None, project: None, cwd: cwd.map(Into::into) }];
        let r = self.desktop.call(Call::SetTabs { tabs }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    }

    /// The folder the Host recorded for a Terminal.
    fn host_cwd(&self, terminal_id: &str) -> Option<String> {
        let db = self.host.as_ref().unwrap().ctx().db.lock().unwrap();
        jait_host::store::terminals::get(&db, terminal_id).unwrap().expect("record").cwd
    }

    /// Create from the phone (blocking call, off the runtime).
    async fn phone_create(&self, tab: &str, name: &str) -> Result<String, TermError> {
        let c = self.core.clone();
        let (tab, name) = (tab.to_string(), name.to_string());
        tokio::task::spawn_blocking(move || c.create_terminal("mac-1".into(), tab, name)).await.unwrap()
    }

    async fn connected(&self) {
        self.core.connect().unwrap();
        self.wait_for(|s| *s == ConnectionState::Connected, "Connected").await;
    }

    async fn until_tabs(&self, what: &str, ok: impl Fn(&HostRosterView) -> bool) -> HostRosterView {
        for _ in 0..500 {
            let v = self.core.host_roster("mac-1".into());
            if ok(&v) {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never saw {what}: {:?}", self.core.host_roster("mac-1".into()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_starts_in_the_tabs_folder_and_shows_under_the_tab() {
    let mut r = rig("cwd").await;
    r.tab_with("t1", "Work", Some("/tmp/work")).await;
    r.connected().await;
    r.until_tabs("tab", |v| v.tabs.len() == 1).await;
    let id = r.phone_create("t1", "from phone").await.unwrap();
    assert_eq!(r.host_cwd(&id).as_deref(), Some("/tmp/work"));
    let v = r.until_tabs("row", |v| v.tabs[0].terminals.len() == 1).await;
    assert_eq!(v.tabs[0].terminals[0].terminal_id, id);
    assert_eq!(v.tabs[0].terminals[0].name, "from phone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tab_without_a_folder_still_creates() {
    let mut r = rig("nocwd").await;
    r.tab_with("t1", "Work", None).await;
    r.connected().await;
    let id = r.phone_create("t1", "x").await.unwrap();
    assert_eq!(r.host_cwd(&id), None);
    r.until_tabs("row", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_works_with_the_desktop_disconnected() {
    let mut r = rig("closed").await;
    r.tab_with("t1", "Work", Some("/tmp/work")).await;
    let desktop = std::mem::replace(&mut r.desktop, TestClient::connect(r.host.as_ref().unwrap().socket_path()).await);
    drop(desktop);
    r.connected().await;
    r.until_tabs("tab", |v| v.tabs.len() == 1).await;
    let id = r.phone_create("t1", "while closed").await.unwrap();
    assert_eq!(r.host_cwd(&id).as_deref(), Some("/tmp/work"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_tabs_refuses_and_invents_none() {
    let r = rig("notabs").await;
    r.connected().await;
    let v = r.until_tabs("loaded", |v| v.loaded).await;
    assert!(!v.has_tabs);
    assert!(matches!(r.phone_create("t1", "x").await, Err(TermError::NoSuchTab)));
    assert!(r.core.host_roster("mac-1".into()).tabs.is_empty());
    let db = r.host.as_ref().unwrap().ctx().db.lock().unwrap();
    assert!(jait_host::store::terminals::list(&db).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_tab_is_refused_and_no_connection_is_not_connected() {
    let mut r = rig("unknown").await;
    r.tab_with("t1", "Work", None).await;
    assert!(matches!(r.phone_create("t1", "x").await, Err(TermError::NotConnected)));
    r.connected().await;
    assert!(matches!(r.phone_create("nope", "x").await, Err(TermError::NoSuchTab)));
}

impl Rig {
    /// Ask for a new Tab from the phone (blocking call, off the runtime).
    fn phone_open_tab(&self, team: &str, project: Option<i64>) -> tokio::task::JoinHandle<Result<String, TermError>> {
        let c = self.core.clone();
        let team = team.to_string();
        tokio::task::spawn_blocking(move || c.open_tab("mac-1".into(), team, project))
    }

    /// The desktop's next OpenTab request: (request id, team key, project).
    async fn desktop_asked(&mut self) -> (String, String, Option<i64>) {
        loop {
            if let Event::OpenTab { request_id, team_key, project_remote_id } = self.desktop.next_event().await {
                return (request_id, team_key, project_remote_id);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_tab_opened_from_the_phone_takes_a_terminal_in_its_folder() {
    let mut r = rig("opentab").await;
    r.connected().await;
    let asked = r.phone_open_tab("JRAN", Some(12));
    let (request_id, team, project) = r.desktop_asked().await;
    assert_eq!((team.as_str(), project), ("JRAN", Some(12)));
    r.tab_with("t7", "JRAN", Some("/tmp/proj")).await;
    let done = r.desktop.call(Call::TabOpened { request_id, tab_id: Some("t7".into()), error: None }).await;
    assert!(matches!(done.outcome, Outcome::Ok(_)), "{done:?}");
    assert_eq!(asked.await.unwrap().unwrap(), "t7");
    let id = r.phone_create("t7", "JRAN").await.unwrap();
    assert_eq!(r.host_cwd(&id).as_deref(), Some("/tmp/proj"));
    r.until_tabs("row", |v| v.tabs.len() == 1 && v.tabs[0].terminals.len() == 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_tab_needs_the_desktop_app() {
    let mut r = rig("opentab-nodesk").await;
    let desktop = std::mem::replace(&mut r.desktop, TestClient::connect(r.host.as_ref().unwrap().socket_path()).await);
    drop(desktop);
    r.connected().await;
    tokio::time::sleep(Duration::from_millis(100)).await; // the Host notices the desktop left
    match r.phone_open_tab("JRAN", None).await.unwrap() {
        Err(TermError::OpenTabFailed(m)) => assert!(m.contains("Open JAIT"), "{m}"),
        other => panic!("expected OpenTabFailed, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktops_reason_reaches_the_phone() {
    let mut r = rig("opentab-refused").await;
    r.connected().await;
    let asked = r.phone_open_tab("NOPE", None);
    let (request_id, _, _) = r.desktop_asked().await;
    r.desktop.call(Call::TabOpened { request_id, tab_id: None, error: Some("No team NOPE on this Mac".into()) }).await;
    match asked.await.unwrap() {
        Err(TermError::OpenTabFailed(m)) => assert_eq!(m, "No team NOPE on this Mac"),
        other => panic!("expected OpenTabFailed, got {other:?}"),
    }
}
