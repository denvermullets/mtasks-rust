//! C8 seam: focus clears Needs you; the phone reports its size. A real Host and a desktop client.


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
use std::time::Instant;
use jait_host::status;
use jait_proto::control::TerminalState;
use jait_term_ffi::{TerminalRef,
    GridHolderKind, TermGrid, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore, 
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
    let d = std::env::temp_dir().join(format!("jtf-view-{tag}-{}", std::process::id()));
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
        panic!("never saw {what}: {:?}", self.core.grid("mac-1".into(), id.into()).map(|g| (g.cols, g.rows.len())));
    }

    async fn until(&self, what: &str, f: impl Fn() -> bool) {
        for _ in 0..500 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out: {what}");
    }

    fn target(id: &str) -> Option<TerminalRef> {
        Some(TerminalRef { host_id: "mac-1".into(), terminal_id: id.into() })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn focusing_on_the_phone_clears_needs_you_for_everyone() {
    let mut r = rig("need").await;
    let id = r.terminal("printf '\\033]9;hello\\007'; sleep 60").await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the screen", |g| g.cols > 0).await;
    let ctx = r.host.as_ref().unwrap().ctx();
    let end = Instant::now() + Duration::from_secs(10);
    while ctx.status.need(&id).is_none() {
        status::tick(ctx, Instant::now());
        assert!(Instant::now() < end, "no need appeared");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ctx.roster.get(&id).unwrap().state, TerminalState::NeedsYou);

    r.core.focus(Rig::target(&id)).unwrap();
    r.until("Needs you cleared", || ctx.status.need(&id).is_none()).await;
    assert_ne!(ctx.roster.get(&id).unwrap().state, TerminalState::NeedsYou);

    // Focus none: the Host stops treating the Terminal as watched.
    r.core.focus(None).unwrap();
    r.until("blurred", || !ctx.input.lock().unwrap().is_focused(&id)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_nobody_holding_input_focus_and_a_size_resize_the_pty_to_the_phone() {
    let mut r = rig("nobody").await;
    let id = r.terminal("sleep 60").await;
    // Everything asked before the connection is up goes out when it is.
    r.core.report_size("mac-1".into(), id.clone(), 40, 20, 8, 16).unwrap();
    r.core.focus(Rig::target(&id)).unwrap();
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    let g = r.grid_where(&id, "40x20", |g| g.cols == 40 && g.rows.len() == 20).await;
    // K9: the Host names this phone on connect, so it reads ThisPhone without set_device_name.
    assert_eq!(g.holder.kind, GridHolderKind::ThisPhone);
    let ctx = r.host.as_ref().unwrap().ctx();
    assert_eq!(ctx.roster.get(&id).unwrap().input_holder.unwrap().kind, ClientKind::Device);

    // A new size (rotation) is sent again.
    r.core.report_size("mac-1".into(), id.clone(), 70, 12, 8, 16).unwrap();
    r.grid_where(&id, "70x12", |g| g.cols == 70 && g.rows.len() == 12).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_alone_never_takes_the_size_from_a_client_still_showing_it() {
    let mut r = rig("nosteal").await;
    let id = r.terminal("sleep 60").await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the screen", |g| g.cols > 0).await;
    // The desktop holds input at 100x30.
    let c = r.desktop.call(Call::ReportSize { terminal_id: id.clone(), cols: 100, rows: 30, cell_w: 8, cell_h: 16 }).await;
    assert!(matches!(c.outcome, Outcome::Ok(_)));
    let c = r.desktop.call(Call::Paste { terminal_id: id.clone(), text: "x".into() }).await;
    assert!(matches!(c.outcome, Outcome::Ok(_)));
    r.grid_where(&id, "100x30", |g| g.cols == 100 && g.rows.len() == 30).await;

    r.core.report_size("mac-1".into(), id.clone(), 40, 20, 8, 16).unwrap();
    r.core.focus(Rig::target(&id)).unwrap();
    let ctx = r.host.as_ref().unwrap().ctx();
    r.until("focused", || ctx.input.lock().unwrap().is_focused(&id)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let g = r.core.grid("mac-1".into(), id.clone()).unwrap();
    assert_eq!((g.cols, g.rows.len()), (100, 30));
    assert_eq!(g.holder.kind, GridHolderKind::Desktop);
}
