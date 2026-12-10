//! C14 seam: Stopped Terminals start again. A real Host runs a script in a
//! Terminal; a desktop client (local socket) resizes it; the phone core reads `grid()`.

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
    ConnectionState, TermGrid, StoppedHow, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore, 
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
    let d = std::env::temp_dir().join(format!("jtf-start-{tag}-{}", std::process::id()));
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

/// Hosts that run real shells step on each other when several start and stop at once
/// (a Terminal reports "stopped" mid attach), so these tests take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Rig {
    _turn: tokio::sync::MutexGuard<'static, ()>,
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
    let turn = TURN.lock().await;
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
    Rig { _turn: turn, desktop, host: Some(host), host_dir, port, core, secrets, changes }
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
}

impl Rig {
    async fn terminal(&mut self, script: &str) -> String {
        self.host.as_ref().unwrap().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), script.into()])));
        let tabs = vec![TabInfo { id: "t1".into(), name: "Work".into(), team: None, project: None, cwd: None }];
        assert!(matches!(self.desktop.call(Call::SetTabs { tabs }).await.outcome, Outcome::Ok(_)));
        let r = self
            .desktop
            .call(Call::Create { tab_id: "t1".into(), name: "a1".into(), cwd: Some("/tmp".into()), team_id: None, project_id: None })
            .await;
        r.result_as::<CreateResult>().expect("create").terminal_id
    }

    async fn grid_where(&self, id: &str, what: &str, ok: impl Fn(&TermGrid) -> bool) -> TermGrid {
        for _ in 0..500 {
            if let Some(g) = self.core.grid("mac-1".into(), id.into()) {
                if ok(&g) {
                    return g;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never saw {what}: {:?} {:?}", self.core.grid("mac-1".into(), id.into()).map(|g| text(&g)), self.core.attach_status("mac-1".into(), id.into()));
    }

    /// The desktop takes input at `cols` x `rows`: the Host resizes the PTY to it.
    async fn desktop_holds(&mut self, id: &str, cols: u16, rows: u16) {
        let r = self.desktop.call(Call::ReportSize { terminal_id: id.into(), cols, rows, cell_w: 8, cell_h: 16 }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
        let r = self.desktop.call(Call::Paste { terminal_id: id.into(), text: "x".into() }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    }

    fn screen_changes(&self, id: &str) -> usize {
        self.changes
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|c| matches!(c, TermChange::Screen { terminal_id, .. } if terminal_id == id))
            .count()
    }
}

fn line(g: &TermGrid, row: usize) -> String {
    g.rows[row].cells.iter().map(|c| c.text.as_str()).collect::<String>().trim_end().to_string()
}

fn text(g: &TermGrid) -> Vec<String> {
    (0..g.rows.len()).map(|r| line(g, r)).collect()
}

const SCRIPT: &str = "seq 1 60; printf 'hello \\033[1;31mred\\033[0m world\\r\\n日本 ok\\r\\n'; sleep 60";

impl Rig {
    fn row(&self, id: &str) -> Option<jait_term_ffi::TerminalRow> {
        self.core.roster().iter().flat_map(|h| h.tabs.iter()).flat_map(|t| t.terminals.iter()).find(|r| r.terminal_id == id).cloned()
    }

    async fn row_where(&self, id: &str, what: &str, ok: impl Fn(&jait_term_ffi::TerminalRow) -> bool) {
        for _ in 0..500 {
            if self.row(id).is_some_and(|r| ok(&r)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never saw {what}: {:?}", self.row(id));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_then_stopped_then_start_again() {
    let mut r = rig("again").await;
    // The first shell prints and exits; the second (after start_again) stays up.
    let marker = std::env::temp_dir().join(format!("jtf-start-marker-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let script = format!("if [ -e {m} ]; then echo second; sleep 60; else touch {m}; echo first; fi", m = marker.display());
    let id = r.terminal(&script).await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "first screen", |g| text(g).iter().any(|l| l == "first")).await;
    r.row_where(&id, "exited", |t| t.state == jait_term_ffi::TermState::Stopped && t.stopped == Some(StoppedHow::Exited)).await;

    r.core.start_again("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the new shell", |g| !g.stale && text(g).iter().any(|l| l == "second")).await;
    r.row_where(&id, "open again", |t| t.state != jait_term_ffi::TermState::Stopped && t.stopped.is_none()).await;
    let _ = std::fs::remove_file(&marker);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_terminal_is_stopped_and_starts_on_attach() {
    let mut r = rig("restored").await;
    let id = r.terminal("echo back; sleep 60").await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "screen", |g| text(g).iter().any(|l| l == "back")).await;
    r.core.detach("mac-1".into(), id.clone());
    r.stop_host().await;
    r.restart_host(None);
    r.host.as_ref().unwrap().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "echo again; sleep 60".into()])));
    r.wait_for(|s| matches!(s, ConnectionState::Connected), "reconnected").await;
    r.row_where(&id, "restored as Stopped", |t| t.state == jait_term_ffi::TermState::Stopped && t.stopped == Some(StoppedHow::Restored)).await;
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "started by attach", |g| !g.stale && text(g).iter().any(|l| l == "again")).await;
}
