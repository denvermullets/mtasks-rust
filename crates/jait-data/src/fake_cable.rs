//! A loopback fake of Rails' ActionCable endpoint (`/cable`), for tests of the
//! Live connection (this crate's and `jait-ffi`'s). Behind the `fake-rails`
//! feature, like [`crate::fake_rails`], so the shipped library carries none of it.
//!
//! It speaks what the phone needs: the handshake (recording `Authorization`
//! and `Origin`, optionally refusing with 401), `{"type":"welcome"}`,
//! `subscribe` answered with `confirm_subscription` (or `reject_subscription`),
//! `ping` frames, and broadcasts wrapped as `{"identifier":..,"message":..}`.
//!
//! Like `FakeRails` it is driven from plain (non-async) test code: it runs its
//! own thread and runtime. `base_url()` is `http://127.0.0.1:<port>`, which is
//! what the core's credentials take. It does not serve the REST API itself; a test
//! that also needs Rails runs a `FakeRails` and calls `serve_rest_from`, which
//! forwards plain HTTP so one base URL serves both.
//!
//! ```ignore
//! let cable = FakeCable::start();
//! cable.require_token("secret");           // anything else gets a 401
//! // ... start the Live connection at cable.base_url() ...
//! assert!(eventually(Duration::from_secs(5), || cable.subscribe_identifiers().len() == 1));
//! cable.broadcast(json!({ "type": "notification", "id": 5 }));
//! ```

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http;
use tokio_tungstenite::tungstenite::Message;

/// What the fake saw at one handshake (accepted or refused).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handshake {
    pub path: String,
    pub authorization: Option<String>,
    pub origin: Option<String>,
    /// When the handshake arrived (for asserting backoff gaps).
    pub at: Instant,
}

enum Out {
    Text(String),
    Drop,
}

#[derive(Default)]
struct State {
    required_token: Option<String>,
    reject_subscriptions: bool,
    /// Refuse (503) this many more handshakes, then accept again.
    refuse_handshakes: usize,
    /// Send `{"type":"ping"}` on each new socket at this interval.
    ping_every: Option<Duration>,
    handshakes: Vec<Handshake>,
    subscribes: Vec<String>,
    open: Vec<(u64, UnboundedSender<Out>)>,
    next_id: u64,
    /// `host:port` that plain (non-WebSocket) requests are forwarded to.
    rest_backend: Option<String>,
}

pub struct FakeCable {
    base_url: String,
    state: Arc<Mutex<State>>,
}

impl FakeCable {
    pub fn start() -> Self {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake cable");
        std_listener.set_nonblocking(true).unwrap();
        let base_url = format!("http://{}", std_listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let listener = TcpListener::from_std(std_listener).unwrap();
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve(stream, Arc::clone(&shared)));
                }
            });
        });
        Self { base_url, state }
    }

    /// `http://127.0.0.1:<port>`: give this to the core as the Rails base URL.
    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }

    /// Forward every plain HTTP request (anything that is not a WebSocket
    /// upgrade) to `rails`, so one base URL serves both `/cable` and the REST
    /// API, as the real Rails does and as the core (which has one base URL)
    /// needs. Give `base_url()` of this fake to the core.
    pub fn serve_rest_from(&self, rails: &crate::fake_rails::FakeRails) {
        let addr = rails.base_url().trim_start_matches("http://").to_string();
        self.state.lock().unwrap().rest_backend = Some(addr);
    }

    /// Refuse every handshake whose `Authorization` is not `Bearer <token>` with a 401.
    pub fn require_token(&self, token: &str) {
        self.state.lock().unwrap().required_token = Some(token.to_string());
    }

    /// Answer `subscribe` with `reject_subscription` instead of confirming it.
    pub fn reject_subscriptions(&self, on: bool) {
        self.state.lock().unwrap().reject_subscriptions = on;
    }

    /// Refuse the next `n` handshakes with a 503 (a server that is down), then
    /// accept again. They are recorded in [`FakeCable::handshakes`].
    pub fn refuse_handshakes(&self, n: usize) {
        self.state.lock().unwrap().refuse_handshakes = n;
    }

    /// Ping every new socket every `every` (ActionCable beats every 3 s), or
    /// with `None` stay silent, which is the default: a mute server, for the
    /// missed-ping watchdog. Applies to sockets opened after the call.
    pub fn ping_every(&self, every: Option<Duration>) {
        self.state.lock().unwrap().ping_every = every;
    }

    /// Every handshake so far, oldest first (refused ones included).
    pub fn handshakes(&self) -> Vec<Handshake> {
        self.state.lock().unwrap().handshakes.clone()
    }

    /// The `identifier` of every `subscribe` command received, oldest first.
    pub fn subscribe_identifiers(&self) -> Vec<String> {
        self.state.lock().unwrap().subscribes.clone()
    }

    /// Sockets currently open.
    pub fn open_connections(&self) -> usize {
        self.state.lock().unwrap().open.len()
    }

    /// Broadcast `message` on the `LiveChannel` to every open socket.
    pub fn broadcast(&self, message: Value) {
        let frame = json!({ "identifier": json!({ "channel": "LiveChannel" }).to_string(), "message": message });
        self.send_all(|| Out::Text(frame.to_string()));
    }

    /// Send ActionCable's `{"type":"ping"}` to every open socket.
    pub fn send_ping(&self) {
        let frame = json!({ "type": "ping", "message": 0 });
        self.send_all(|| Out::Text(frame.to_string()));
    }

    /// Send `{"type":"disconnect","reason":..,"reconnect":..}`, as Rails does on
    /// a rejected or revoked connection, then close the socket.
    pub fn disconnect(&self, reason: &str, reconnect: bool) {
        let frame = json!({ "type": "disconnect", "reason": reason, "reconnect": reconnect });
        self.send_all(|| Out::Text(frame.to_string()));
        self.send_all(|| Out::Drop);
    }

    /// Close every open socket without a word (a network drop).
    pub fn drop_connections(&self) {
        self.send_all(|| Out::Drop);
    }

    fn send_all(&self, frame: impl Fn() -> Out) {
        for (_, tx) in &self.state.lock().unwrap().open {
            let _ = tx.send(frame());
        }
    }
}

