//! C7 seam: attach to a Terminal and read its grid. A real Host runs a script in a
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
    AttachStatus, ConnectionState, GridHolderKind, TermGrid, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore, 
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
    let d = std::env::temp_dir().join(format!("jtf-screen-{tag}-{}", std::process::id()));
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

#[tokio::test(flavor = "multi_thread")]
async fn attach_gives_the_screen_with_styling_and_wide_cells() {
    let mut r = rig("styled").await;
    let id = r.terminal(SCRIPT).await;
    r.core.connect().unwrap();
    assert_eq!(r.core.attach_status("mac-1".into(), id.clone()), AttachStatus::NotAttached);
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    let g = r.grid_where(&id, "the screen", |g| text(g).iter().any(|l| l == "hello red world")).await;
    assert_eq!(r.core.attach_status("mac-1".into(), id.clone()), AttachStatus::Ready);
    assert_eq!(g.rows.len(), g.rows.len().max(1));
    assert!(g.rows.iter().all(|row| row.cells.len() == g.cols as usize));
    // The 60 lines scrolled: the top of the screen is a later number, the last lines are ours.
    let t = text(&g);
    let at = t.iter().position(|l| l == "hello red world").unwrap();
    assert_eq!(t[at + 1], "日本 ok");
    // Styling: "red" is bold and not the default colour; "hello" is plain.
    let red = &g.rows[at].cells[6];
    assert_eq!(red.text, "r");
    assert!(red.attrs & jait_term_ffi::ATTR_BOLD != 0, "{red:?}");
    assert_ne!(red.fg, g.rows[at].cells[0].fg);
    assert_eq!(g.rows[at].cells[0].attrs, 0);
    assert_eq!(g.rows[at].cells[0].fg, g.fg);
    // Wide: the character covers two cells, the second one is empty.
    let wide = &g.rows[at + 1].cells[0];
    assert!(wide.wide && wide.text == "日");
    assert_eq!(g.rows[at + 1].cells[1].text, "");
    assert_eq!(g.rows[at + 1].cells[2].text, "本");
    assert!(g.cursor.is_some());
    assert_eq!(g.holder.kind, GridHolderKind::Nobody);
    // History finishes arriving.
    r.grid_where(&id, "history", |g| !g.history_loading).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_grid_follows_the_input_holders_size_and_names_it() {
    let mut r = rig("holder").await;
    let id = r.terminal(SCRIPT).await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the screen", |g| g.cols > 0).await;

    r.desktop_holds(&id, 100, 30).await;
    let g = r.grid_where(&id, "100x30", |g| g.cols == 100 && g.rows.len() == 30).await;
    assert!(g.rows.iter().all(|row| row.cells.len() == 100));
    r.grid_where(&id, "the desktop holds", |g| g.holder.kind == GridHolderKind::Desktop).await;

    r.desktop_holds(&id, 60, 20).await;
    let g = r.grid_where(&id, "60x20", |g| g.cols == 60 && g.rows.len() == 20).await;
    assert!(g.seq > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn screen_changes_are_coalesced_until_the_grid_is_read() {
    let mut r = rig("coalesce").await;
    let id = r.terminal(SCRIPT).await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    for _ in 0..500 {
        if r.screen_changes(&id) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    r.grid_where(&id, "history", |g| !g.history_loading).await; // reads the grid: re-armed
    // Late output from the script may still be arriving: settle, read once more to re-arm, settle.
    tokio::time::sleep(Duration::from_millis(300)).await;
    r.core.grid("mac-1".into(), id.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = r.screen_changes(&id);
    assert!(before >= 1);
    // Output and resizes arrive while nobody reads: one callback, not one each.
    r.desktop_holds(&id, 90, 25).await;
    r.desktop_holds(&id, 70, 22).await;
    r.desktop_holds(&id, 50, 18).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(r.screen_changes(&id), before + 1);
    // Reading re-arms it.
    let g = r.core.grid("mac-1".into(), id.clone()).unwrap();
    assert_eq!(g.cols, 50);
    r.desktop_holds(&id, 40, 15).await;
    for _ in 0..200 {
        if r.screen_changes(&id) == before + 2 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no callback after the grid was read");
}

#[tokio::test(flavor = "multi_thread")]
async fn detach_drops_the_screen_and_attach_before_connect_waits() {
    let mut r = rig("detach").await;
    let id = r.terminal(SCRIPT).await;
    // Attach first, connect after: the attach goes out when the Host is up.
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    assert_eq!(r.core.attach_status("mac-1".into(), id.clone()), AttachStatus::Waiting);
    assert!(r.core.grid("mac-1".into(), id.clone()).is_none());
    r.core.connect().unwrap();
    r.grid_where(&id, "the screen", |g| g.cols > 0).await;
    r.core.detach("mac-1".into(), id.clone());
    assert_eq!(r.core.attach_status("mac-1".into(), id.clone()), AttachStatus::NotAttached);
    assert!(r.core.grid("mac-1".into(), id.clone()).is_none());
    // A second detach, or one for an unknown Terminal, is fine.
    r.core.detach("mac-1".into(), id.clone());
    r.core.detach("mac-1".into(), "nope".into());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_terminal_fails_with_the_hosts_words() {
    let r = rig("unknown").await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), "nope".into()).unwrap();
    for _ in 0..500 {
        if let AttachStatus::Failed { message } = r.core.attach_status("mac-1".into(), "nope".into()) {
            assert!(!message.is_empty());
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never failed: {:?}", r.core.attach_status("mac-1".into(), "nope".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_attaches_again_and_the_screen_catches_up() {
    let mut r = rig("reconnect").await;
    let id = r.terminal(SCRIPT).await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the screen", |g| text(g).iter().any(|l| l == "hello red world")).await;
    r.core.reconnect_now();
    r.desktop_holds(&id, 64, 21).await;
    r.grid_where(&id, "64x21 after reconnect", |g| g.cols == 64 && g.rows.len() == 21 && !g.stale).await;
}

// ---- C12 (JRAN-179): resume from last_seq, or a catch-up snapshot ----

/// Reads one line at a time and reports it, so the desktop can make output while the phone is away.
const ECHO: &str = "while read l; do echo \"got-$l\"; done; sleep 60";

impl Rig {
    async fn say(&mut self, id: &str, line: &str) {
        let r = self.desktop.call(Call::Paste { terminal_id: id.into(), text: format!("{line}\n") }).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    }

    /// What a fresh attach shows (the Host's own screen), through a second attach of the same Terminal after a detach.
    async fn host_screen(&self, id: &str, wait_for: &str) -> Vec<String> {
        self.core.detach("mac-1".into(), id.into());
        self.core.attach("mac-1".into(), id.into()).unwrap();
        let g = self.grid_where(id, "a fresh screen", |g| text(g).iter().any(|l| l == wait_for) && !g.history_loading).await;
        text(&g)
    }
}

async fn away_then_back(tag: &str, ring: Option<usize>, lines: usize) {
    let mut r = rig(tag).await;
    if let Some(b) = ring {
        r.host.as_ref().unwrap().ctx().live.set_ring_bytes(b);
    }
    let id = r.terminal(ECHO).await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the screen", |g| g.cols > 0).await;
    r.desktop_holds(&id, 80, 24).await;
    r.say(&id, "before").await;
    r.grid_where(&id, "before", |g| text(g).iter().any(|l| l == "got-xbefore") && !g.history_loading).await;
    let seq_before = r.core.grid("mac-1".into(), id.clone()).unwrap().seq;

    // The phone's socket drops; the Terminal keeps producing output.
    r.core.disconnect();
    r.wait_for(|s| matches!(s, ConnectionState::Idle), "idle").await;
    for i in 0..lines {
        r.say(&id, &format!("away{i}")).await;
    }
    let last = format!("got-away{}", lines - 1);
    r.core.connect().unwrap();
    let g = r.grid_where(&id, "caught up", |g| !g.stale && text(g).iter().any(|l| *l == last)).await;
    assert!(g.seq > seq_before);
    let resumed = text(&g);
    r.grid_where(&id, "history", |g| !g.history_loading).await;
    let resumed = if resumed.len() == 0 { resumed } else { text(&r.core.grid("mac-1".into(), id.clone()).unwrap()) };
    // The grid after resume equals the Host's.
    assert_eq!(resumed, r.host_screen(&id, &last).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn missed_output_replays_from_the_ring_and_the_grid_matches() {
    away_then_back("resume-ring", None, 5).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn output_gone_from_the_ring_arrives_as_a_catch_up_snapshot() {
    // A tiny ring: the missed frames are evicted, so the Host sends a snapshot instead.
    away_then_back("resume-snap", Some(200), 40).await;
}

fn palette(key: &str) -> jait_theme::TermPalette {
    jait_theme::term_theme(&jait_theme::THEMES[jait_theme::index_for_key(key)])
}

fn hex(c: [u8; 3]) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

const COLORED: &str = "printf 'plain \\033[31mred\\033[0m\\r\\n'; sleep 60";

fn red_row(g: &TermGrid) -> usize {
    text(g).iter().position(|l| l == "plain red").expect("the colored line")
}

#[tokio::test(flavor = "multi_thread")]
async fn set_theme_recolors_an_attached_terminal_and_announces_it() {
    let mut r = rig("theme-live").await;
    let id = r.terminal(COLORED).await;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "the screen", |g| text(g).iter().any(|l| l == "plain red")).await;
    let before = r.screen_changes(&id);

    let light = jait_theme::THEMES.iter().find(|t| t.light).unwrap().key;
    for key in ["nervosa", light] {
        let p = palette(key);
        r.core.set_theme(key.into());
        let g = r.grid_where(&id, "the theme", |g| g.bg == hex(p.bg)).await;
        let at = red_row(&g);
        assert_eq!((g.fg, g.bg), (hex(p.fg), hex(p.bg)), "{key}");
        assert_eq!(g.rows[at].cells[0].fg, hex(p.fg), "{key}");
        assert_eq!(g.rows[at].cells[6].fg, hex(p.ansi[1]), "{key}");
    }
    assert!(r.screen_changes(&id) > before, "a switch fires the screen-changed callback");

    // An unknown key is the default Theme.
    r.core.set_theme("no-such-theme".into());
    let p = palette(jait_theme::DEFAULT_THEME_KEY);
    r.grid_where(&id, "the default theme", |g| g.bg == hex(p.bg) && g.rows[red_row(g)].cells[6].fg == hex(p.ansi[1])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_attached_after_set_theme_starts_in_it() {
    let mut r = rig("theme-late").await;
    let id = r.terminal(COLORED).await;
    r.core.set_theme("nervosa".into());
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    let p = palette("nervosa");
    let g = r.grid_where(&id, "the screen", |g| text(g).iter().any(|l| l == "plain red")).await;
    let at = red_row(&g);
    assert_eq!((g.fg, g.bg), (hex(p.fg), hex(p.bg)));
    assert_eq!(g.rows[at].cells[6].fg, hex(p.ansi[1]));
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_grid_carries_the_hosts_git_bar() {
    let mut r = rig("git").await;
    let repo = dir("git-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = repo.canonicalize().unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(&repo, &["switch", "-q", "-c", "feat/bar"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    std::fs::write(repo.join("new.txt"), "x\n").unwrap();

    r.host.as_ref().unwrap().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 60".into()])));
    r.tabs(&[("t1", "Work")]).await;
    let id = r
        .desktop
        .call(Call::Create { tab_id: "t1".into(), name: "g".into(), cwd: Some(repo.to_string_lossy().into()), team_id: None, project_id: None })
        .await
        .result_as::<CreateResult>()
        .expect("create")
        .terminal_id;
    r.core.connect().unwrap();
    r.core.attach("mac-1".into(), id.clone()).unwrap();
    r.grid_where(&id, "a screen", |_| true).await;

    // Only the phone is attached: the Host reads git for it. Drive the watcher.
    let ctx = r.host.as_ref().unwrap().ctx().clone();
    let mut now = std::time::Instant::now();
    let g = loop {
        now += jait_host::git_watch::GIT_POLL + Duration::from_millis(1);
        jait_host::git_watch::tick(&ctx, now).await;
        if let Some(g) = r.core.grid("mac-1".into(), id.clone()).filter(|g| g.git.is_some()) {
            break g;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let bar = g.git.unwrap();
    assert_eq!(bar.branch.as_deref(), Some("feat/bar"));
    assert_eq!(bar.root, repo.to_string_lossy());
    assert_eq!((bar.modified, bar.untracked, bar.staged), (1, 1, 0));
    assert_eq!(bar.ahead, None, "no upstream");
}
