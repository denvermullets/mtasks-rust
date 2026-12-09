//! Device auth on a tailnet `hello` (JRST-851): admission with WhoIs stubbed.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_host::admission::WhoIs;
use jait_host::host::Host;
use jait_host::store::devices::{self, PairedDevice};
use jait_host::store::tabs::{self, Tab};
use jait_host::store::{self, DataDir};
use jait_host::tailnet::{TailStatus, Tailscale, WhoIsError};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, Decoded, ErrorCode, Event, Key, KeyEvent, Mods, Outcome, Request, Response, ServerMessage,
    TailnetState,
};
use jait_proto::hello::{Hello, HelloAnswer};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const MAC: &str = "me@example.com";

#[derive(Default)]
struct Fake {
    nodes: Mutex<HashMap<IpAddr, WhoIs>>,
    /// The Mac's login; `None` means `MAC`. Tests change it to stub a login change.
    login: Mutex<Option<String>>,
}

impl Tailscale for Fake {
    fn status(&self) -> Option<TailStatus> {
        Some(TailStatus { address: "mac.tail1.ts.net".into(), login: Some(self.login.lock().unwrap().clone().unwrap_or(MAC.into())) })
    }
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        self.nodes.lock().unwrap().get(&ip).cloned().ok_or(WhoIsError::NotFound)
    }
    fn serve(&self, _: u16) -> Result<(), String> {
        Ok(())
    }
    fn unserve(&self, _: u16) {}
}

fn node(f: &Fake, ip: &str, stable: &str, login: &str, tagged: bool) {
    f.nodes.lock().unwrap().insert(
        ip.parse().unwrap(),
        WhoIs { login: login.into(), stable_id: stable.into(), tagged, shared_in: false, node_name: format!("node-{stable}") },
    );
}

fn paired(id: &str, stable: &str, secret: &str, login: &str) -> PairedDevice {
    PairedDevice {
        id: id.into(),
        name: format!("phone-{id}"),
        stable_id: stable.into(),
        login: login.into(),
        secret_hash: devices::hash_secret(secret),
        paired_at: 1,
        last_seen: None,
    }
}

async fn start() -> (TestHost, u16) {
    let (host, port, _) = start_fake().await;
    (host, port)
}

