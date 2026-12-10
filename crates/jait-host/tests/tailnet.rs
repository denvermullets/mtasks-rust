//! The tailnet listener (JRST-850) against a fake Tailscale: never the real CLI,
//! never the machine's Serve config.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use jait_host::admission::WhoIs;
use jait_host::tailnet::{self, TailStatus, Tailscale, WhoIsError};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, TailnetResult, TailnetState};
use jait_proto::hello::{Hello, HelloAnswer};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

#[derive(Default)]
struct Fake {
    running: Mutex<bool>,
    nodes: Mutex<HashMap<IpAddr, WhoIs>>,
    served: Mutex<Vec<u16>>,
    unserved: Mutex<Vec<u16>>,
}

impl Tailscale for Fake {
    fn status(&self) -> Option<TailStatus> {
        (*self.running.lock().unwrap())
            .then(|| TailStatus { address: "mac.tail1.ts.net".into(), login: Some("me@example.com".into()) })
    }
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        self.nodes.lock().unwrap().get(&ip).cloned().ok_or(WhoIsError::NotFound)
    }
    fn serve(&self, port: u16) -> Result<(), String> {
        self.served.lock().unwrap().push(port);
        Ok(())
    }
    fn unserve(&self, port: u16) {
        self.unserved.lock().unwrap().push(port);
    }
}

fn phone() -> (IpAddr, WhoIs) {
    (
        "100.64.0.7".parse().unwrap(),
        WhoIs { login: "me@example.com".into(), stable_id: "nPHONE".into(), tagged: false, shared_in: false, node_name: "phone".into() },
    )
}

fn fake(running: bool) -> Arc<Fake> {
    let f = Arc::new(Fake::default());
    *f.running.lock().unwrap() = running;
    let (ip, who) = phone();
    f.nodes.lock().unwrap().insert(ip, who);
    f
}

async fn wait_state(host: &TestHost, want: impl Fn(&TailnetState) -> bool) -> TailnetState {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let s = host.host().ctx().tailnet.state();
        if want(&s) {
            return s;
        }
        assert!(Instant::now() < end, "tailnet never reached the state, stuck at {s:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Connect to the loopback port the way Serve would, optionally with its header.
async fn dial(
    port: u16,
    forwarded_for: Option<&str>,
) -> Result<tokio_tungstenite::WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
    if let Some(v) = forwarded_for {
        req.headers_mut().insert("x-forwarded-for", v.parse().unwrap());
    }
    tokio_tungstenite::client_async(req, stream).await.map(|(ws, _)| ws)
}

async fn ready_port(host: &TestHost) -> u16 {
    match wait_state(host, |s| matches!(s, TailnetState::Ready { .. })).await {
        TailnetState::Ready { port, .. } => port,
        _ => unreachable!(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ready_publishes_our_port_through_serve_on_loopback() {
    let f = fake(true);
    let host = TestHost::start_with(Some(f.clone()));
    let port = ready_port(&host).await;
    assert_eq!(*f.served.lock().unwrap(), vec![port]);
    assert_eq!(
        host.host().ctx().tailnet.state(),
        TailnetState::Ready { address: "mac.tail1.ts.net".into(), port }
    );
    host.shutdown().await;
    assert_eq!(*f.unserved.lock().unwrap(), vec![port], "only our own Serve entry is removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_serve_connection_reaches_hello_with_its_identity() {
    let f = fake(true);
    let host = TestHost::start_with(Some(f));
    let port = ready_port(&host).await;
    let mut ws = dial(port, Some("100.64.0.7")).await.expect("through serve");
    ws.send(Message::text(serde_json::to_string(&Hello::new(ClientKind::Device)).unwrap())).await.unwrap();
    let Message::Text(text) = ws.next().await.unwrap().unwrap() else { panic!("expected text") };
    // Identity reached admission as a tailnet origin; device auth itself is JRST-851,
    // so until then the Host refuses rather than admitting a tailnet peer.
    match serde_json::from_str::<HelloAnswer>(text.as_str()).unwrap() {
        HelloAnswer::Refused { reason, .. } => assert!(reason.contains("not paired"), "{reason}"),
        other => panic!("expected refusal, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn handshake_returns_the_whois_identity() {
    let f = fake(true);
    let backend: Arc<dyn Tailscale> = f;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (s, peer) = listener.accept().await.unwrap();
        tailnet::handshake(s, peer.ip(), &backend).await.map(|(_, who)| who)
    });
    // The first entry is client-supplied (forged); Serve's own entry is last.
    let _client = dial(port, Some("100.64.0.1, 100.64.0.7")).await.unwrap();
    assert_eq!(server.await.unwrap(), Some(phone().1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_localhost_connection_without_serve_is_refused() {
    let host = TestHost::start_with(Some(fake(true)));
    let port = ready_port(&host).await;
    assert!(dial(port, None).await.is_err(), "no X-Forwarded-For: refused at the upgrade");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_header_that_whois_does_not_know_is_closed() {
    let host = TestHost::start_with(Some(fake(true)));
    let port = ready_port(&host).await;
    for forged in ["127.0.0.1", "203.0.113.9"] {
        match dial(port, Some(forged)).await {
            Err(_) => {}
            Ok(mut ws) => {
                let _ = ws.send(Message::text("{}")).await;
                let next = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("closed");
                assert!(!matches!(next, Some(Ok(Message::Text(_)))), "no hello answer for {forged}");
            }
        }
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_tailscale_the_local_socket_still_serves_and_the_state_says_unavailable() {
    let f = fake(false);
    let host = TestHost::start_with(Some(f.clone()));
    let state = wait_state(&host, |s| matches!(s, TailnetState::Unavailable { .. })).await;
    assert!(matches!(state, TailnetState::Unavailable { ref reason } if reason.contains("Tailscale")));
    assert!(f.served.lock().unwrap().is_empty(), "nothing published while Tailscale is down");

    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = c.call(Call::Tailnet).await.result_as::<TailnetResult>().unwrap();
    assert!(matches!(r.state, TailnetState::Unavailable { .. }));

    // Tailscale starts later: asking again brings the listener up, no Host restart.
    *f.running.lock().unwrap() = true;
    c.call(Call::Tailnet).await;
    ready_port(&host).await;
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_cannot_ask_for_tailnet_state() {
    let host = TestHost::start_with(Some(fake(true)));
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    let resp = c.call(Call::Tailnet).await;
    assert!(resp.result_as::<TailnetResult>().is_none());
    host.shutdown().await;
}
