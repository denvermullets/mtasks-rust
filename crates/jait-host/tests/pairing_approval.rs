//! Pending approval and Approve issuing the device secret (JRST-853).
//! Uses a fake Tailscale backend; the real `tailscale serve` config is never touched.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_host::admission::WhoIs;
use jait_host::store::devices;
use jait_host::tailnet::{TailStatus, Tailscale, WhoIsError};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, ErrorCode, Event, Outcome, TailnetState};
use jait_proto::hello::{Hello, HelloAnswer};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

const MAC: &str = "me@example.com";
const PHONE: &str = "100.64.0.7";

struct Fake {
    nodes: Mutex<HashMap<IpAddr, WhoIs>>,
}

impl Tailscale for Fake {
    fn status(&self) -> Option<TailStatus> {
        Some(TailStatus { address: "mac.tail1.ts.net".into(), login: Some(MAC.into()) })
    }
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        self.nodes.lock().unwrap().get(&ip).cloned().ok_or(WhoIsError::NotFound)
    }
    fn serve(&self, _: u16) -> Result<(), String> {
        Ok(())
    }
    fn unserve(&self, _: u16) {}
}

async fn start() -> (TestHost, u16, TestClient) {
    let f = Fake { nodes: Mutex::new(HashMap::new()) };
    f.nodes.lock().unwrap().insert(
        PHONE.parse().unwrap(),
        WhoIs {
            login: MAC.into(),
            stable_id: "nPHONE".into(),
            tagged: false,
            shared_in: false,
            node_name: "Denver's iPhone".into(),
        },
    );
    let host = TestHost::start_with(Some(Arc::new(f)));
    let port = loop {
        if let TailnetState::Ready { port, .. } = host.host().ctx().tailnet.state() {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    (host, port, desktop)
}

type Ws = WebSocketStream<TcpStream>;

/// Dial through "Serve" as `PHONE` and send a hello.
async fn dial(port: u16, token: Option<&str>, secret: Option<&str>) -> Ws {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
    req.headers_mut().insert("x-forwarded-for", PHONE.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(req, stream).await.unwrap();
    let mut hello = Hello::new(ClientKind::Device);
    hello.pairing_token = token.map(str::to_string);
    hello.device_secret = secret.map(str::to_string);
    ws.send(Message::text(serde_json::to_string(&hello).unwrap())).await.unwrap();
    ws
}

async fn answer(ws: &mut Ws) -> HelloAnswer {
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("answer in time");
    let Some(Ok(Message::Text(t))) = next else { panic!("answer frame, got {next:?}") };
    serde_json::from_str(t.as_str()).unwrap()
}

async fn pairing_event(desktop: &mut TestClient) -> String {
    loop {
        if let Event::Pairing { pairing_id, node_name, login } = desktop.next_event().await {
            assert_eq!(node_name, "Denver's iPhone");
            assert_eq!(login, MAC);
            return pairing_id;
        }
    }
}

fn reason(a: HelloAnswer) -> String {
    match a {
        HelloAnswer::Refused { reason, .. } => reason,
        other => panic!("expected refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn approve_issues_the_secret_once_and_the_device_can_reconnect() {
    let (host, port, mut desktop) = start().await;
    let token = host.host().ctx().pairing.begin().token;

    let mut ws = dial(port, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let pairing_id = pairing_event(&mut desktop).await;

    let r = desktop.call(Call::ApprovePairing { pairing_id: pairing_id.clone() }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    let HelloAnswer::Paired { device_secret, device_name, .. } = answer(&mut ws).await else { panic!("paired") };
    assert_eq!(device_name.as_deref(), Some("Denver's iPhone"));
    assert_eq!(device_secret.len(), 64);

    // Only the hash is stored, under the node's StableID, with its name.
    {
        let db = host.host().ctx().db.lock().unwrap();
        let rows = devices::list(&db).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].stable_id, "nPHONE");
        assert_eq!(rows[0].name, "Denver's iPhone");
        assert_ne!(rows[0].secret_hash, device_secret);
        assert!(rows[0].secret_matches(&device_secret));
    }
    // The desktop hears the dialog is over and the device list changed.
    let mut ended = false;
    let mut changed = false;
    while !(ended && changed) {
        match desktop.next_event().await {
            Event::PairingEnded { pairing_id: p } => ended = p == pairing_id,
            Event::DevicesChanged {} => changed = true,
            _ => {}
        }
    }
    // The approved connection is a working session: it gets the roster.
    let Some(Ok(Message::Text(t))) = ws.next().await else { panic!("roster") };
    assert!(t.contains("roster"), "{t}");

    // It reconnects with the secret; the token is spent.
    let mut again = dial(port, None, Some(&device_secret)).await;
    assert!(matches!(answer(&mut again).await, HelloAnswer::Accepted { .. }));
    let mut reuse = dial(port, Some(&token), None).await;
    assert!(reason(answer(&mut reuse).await).contains("not valid"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deny_closes_the_device_and_spends_the_token() {
    let (host, port, mut desktop) = start().await;
    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let pairing_id = pairing_event(&mut desktop).await;

    let r = desktop.call(Call::DenyPairing { pairing_id }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    assert!(reason(answer(&mut ws).await).contains("denied"));
    assert!(devices::list(&host.host().ctx().db.lock().unwrap()).unwrap().is_empty());
    let mut reuse = dial(port, Some(&token), None).await;
    assert!(reason(answer(&mut reuse).await).contains("not valid"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_answer_times_out_and_spends_the_token() {
    let (host, port, mut desktop) = start().await;
    host.host().ctx().pairing.set_approval_timeout(Duration::from_millis(200));
    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let pairing_id = pairing_event(&mut desktop).await;

    assert!(reason(answer(&mut ws).await).contains("timed out"));
    // A late Approve finds nothing.
    let r = desktop.call(Call::ApprovePairing { pairing_id }).await;
    let Outcome::Err(e) = r.outcome else { panic!("not found") };
    assert_eq!(e.code, ErrorCode::NotFound);
    assert!(devices::list(&host.host().ctx().db.lock().unwrap()).unwrap().is_empty());
    let mut reuse = dial(port, Some(&token), None).await;
    assert!(reason(answer(&mut reuse).await).contains("not valid"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_leaves_while_waiting_is_forgotten() {
    let (host, port, mut desktop) = start().await;
    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let pairing_id = pairing_event(&mut desktop).await;
    drop(ws);
    loop {
        if let Event::PairingEnded { pairing_id: p } = desktop.next_event().await {
            assert_eq!(p, pairing_id);
            break;
        }
    }
    assert!(host.host().ctx().pairing.pending().is_empty());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_cannot_approve_itself() {
    let (host, port, mut desktop) = start().await;
    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let _ = pairing_event(&mut desktop).await;
    // An already-paired device (second phone) tries Approve over the tailnet.
    let secret = "s3";
    {
        let db = host.host().ctx().db.lock().unwrap();
        let d = devices::PairedDevice {
            id: "d1".into(),
            name: "x".into(),
            stable_id: "nPHONE".into(),
            login: MAC.into(),
            secret_hash: devices::hash_secret(secret),
            paired_at: 1,
            last_seen: None,
        };
        devices::pair(&db, &d).unwrap();
    }
    let mut dev = dial(port, None, Some(secret)).await;
    assert!(matches!(answer(&mut dev).await, HelloAnswer::Accepted { .. }));
    let req = jait_proto::control::Request::new(1, Call::ApprovePairing { pairing_id: "x".into() });
    dev.send(Message::text(req.encode())).await.unwrap();
    loop {
        let Some(Ok(Message::Text(t))) = dev.next().await else { panic!("response") };
        if t.contains("\"response\"") {
            assert!(t.contains("local_only"), "{t}");
            break;
        }
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_never_sees_who_is_asking_to_pair() {
    let (host, port, mut desktop) = start().await;
    // A paired device connected over the tailnet while another waits.
    {
        let db = host.host().ctx().db.lock().unwrap();
        let d = devices::PairedDevice {
            id: "d1".into(),
            name: "x".into(),
            stable_id: "nPHONE".into(),
            login: MAC.into(),
            secret_hash: devices::hash_secret("s3"),
            paired_at: 1,
            last_seen: None,
        };
        devices::pair(&db, &d).unwrap();
    }
    let mut dev = dial(port, None, Some("s3")).await;
    assert!(matches!(answer(&mut dev).await, HelloAnswer::Accepted { .. }));
    let (info, _rx) = host.host().ctx().pairing.hold("n", "l");
    host.host().ctx().broadcast(Event::Pairing {
        pairing_id: info.pairing_id,
        node_name: "n".into(),
        login: "l".into(),
    });
    host.host().ctx().broadcast(Event::DevicesChanged {});
    // The device sees the later event but never the Pairing one before it.
    loop {
        let Some(Ok(Message::Text(t))) = dev.next().await else { panic!("frame") };
        assert!(!t.contains("\"pairing\""), "leaked: {t}");
        if t.contains("devices_changed") {
            break;
        }
    }
    let _ = &mut desktop;
    host.shutdown().await;
}

async fn pair_and_read_host_id(register: bool) -> Option<String> {
    let (host, port, mut desktop) = start().await;
    if register {
        let db = host.host().ctx().db.lock().unwrap();
        let reg = jait_host::store::rails::Registration {
            host_id: "host-7".into(),
            token: "t".into(),
            base_url: "http://x".into(),
        };
        jait_host::store::rails::set(&db, &reg).unwrap();
    }
    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let pairing_id = pairing_event(&mut desktop).await;
    let r = desktop.call(Call::ApprovePairing { pairing_id }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    let HelloAnswer::Paired { host_id, .. } = answer(&mut ws).await else { panic!("paired") };
    host.shutdown().await;
    host_id
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_answer_carries_the_rails_host_id_when_registered() {
    assert_eq!(pair_and_read_host_id(true).await.as_deref(), Some("host-7"));
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_answer_has_no_host_id_when_unregistered() {
    assert_eq!(pair_and_read_host_id(false).await, None);
}