async fn start_fake() -> (TestHost, u16, Arc<Fake>) {
    let f = Arc::new(Fake::default());
    node(&f, "100.64.0.7", "nPHONE", MAC, false);
    node(&f, "100.64.0.8", "nOTHER", MAC, false);
    node(&f, "100.64.0.9", "nTAGGED", MAC, true);
    node(&f, "100.64.0.10", "nPHONE", "you@example.com", false);
    let host = TestHost::start_with(Some(f.clone()));
    {
        let db = host.host().ctx().db.lock().unwrap();
        devices::pair(&db, &paired("d1", "nPHONE", "s3cret", MAC)).unwrap();
    }
    let port = loop {
        if let TailnetState::Ready { port, .. } = host.host().ctx().tailnet.state() {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (host, port, f)
}

/// Connect from `ip` with `secret`; the answer and the next frame after it.
async fn connect(
    port: u16,
    ip: &str,
    secret: Option<&str>,
    kind: ClientKind,
) -> (HelloAnswer, Option<Message>) {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
    req.headers_mut().insert("x-forwarded-for", ip.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(req, stream).await.unwrap();
    let mut hello = Hello::new(kind);
    hello.device_secret = secret.map(str::to_string);
    ws.send(Message::text(serde_json::to_string(&hello).unwrap())).await.unwrap();
    let Message::Text(t) = ws.next().await.unwrap().unwrap() else { panic!("text") };
    let answer = serde_json::from_str(t.as_str()).unwrap();
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().and_then(|r| r.ok());
    (answer, next)
}

fn refused(a: &HelloAnswer) -> String {
    match a {
        HelloAnswer::Refused { reason, .. } => reason.clone(),
        other => panic!("expected refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paired_device_with_its_secret_gets_the_roster_and_last_seen() {
    let (host, port) = start().await;
    let (a, next) = connect(port, "100.64.0.7", Some("s3cret"), ClientKind::Device).await;
    assert!(matches!(a, HelloAnswer::Accepted { .. }), "{a:?}");
    let Some(Message::Text(t)) = next else { panic!("roster expected") };
    assert!(t.contains("roster"), "{t}");
    let seen = devices::get(&host.host().ctx().db.lock().unwrap(), "d1").unwrap().unwrap().last_seen;
    assert!(seen.is_some(), "last seen updated");
    host.shutdown().await;
}

/// Admission asks the Tailscale CLI on the blocking pool, so a current-thread
/// runtime works too (`block_in_place` would panic here).
#[tokio::test]
async fn admission_works_on_a_current_thread_runtime() {
    let (host, port) = start().await;
    let (a, _) = connect(port, "100.64.0.7", Some("s3cret"), ClientKind::Device).await;
    assert!(matches!(a, HelloAnswer::Accepted { .. }), "{a:?}");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_credentials_are_closed_with_a_reason() {
    let (host, port) = start().await;
    let d = ClientKind::Device;
    let (a, next) = connect(port, "100.64.0.7", Some("nope"), d).await;
    assert!(refused(&a).contains("not paired"));
    assert!(!matches!(next, Some(Message::Text(_))), "no roster for a refused device");
    assert!(refused(&connect(port, "100.64.0.7", None, d).await.0).contains("not paired"));
    // The right secret, copied to another node.
    assert!(refused(&connect(port, "100.64.0.8", Some("s3cret"), d).await.0).contains("another device"));
    assert!(refused(&connect(port, "100.64.0.9", Some("s3cret"), d).await.0).contains("tagged"));
    assert!(refused(&connect(port, "100.64.0.10", Some("s3cret"), d).await.0).contains("different"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tailnet_peer_cannot_claim_to_be_the_desktop() {
    let (host, port) = start().await;
    let (a, _) = connect(port, "100.64.0.7", Some("s3cret"), ClientKind::Desktop).await;
    refused(&a);
    host.shutdown().await;
}

type Ws = tokio_tungstenite::WebSocketStream<TcpStream>;

/// An admitted device connection: past the answer and the roster.
async fn dial(port: u16, ip: &str, secret: &str) -> Ws {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
    req.headers_mut().insert("x-forwarded-for", ip.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(req, stream).await.unwrap();
    let mut hello = Hello::new(ClientKind::Device);
    hello.device_secret = Some(secret.to_string());
    ws.send(Message::text(serde_json::to_string(&hello).unwrap())).await.unwrap();
    let next = ws.next().await.unwrap().unwrap();
    let Message::Text(t) = next else { panic!("text") };
    assert!(matches!(serde_json::from_str(t.as_str()).unwrap(), HelloAnswer::Accepted { .. }), "{t}");
    ws
}

/// Send a call and read until its response (events and frames skipped).
async fn call(ws: &mut Ws, id: u64, call: Call) -> Response {
    ws.send(Message::text(Request::new(id, call).encode())).await.unwrap();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("response").unwrap().unwrap();
        if let Message::Text(t) = m {
            if let Ok(Decoded::Message(ServerMessage::Response(r))) = ServerMessage::decode(t.as_str()) {
                if r.id == id {
                    return r;
                }
            }
        }
    }
}

/// True once the Host has closed this socket.
async fn closed(ws: &mut Ws) -> bool {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Err(_) => return false,
            Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => return true,
            Ok(Some(Ok(_))) => {}
        }
    }
}

fn error_code(r: &Response) -> Option<ErrorCode> {
    match &r.outcome {
        Outcome::Err(e) => Some(e.code),
        _ => None,
    }
}

fn rows(host: &TestHost) -> Vec<String> {
    devices::list(&host.host().ctx().db.lock().unwrap()).unwrap().into_iter().map(|d| d.id).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_unpairs_only_itself_and_is_closed() {
    let (host, port) = start().await;
    {
        let db = host.host().ctx().db.lock().unwrap();
        devices::pair(&db, &paired("d2", "nOTHER", "other", MAC)).unwrap();
    }
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = desktop.next_event().await;
    let mut ws = dial(port, "100.64.0.7", "s3cret").await;
    let r = call(&mut ws, 1, Call::Unpair {}).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    assert!(closed(&mut ws).await, "connection closed");
    assert_eq!(rows(&host), vec!["d2".to_string()], "only its own row is gone");
    // The desktop's list is told to refresh.
    let mut saw = false;
    while let Some(e) = desktop.event_within(Duration::from_secs(2)).await {
        saw |= matches!(e, Event::DevicesChanged {});
    }
    assert!(saw, "DevicesChanged reached the desktop");
    // It cannot come back with the old secret.
    assert!(refused(&connect(port, "100.64.0.7", Some("s3cret"), ClientKind::Device).await.0).contains("not paired"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_cannot_unpair_and_a_device_cannot_remove_others() {
    let (host, port) = start().await;
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = desktop.next_event().await;
    let r = desktop.call(Call::Unpair {}).await;
    assert_eq!(error_code(&r), Some(ErrorCode::Invalid));
    let mut ws = dial(port, "100.64.0.7", "s3cret").await;
    let r = call(&mut ws, 1, Call::RemoveDevice { device_id: "d1".into() }).await;
    assert_eq!(error_code(&r), Some(ErrorCode::LocalOnly));
    assert_eq!(rows(&host), vec!["d1".to_string()]);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_connected_device_closes_it_and_frees_its_input() {
    let (host, port) = start().await;
    let ctx = host.host().ctx().clone();
    {
        let db = ctx.db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "tab".into(), name: "t".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = desktop.next_event().await;
    let created = desktop
        .call(Call::Create { tab_id: "tab".into(), name: "sh".into(), cwd: None, team_id: None, project_id: None })
        .await;
    let tid = created.result_as::<CreateResult>().unwrap().terminal_id;
    assert!(matches!(desktop.call(Call::Attach { terminal_id: tid.clone() }).await.outcome, Outcome::Ok(_)));

    let mut ws = dial(port, "100.64.0.7", "s3cret").await;
    let key = KeyEvent { key: Key::Char('a'), mods: Mods::default(), text: Some("a".into()), option_as_alt: false };
    let r = call(&mut ws, 1, Call::Key { terminal_id: tid.clone(), key }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    assert!(ctx.input.lock().unwrap().holder_of(&tid).is_some(), "the device holds input");

    let r = desktop.call(Call::RemoveDevice { device_id: "d1".into() }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    assert!(closed(&mut ws).await, "socket closed");
    assert!(ctx.input.lock().unwrap().holder_of(&tid).is_none(), "nobody holds input");
    assert!(rows(&host).is_empty());
    assert!(refused(&connect(port, "100.64.0.7", Some("s3cret"), ClientKind::Device).await.0).contains("not paired"));
    let r = desktop.call(Call::RemoveDevice { device_id: "d1".into() }).await;
    assert_eq!(error_code(&r), Some(ErrorCode::NotFound));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn re_pairing_a_node_closes_the_replaced_devices_sessions() {
    let (host, port) = start().await;
    let ctx = host.host().ctx().clone();
    let mut ws = dial(port, "100.64.0.7", "s3cret").await;
    let who = WhoIs {
        login: MAC.into(),
        stable_id: "nPHONE".into(),
        tagged: false,
        shared_in: false,
        node_name: "node-nPHONE".into(),
    };
    let (admitted, _secret) = jait_host::auth::approve(&ctx, &who).unwrap();
    assert_ne!(admitted.device_id.as_deref(), Some("d1"), "a new device row");
    assert!(closed(&mut ws).await, "the replaced device's socket is closed");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_change_voids_every_pairing_and_closes_devices() {
    let (host, port, fake) = start_fake().await;
    {
        let db = host.host().ctx().db.lock().unwrap();
        devices::pair(&db, &paired("d2", "nOTHER", "other", MAC)).unwrap();
    }
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = desktop.next_event().await;
    let mut ws = dial(port, "100.64.0.7", "s3cret").await;
    // The Mac signs in to another account; the next device to connect trips the check.
    *fake.login.lock().unwrap() = Some("new@example.com".into());
    let (a, _) = connect(port, "100.64.0.8", Some("other"), ClientKind::Device).await;
    assert!(refused(&a).contains("void"), "{a:?}");
    assert!(rows(&host).is_empty(), "every row removed");
    assert!(closed(&mut ws).await, "live device closed");
    let mut saw = false;
    while let Some(e) = desktop.event_within(Duration::from_secs(2)).await {
        saw |= matches!(e, Event::DevicesChanged {});
    }
    assert!(saw, "the desktop list refreshes");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_login_is_checked_when_the_host_starts() {
    let dir = std::env::temp_dir().join(format!("jait-void-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = DataDir::at(&dir);
    data.create().unwrap();
    {
        let conn = store::open(&data).unwrap();
        devices::pair(&conn, &paired("d1", "nPHONE", "s3cret", "old@example.com")).unwrap();
    }
    let host = Host::start_with(DataDir::at(&dir), Some((Arc::new(Fake::default()), 0))).unwrap();
    let ctx = host.ctx().clone();
    let mut left = 1;
    for _ in 0..200 {
        left = devices::list(&ctx.db.lock().unwrap()).unwrap().len();
        if left == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(left, 0, "stale pairing removed at start");
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