/// Poll `cond` every 10 ms until it holds or `timeout` passes. For sync tests
/// waiting on the other side of a socket.
pub fn eventually(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

async fn serve(mut stream: tokio::net::TcpStream, state: Arc<Mutex<State>>) {
    let backend = state.lock().unwrap().rest_backend.clone();
    if let Some(backend) = backend {
        let mut head = [0u8; 2048];
        let n = stream.peek(&mut head).await.unwrap_or(0);
        let text = String::from_utf8_lossy(&head[..n]).to_ascii_lowercase();
        if !text.contains("upgrade: websocket") {
            if let Ok(mut upstream) = tokio::net::TcpStream::connect(backend).await {
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
            }
            return;
        }
    }
    let st = Arc::clone(&state);
    let callback = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let hs = Handshake { path: req.uri().path().to_string(), authorization: header("authorization"), origin: header("origin"), at: Instant::now() };
        let mut s = st.lock().unwrap();
        s.handshakes.push(hs.clone());
        if s.refuse_handshakes > 0 {
            s.refuse_handshakes -= 1;
            let mut r = ErrorResponse::new(Some("unavailable".to_string()));
            *r.status_mut() = http::StatusCode::SERVICE_UNAVAILABLE;
            return Err(r);
        }
        let refused = s.required_token.as_ref().is_some_and(|t| hs.authorization.as_deref() != Some(format!("Bearer {t}").as_str()));
        if refused {
            let mut r = ErrorResponse::new(Some("unauthorized".to_string()));
            *r.status_mut() = http::StatusCode::UNAUTHORIZED;
            return Err(r);
        }
        Ok(resp)
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await else { return };

    let (tx, mut rx) = unbounded_channel();
    let id = {
        let mut s = state.lock().unwrap();
        s.next_id += 1;
        let id = s.next_id;
        s.open.push((id, tx));
        id
    };
    let _ = ws.send(Message::text(json!({ "type": "welcome" }).to_string())).await;
    let ping_every = state.lock().unwrap().ping_every;
    let mut beat = tokio::time::interval(ping_every.unwrap_or(Duration::from_secs(3600)));
    beat.tick().await; // the first tick is immediate
    loop {
        tokio::select! {
            _ = beat.tick(), if ping_every.is_some() => {
                let ping = json!({ "type": "ping", "message": 0 }).to_string();
                if ws.send(Message::text(ping)).await.is_err() { break }
            }
            out = rx.recv() => match out {
                Some(Out::Text(t)) => { if ws.send(Message::text(t)).await.is_err() { break } }
                Some(Out::Drop) | None => break,
            },
            frame = ws.next() => match frame {
                Some(Ok(Message::Text(t))) => {
                    let Ok(v) = serde_json::from_str::<Value>(t.as_str()) else { continue };
                    if v.get("command").and_then(Value::as_str) != Some("subscribe") { continue }
                    let identifier = v.get("identifier").and_then(Value::as_str).unwrap_or("").to_string();
                    let reject = {
                        let mut s = state.lock().unwrap();
                        s.subscribes.push(identifier.clone());
                        s.reject_subscriptions
                    };
                    let kind = if reject { "reject_subscription" } else { "confirm_subscription" };
                    let reply = json!({ "type": kind, "identifier": identifier }).to_string();
                    if ws.send(Message::text(reply)).await.is_err() { break }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    state.lock().unwrap().open.retain(|(i, _)| *i != id);
    let _ = ws.close(None).await;
}
