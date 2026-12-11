//! C10 seam: the phone types into a Terminal on a real Host (keys, paste, holder, size).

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
use jait_term_ffi::{KeyMods, KeyPress, TermKey, TermError,
    GridHolderKind, TermGrid, PairListener, PairProgress, PairTarget, SecretStore, SecretStoreError, TermChange, TermCore, 
    TermListener,
};

const PHONE: &str = "100.64.0.7";
const TABLET: &str = "100.64.0.8";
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
        let known = [(PHONE, "nPHONE", "Pixel"), (TABLET, "nTABLET", "Tablet")];
        if let Some((_, stable_id, node_name)) = known.iter().find(|(a, _, _)| ip == a.parse::<IpAddr>().unwrap()) {
            Ok(WhoIs {
                login: MAC.into(),
                stable_id: (*stable_id).into(),
                tagged: false,
                shared_in: false,
                node_name: (*node_name).into(),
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
    port: u16,
    core: Arc<TermCore>,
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
    Rig { _turn: turn, desktop, host: Some(host), port, core }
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
}

impl Rig {
    /// Wait until the screen text contains `needle`.
    async fn screen_has(&self, id: &str, needle: &str) {
        for _ in 0..500 {
            if self.core.screen_text("mac-1".into(), id.into()).contains(needle) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never saw {needle:?}: {:?}", self.core.screen_text("mac-1".into(), id.into()));
    }

    /// A raw-mode `cat -v` (control bytes shown as ^X) after `prelude`, attached.
    async fn cat(&mut self, prelude: &str) -> String {
        let id = self.terminal(&format!("stty raw -echo; {prelude} echo READY; exec cat -v")).await;
        self.core.connect().unwrap();
        self.core.attach("mac-1".into(), id.clone()).unwrap();
        self.screen_has(&id, "READY").await;
        id
    }

    async fn key(&self, id: &str, key: TermKey, mods: KeyMods, text: Option<&str>) -> Result<(), TermError> {
        let (c, id, text) = (self.core.clone(), id.to_string(), text.map(String::from));
        tokio::task::spawn_blocking(move || c.send_key("mac-1".into(), id, key, mods, text)).await.unwrap()
    }

    async fn paste(&self, id: &str, text: &str) -> Result<(), TermError> {
        let (c, id, text) = (self.core.clone(), id.to_string(), text.to_string());
        tokio::task::spawn_blocking(move || c.paste("mac-1".into(), id, text)).await.unwrap()
    }
}

impl Rig {
    async fn keys(&self, id: &str, keys: Vec<KeyPress>) -> Result<(), TermError> {
        let (c, id) = (self.core.clone(), id.to_string());
        tokio::task::spawn_blocking(move || c.send_keys("mac-1".into(), id, keys)).await.unwrap()
    }

    async fn compose(&self, id: &str, text: &str) -> Result<(), TermError> {
        let (c, id, text) = (self.core.clone(), id.to_string(), text.to_string());
        tokio::task::spawn_blocking(move || c.compose_send("mac-1".into(), id, text)).await.unwrap()
    }
}

fn ch(c: &str) -> TermKey {
    TermKey::Char { ch: c.into() }
}

const NONE: KeyMods = KeyMods { shift: false, alt: false, ctrl: false };

#[tokio::test(flavor = "multi_thread")]
async fn keys_reach_the_pty_encoded() {
    let mut r = rig("keys").await;
    let id = r.cat("").await;
    r.key(&id, ch("q"), NONE, Some("q")).await.unwrap();
    r.key(&id, ch("c"), KeyMods { ctrl: true, ..NONE }, None).await.unwrap();
    r.key(&id, ch("x"), KeyMods { alt: true, ..NONE }, Some("x")).await.unwrap();
    r.key(&id, TermKey::Tab, KeyMods { shift: true, ..NONE }, None).await.unwrap();
    r.key(&id, TermKey::Escape, NONE, None).await.unwrap();
    r.key(&id, TermKey::PageUp, NONE, None).await.unwrap();
    r.key(&id, TermKey::ArrowUp, NONE, None).await.unwrap();
    r.key(&id, TermKey::Enter, NONE, None).await.unwrap();
    // cat -v: ^C, ESC x, ESC [ Z, ESC, ESC [ 5 ~, ESC [ A, ^M.
    r.screen_has(&id, "q^C^[x^[[Z^[^[[5~^[[A^M").await;
}

fn press(c: char) -> KeyPress {
    KeyPress { key: ch(&c.to_string()), mods: NONE, text: Some(c.to_string()) }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_of_keys_arrives_in_order() {
    let mut r = rig("batch").await;
    let id = r.cat("").await;
    let typed = "the quick brown fox jumps over the lazy dog";
    let mut keys: Vec<_> = typed.chars().map(|c| if c == ' ' {
        KeyPress { key: TermKey::Space, mods: NONE, text: Some(" ".into()) }
    } else {
        press(c)
    }).collect();
    keys.push(KeyPress { key: ch("c"), mods: KeyMods { ctrl: true, ..NONE }, text: None });
    r.keys(&id, keys).await.unwrap();
    r.screen_has(&id, &format!("{typed}^C")).await;
    // Empty is a no-op.
    r.keys(&id, vec![]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_with_an_invalid_key_sends_nothing() {
    let mut r = rig("batchbad").await;
    let id = r.cat("").await;
    let bad = KeyPress { key: TermKey::F { n: 13 }, mods: NONE, text: None };
    assert!(matches!(r.keys(&id, vec![press('z'), bad]).await, Err(TermError::InvalidKey)));
    r.keys(&id, vec![press('y')]).await.unwrap();
    r.screen_has(&id, "y").await;
    assert!(!r.core.screen_text("mac-1".into(), id.clone()).contains('z'));
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_errors_are_typed() {
    let mut r = rig("batcherr").await;
    assert!(matches!(r.keys("x", vec![press('a')]).await, Err(TermError::NotConnected)));
    let _id = r.cat("").await;
    assert!(matches!(r.keys("nope", vec![press('a'), press('b')]).await, Err(TermError::HostRefused(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn arrows_follow_application_cursor_mode() {
    let mut r = rig("appcur").await;
    let id = r.cat("printf '\\033[?1h';").await;
    r.key(&id, TermKey::ArrowUp, NONE, None).await.unwrap();
    r.key(&id, TermKey::Home, NONE, None).await.unwrap();
    r.screen_has(&id, "^[OA^[OH").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn paste_is_bracketed_only_when_the_program_asked() {
    let mut r = rig("paste").await;
    let plain = r.cat("").await;
    r.paste(&plain, "one").await.unwrap();
    r.screen_has(&plain, "one").await;
    assert!(!r.core.screen_text("mac-1".into(), plain.clone()).contains("^[[200~"));
    r.core.detach("mac-1".into(), plain);

    let id = r.cat("printf '\\033[?2004h';").await;
    r.paste(&id, "two").await.unwrap();
    r.screen_has(&id, "^[[200~two^[[201~").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_makes_the_phone_the_holder_and_the_pty_takes_its_size() {
    let mut r = rig("holder").await;
    let id = r.cat("").await;
    let ctx = r.host.as_ref().unwrap().ctx();
    // The desktop holds input at 100x30 first.
    let c = r.desktop.call(Call::ReportSize { terminal_id: id.clone(), cols: 100, rows: 30, cell_w: 8, cell_h: 16 }).await;
    assert!(matches!(c.outcome, Outcome::Ok(_)));
    assert!(matches!(r.desktop.call(Call::Paste { terminal_id: id.clone(), text: "x".into() }).await.outcome, Outcome::Ok(_)));
    r.grid_where(&id, "100x30", |g| g.cols == 100 && g.rows.len() == 30).await;

    // Focus alone would not steal it; typing does, at the size reported.
    r.core.report_size("mac-1".into(), id.clone(), 40, 20, 8, 16).unwrap();
    r.key(&id, ch("a"), NONE, Some("a")).await.unwrap();
    let g = r.grid_where(&id, "40x20", |g| g.cols == 40 && g.rows.len() == 20).await;
    assert_eq!(g.holder.kind, GridHolderKind::ThisPhone);
    assert_eq!(ctx.roster.get(&id).unwrap().input_holder.unwrap().kind, ClientKind::Device);

    // A paste takes it back after the desktop typed again.
    assert!(matches!(r.desktop.call(Call::Paste { terminal_id: id.clone(), text: "y".into() }).await.outcome, Outcome::Ok(_)));
    r.grid_where(&id, "desktop again", |g| g.holder.kind == GridHolderKind::Desktop).await;
    r.paste(&id, "z").await.unwrap();
    r.grid_where(&id, "phone again", |g| g.holder.kind == GridHolderKind::ThisPhone && g.cols == 40).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_are_typed() {
    let mut r = rig("errors").await;
    // Not connected yet.
    assert!(matches!(r.key("x", TermKey::Enter, NONE, None).await, Err(TermError::NotConnected)));
    assert!(matches!(r.paste("x", "hi").await, Err(TermError::NotConnected)));
    let id = r.cat("").await;
    assert!(matches!(r.key(&id, TermKey::F { n: 13 }, NONE, None).await, Err(TermError::InvalidKey)));
    assert!(matches!(r.paste("nope", "hi").await, Err(TermError::HostRefused(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn compose_send_is_one_paste_then_enter() {
    let mut r = rig("compose").await;
    // Plain program: the text, then ^M, no bracket markers.
    let plain = r.cat("").await;
    r.compose(&plain, "ls -la").await.unwrap();
    r.screen_has(&plain, "ls -la^M").await;
    assert!(!r.core.screen_text("mac-1".into(), plain.clone()).contains("^[[200~"));
    // Empty text is just Enter.
    r.compose(&plain, "").await.unwrap();
    r.screen_has(&plain, "ls -la^M^M").await;
    r.core.detach("mac-1".into(), plain);

    // Bracketed paste on: multi-line text is one bracketed paste, then one Enter after it.
    let id = r.cat("printf '\\033[?2004h';").await;
    r.compose(&id, "one\ntwo").await.unwrap();
    r.screen_has(&id, "^[[200~one").await;
    r.screen_has(&id, "two^[[201~^M").await;
    let text = r.core.screen_text("mac-1".into(), id.clone());
    assert_eq!(text.matches("^[[200~").count(), 1, "{text:?}");
    assert_eq!(text.matches("^M").count(), 1, "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn compose_send_makes_the_phone_the_holder() {
    let mut r = rig("composeholder").await;
    let id = r.cat("").await;
    r.core.report_size("mac-1".into(), id.clone(), 40, 20, 8, 16).unwrap();
    r.compose(&id, "hi").await.unwrap();
    let g = r.grid_where(&id, "40x20", |g| g.cols == 40 && g.rows.len() == 20).await;
    assert_eq!(g.holder.kind, GridHolderKind::ThisPhone);
}

#[tokio::test(flavor = "multi_thread")]
async fn compose_send_errors_are_typed() {
    let r = rig("composeerr").await;
    assert!(matches!(r.compose("x", "hi").await, Err(TermError::NotConnected)));
}

/// K9: the Host tells the phone its own name on connect, so a phone that never
/// called `set_device_name` still reads ThisPhone, and another device OtherDevice.
#[tokio::test(flavor = "multi_thread")]
async fn the_phone_knows_its_own_name_from_the_host_and_another_device_reads_as_other() {
    let mut r = rig("k9name").await;
    let id = r.cat("").await;
    r.core.report_size("mac-1".into(), id.clone(), 40, 20, 8, 16).unwrap();
    r.paste(&id, "a").await.unwrap();
    let g = r.grid_where(&id, "phone holds", |g| g.holder.kind == GridHolderKind::ThisPhone).await;
    assert_eq!(g.holder.device_name.as_deref(), Some("Pixel"));
    assert_eq!(g.holder.badge, None);

    // A second paired device (the Host names it "Tablet") types: now it holds input.
    let tablet = TermCore::new(dir("k9name-tablet").to_string_lossy().into(), Arc::new(MemorySecrets::default())).unwrap();
    tablet.use_plain_endpoint_for_tests(r.port, TABLET);
    let token = r.host.as_ref().unwrap().ctx().pairing.begin().token;
    let target = PairTarget { address: "mac.tail1.ts.net".into(), host_id: Some("mac-1".into()), token, name: "Mac".into() };
    let t = tablet.clone();
    let pair = tokio::task::spawn_blocking(move || t.pair(target, Arc::new(Quiet)));
    let pairing_id = loop {
        if let Event::Pairing { pairing_id, .. } = r.desktop.next_event().await {
            break pairing_id;
        }
    };
    assert!(matches!(r.desktop.call(Call::ApprovePairing { pairing_id }).await.outcome, Outcome::Ok(_)));
    assert!(matches!(pair.await.unwrap().unwrap(), PairProgress::Paired { .. }));
    tablet.connect().unwrap();
    let (t, tid) = (tablet.clone(), id.clone());
    let sent = loop {
        let (t, tid) = (t.clone(), tid.clone());
        match tokio::task::spawn_blocking(move || t.paste("mac-1".into(), tid, "b".into())).await.unwrap() {
            Err(TermError::NotConnected) => tokio::time::sleep(Duration::from_millis(20)).await,
            other => break other,
        }
    };
    sent.unwrap();
    let g = r.grid_where(&id, "tablet holds", |g| g.holder.kind == GridHolderKind::OtherDevice).await;
    assert_eq!(g.holder.device_name.as_deref(), Some("Tablet"));
    assert_eq!(g.holder.badge.as_deref(), Some("On Tablet"));
}

#[tokio::test(flavor = "multi_thread")]
async fn set_device_name_still_overrides_the_name_the_host_gave() {
    let mut r = rig("k9override").await;
    let id = r.cat("").await;
    r.paste(&id, "a").await.unwrap();
    r.grid_where(&id, "phone holds", |g| g.holder.kind == GridHolderKind::ThisPhone).await;
    r.core.set_device_name(Some("Elsewhere".into()));
    let g = r.grid_where(&id, "override", |g| g.holder.kind == GridHolderKind::OtherDevice).await;
    assert_eq!(g.holder.badge.as_deref(), Some("On Pixel"));
    r.core.set_device_name(None);
    r.grid_where(&id, "host name again", |g| g.holder.kind == GridHolderKind::ThisPhone).await;
}
