//! Seam 1 for Host tests: an in-process Host on a temp data dir and socket, plus
//! a real WebSocket client that speaks the protocol. Not for production use.
//!
//! ```ignore
//! let host = TestHost::start();
//! let mut client = TestClient::connect_as(&host, ClientKind::Desktop).await;
//! let resp = client.call(Call::List).await;
//! host.shutdown().await;
//! ```
//!
//! Every wait has a timeout (`TIMEOUT`) and panics with a clear message, so a
//! broken Host fails a test instead of hanging it.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_proto::control::{
    Call, ClientKind, Decoded, Event, Request, RequestId, Response, ServerMessage,
};
use jait_proto::hello::{Hello, HelloAnswer};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use crate::host::Host;
use crate::store::DataDir;

/// How long any single wait in this module lasts before the test fails.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// A Host on a fresh temp data dir (removed on drop).
pub struct TestHost {
    host: Option<Host>,
    dir: PathBuf,
}

impl TestHost {
    /// Start a Host. Call inside a tokio runtime (`#[tokio::test]`).
    pub fn start() -> TestHost {
        Self::start_with(None)
    }

    /// Start a Host whose tailnet uses `backend` on a free localhost port
    /// (`None`: tailnet unconfigured). Never runs the real Tailscale CLI.
    pub fn start_with(tailnet: Option<std::sync::Arc<dyn crate::tailnet::Tailscale>>) -> TestHost {
        static N: AtomicU32 = AtomicU32::new(0);
        // Short path: unix socket paths are limited to ~100 bytes.
        let dir = std::env::temp_dir()
            .join(format!("jh-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let host = Host::start_with(DataDir::at(&dir), tailnet.map(|b| (b, 0))).expect("start test host");
        // Tests never start the person's login shell.
        host.ctx().live.set_program(Some(("/bin/sh".into(), vec![])));
        TestHost { host: Some(host), dir }
    }

    pub fn host(&self) -> &Host {
        self.host.as_ref().expect("host running")
    }

    pub fn socket_path(&self) -> &Path {
        self.host().socket_path()
    }

    pub fn data_dir(&self) -> &Path {
        &self.dir
    }

    /// Stop the Host and wait for every connection to close.
    pub async fn shutdown(mut self) {
        if let Some(host) = self.host.take() {
            host.shutdown().await;
        }
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        drop(self.host.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A protocol client. Frames that arrive while waiting for something else are
/// kept (responses by id, events and binary frames in order), so tests can
/// await them in any order.
pub struct TestClient {
    ws: WebSocketStream<UnixStream>,
    next_id: RequestId,
    responses: HashMap<RequestId, Response>,
    events: VecDeque<Event>,
    binary: VecDeque<Vec<u8>>,
    closed: Option<String>,
}

enum Frame {
    Text(String),
    Closed,
    Binary,
}

impl TestClient {
    /// Connect (WebSocket upgrade only; no `hello` yet).
    pub async fn connect(socket: &Path) -> TestClient {
        let stream = UnixStream::connect(socket).await.expect("connect to host socket");
        let (ws, _) = tokio_tungstenite::client_async("ws://host/", stream)
            .await
            .expect("websocket handshake");
        TestClient {
            ws,
            next_id: 1,
            responses: HashMap::new(),
            events: VecDeque::new(),
            binary: VecDeque::new(),
            closed: None,
        }
    }

    /// Connect and complete an accepted `hello` as `kind`.
    pub async fn connect_as(host: &TestHost, kind: ClientKind) -> TestClient {
        let mut c = TestClient::connect(host.socket_path()).await;
        match c.hello(Hello::new(kind)).await {
            HelloAnswer::Accepted { .. } => c,
            other => panic!("hello not accepted: {other:?}"),
        }
    }

    /// Send a `hello` and return the Host's answer.
    pub async fn hello(&mut self, hello: Hello) -> HelloAnswer {
        self.send_text(serde_json::to_string(&hello).unwrap()).await;
        match self.read_frame().await {
            Frame::Text(t) => serde_json::from_str(&t).expect("hello answer is JSON"),
            Frame::Binary => panic!("binary frame before hello answer"),
            Frame::Closed => panic!("closed before hello answer: {:?}", self.closed),
        }
    }

    pub async fn send_text(&mut self, text: String) {
        self.ws.send(Message::text(text)).await.expect("send text frame");
    }

    pub async fn send_binary(&mut self, bytes: Vec<u8>) {
        self.ws.send(Message::binary(bytes)).await.expect("send binary frame");
    }

    /// Send a call without waiting; pair with [`TestClient::response`].
    pub async fn send(&mut self, call: Call) -> RequestId {
        let id = self.next_id;
        self.next_id += 1;
        self.send_text(Request::new(id, call).encode()).await;
        id
    }

    /// Send a call and await its response.
    pub async fn call(&mut self, call: Call) -> Response {
        let id = self.send(call).await;
        self.response(id).await
    }

    /// Await the response to request `id`.
    pub async fn response(&mut self, id: RequestId) -> Response {
        loop {
            if let Some(r) = self.responses.remove(&id) {
                return r;
            }
            self.pump().await;
        }
    }

    /// Await the next pushed event.
    pub async fn next_event(&mut self) -> Event {
        loop {
            if let Some(e) = self.events.pop_front() {
                return e;
            }
            self.pump().await;
        }
    }

    /// The next event if one arrives within `wait`, else `None` (for "no event" asserts).
    pub async fn event_within(&mut self, wait: Duration) -> Option<Event> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(e) = self.events.pop_front() {
                return Some(e);
            }
            match tokio::time::timeout_at(deadline, self.read_frame()).await {
                Ok(frame) => self.file(frame),
                Err(_) => return None,
            }
        }
    }

    /// Await the next binary stream frame.
    pub async fn next_binary(&mut self) -> Vec<u8> {
        loop {
            if let Some(b) = self.binary.pop_front() {
                return b;
            }
            self.pump().await;
        }
    }

    /// Await the Host closing the connection; returns the close reason.
    pub async fn expect_closed(&mut self) -> String {
        loop {
            if let Some(reason) = &self.closed {
                return reason.clone();
            }
            self.pump().await;
        }
    }

    /// Read one frame (with timeout) and file it.
    async fn pump(&mut self) {
        let frame = self.read_frame().await;
        self.file(frame);
    }

    fn file(&mut self, frame: Frame) {
        match frame {
            Frame::Closed | Frame::Binary => {}
            Frame::Text(text) => match ServerMessage::decode(&text) {
                Ok(Decoded::Message(ServerMessage::Response(r))) => {
                    self.responses.insert(r.id, r);
                }
                Ok(Decoded::Message(ServerMessage::Event(e))) => self.events.push_back(e),
                Ok(Decoded::Ignore) => {}
                Err(e) => panic!("undecodable host frame {text:?}: {e}"),
            },
        }
    }

    /// One text frame, or `Closed` once the Host closed (binary frames are queued).
    async fn read_frame(&mut self) -> Frame {
        if self.closed.is_some() {
            return Frame::Closed;
        }
        loop {
            let next = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a host frame");
            match next {
                Some(Ok(Message::Text(t))) => return Frame::Text(t.as_str().to_string()),
                Some(Ok(Message::Binary(b))) => {
                    self.binary.push_back(b.to_vec());
                    return Frame::Binary;
                }
                Some(Ok(Message::Close(frame))) => {
                    self.closed = Some(frame.map(|f| f.reason.to_string()).unwrap_or_default());
                    return Frame::Closed;
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => {
                    self.closed = Some(String::new());
                    return Frame::Closed;
                }
            }
        }
    }
}
