//! Every way the Host refuses a client carries a machine-readable `code`, so a
//! phone never matches English text (ADR 0022, JRAN-141).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_host::admission::WhoIs;
use jait_host::store::devices::{self, PairedDevice};
use jait_host::tailnet::{TailStatus, Tailscale, WhoIsError};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, Event, Outcome, TailnetState};
use jait_proto::hello::{Hello, HelloAnswer, ProtocolVersion, RefuseCode};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

const MAC: &str = "me@example.com";

#[derive(Default)]
struct Fake {
    nodes: Mutex<HashMap<IpAddr, WhoIs>>,
    login: Mutex<Option<String>>,
}

impl Tailscale for Fake {
    fn status(&self) -> Option<TailStatus> {
        let login = self.login.lock().unwrap().clone().unwrap_or(MAC.into());
        Some(TailStatus { address: "mac.tail1.ts.net".into(), login: Some(login) })
    }
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        self.nodes.lock().unwrap().get(&ip).cloned().ok_or(WhoIsError::NotFound)
    }
    fn serve(&self, _: u16) -> Result<(), String> {
        Ok(())
    }
    fn unserve(&self, _: u16) {}
}

fn node(f: &Fake, ip: &str, stable: &str, login: &str, tagged: bool, shared_in: bool) {
    f.nodes.lock().unwrap().insert(
        ip.parse().unwrap(),
        WhoIs { login: login.into(), stable_id: stable.into(), tagged, shared_in, node_name: format!("node-{stable}") },
    );
}

async fn start() -> (TestHost, u16, Arc<Fake>) {
    let f = Arc::new(Fake::default());
    node(&f, "100.64.0.7", "nPHONE", MAC, false, false);
    node(&f, "100.64.0.8", "nOTHER", MAC, false, false);
    node(&f, "100.64.0.9", "nTAGGED", MAC, true, false);
    node(&f, "100.64.0.10", "nPHONE", "you@example.com", false, false);
    node(&f, "100.64.0.11", "nSHARED", MAC, false, true);
    let host = TestHost::start_with(Some(f.clone()));
    {
        let db = host.host().ctx().db.lock().unwrap();
        let d = PairedDevice {
            id: "d1".into(),
            name: "phone".into(),
            stable_id: "nPHONE".into(),
            login: MAC.into(),
            secret_hash: devices::hash_secret("s3cret"),
            paired_at: 1,
            last_seen: None,
        };
        devices::pair(&db, &d).unwrap();
    }
    let port = loop {
        if let TailnetState::Ready { port, .. } = host.host().ctx().tailnet.state() {
            break port;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (host, port, f)
}

type Ws = WebSocketStream<TcpStream>;

async fn dial(port: u16, ip: &str, kind: ClientKind, token: Option<&str>, secret: Option<&str>) -> Ws {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!("ws://127.0.0.1:{port}/").into_client_request().unwrap();
    req.headers_mut().insert("x-forwarded-for", ip.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(req, stream).await.unwrap();
    let mut hello = Hello::new(kind);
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

async fn code_of(port: u16, ip: &str, kind: ClientKind, token: Option<&str>, secret: Option<&str>) -> RefuseCode {
    let mut ws = dial(port, ip, kind, token, secret).await;
    match answer(&mut ws).await {
        HelloAnswer::Refused { code, reason, .. } => {
            assert!(!reason.is_empty(), "reason stays as display text");
            code
        }
        other => panic!("expected refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn admission_refusals_carry_their_code() {
    let (host, port, _) = start().await;
    let d = ClientKind::Device;
    assert_eq!(code_of(port, "100.64.0.7", d, None, Some("nope")).await, RefuseCode::UnknownSecret);
    assert_eq!(code_of(port, "100.64.0.7", d, None, None).await, RefuseCode::NothingPresented);
    assert_eq!(code_of(port, "100.64.0.8", d, None, Some("s3cret")).await, RefuseCode::WrongNode);
    assert_eq!(code_of(port, "100.64.0.9", d, None, Some("s3cret")).await, RefuseCode::Tagged);
    assert_eq!(code_of(port, "100.64.0.11", d, None, Some("s3cret")).await, RefuseCode::SharedIn);
    assert_eq!(code_of(port, "100.64.0.10", d, None, Some("s3cret")).await, RefuseCode::DifferentLogin);
    assert_eq!(code_of(port, "100.64.0.7", d, Some("bogus"), None).await, RefuseCode::UnknownToken);
    assert_eq!(
        code_of(port, "100.64.0.7", ClientKind::Desktop, None, Some("s3cret")).await,
        RefuseCode::NotADevice
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_token_carries_its_code() {
    let (host, port, _) = start().await;
    let d = ClientKind::Device;
    let token = host.host().ctx().pairing.begin().token;
    // First use spends it (the device then waits for approval; drop it).
    let mut ws = dial(port, "100.64.0.7", d, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    drop(ws);
    let again = code_of(port, "100.64.0.7", d, Some(&token), None).await;
    assert!(matches!(again, RefuseCode::TokenUsed | RefuseCode::UnknownToken), "{again:?}");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_change_refuses_with_pairing_void() {
    let (host, port, fake) = start().await;
    *fake.login.lock().unwrap() = Some("new@example.com".into());
    let c = code_of(port, "100.64.0.7", ClientKind::Device, None, Some("s3cret")).await;
    assert_eq!(c, RefuseCode::PairingVoid);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deny_and_timeout_carry_their_codes() {
    let (host, port, _) = start().await;
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let d = ClientKind::Device;

    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, "100.64.0.7", d, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    let pairing_id = loop {
        if let Event::Pairing { pairing_id, .. } = desktop.next_event().await {
            break pairing_id;
        }
    };
    let r = desktop.call(Call::DenyPairing { pairing_id }).await;
    assert!(matches!(r.outcome, Outcome::Ok(_)), "{r:?}");
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Refused { code: RefuseCode::Denied, .. }));

    host.host().ctx().pairing.set_approval_timeout(Duration::from_millis(200));
    let token = host.host().ctx().pairing.begin().token;
    let mut ws = dial(port, "100.64.0.7", d, Some(&token), None).await;
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Pending { .. }));
    assert!(matches!(answer(&mut ws).await, HelloAnswer::Refused { code: RefuseCode::ApprovalTimedOut, .. }));
    host.shutdown().await;
}

#[tokio::test]
async fn an_unsupported_version_carries_its_code() {
    let host = TestHost::start();
    let mut c = TestClient::connect(host.socket_path()).await;
    let mut hello = Hello::new(ClientKind::Device);
    hello.version = ProtocolVersion { major: ProtocolVersion::CURRENT.major + 5, minor: 0 };
    assert!(matches!(
        c.hello(hello).await,
        HelloAnswer::Refused { code: RefuseCode::UnsupportedVersion, .. }
    ));
    host.shutdown().await;
}
