//! A small in-process fake of the Rails API, for tests that run a real sync
//! cycle (this crate's own, and `jait-ffi`'s later). Behind the `fake-rails`
//! feature, so the shipped library carries none of it.
//!
//! It is a plain `std` TCP server on `127.0.0.1:<free port>`, one thread per
//! connection, `Connection: close`. Routes match on method and path (query
//! strings are ignored for matching, but recorded). A `GET` nobody registered
//! answers `200 []`, which is what an empty list endpoint looks like to the
//! sync; any other unregistered request answers `404`. Every request is
//! recorded so a test can assert what the app sent.
//!
//! ```ignore
//! let rails = FakeRails::start();
//! rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR" }]));
//! let client = rails.client();
//! ```

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::api::ApiClient;

/// What the fake answers.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    pub fn ok(body: Value) -> Self {
        Self { status: 200, body }
    }
}

/// One request the fake received.
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub method: String,
    /// Path without the query string, e.g. `/api/v1/teams/5/issues`.
    pub path: String,
    pub query: String,
    /// The JSON body, when the request had one.
    pub body: Option<Value>,
    /// The `If-None-Match` header, when the request had one.
    pub if_none_match: Option<String>,
}

type Handler = Box<dyn Fn(&Recorded) -> Reply + Send + Sync>;

struct Route {
    method: String,
    path: String,
    handler: Handler,
}

#[derive(Default)]
struct State {
    routes: Vec<Route>,
    requests: Vec<Recorded>,
    /// `GET` path -> the ETag its 200 carries; a request whose `If-None-Match`
    /// equals it gets a bodiless 304 instead.
    etags: std::collections::HashMap<String, String>,
}

/// A running fake Rails. Dropping it leaves the listener thread parked until
/// the test process exits; each test gets its own port.
pub struct FakeRails {
    base_url: String,
    state: Arc<Mutex<State>>,
}

impl FakeRails {
    /// Start a fake that knows `GET /api/v1/me` (user 7, read and write scope)
    /// and a `GET /api/v1/teams` with no teams.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake rails");
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&shared);
                std::thread::spawn(move || serve(stream, &shared));
            }
        });
        let rails = Self { base_url, state };
        rails.json("GET", "/api/v1/me", me(&["read", "write"]));
        rails.json("GET", "/api/v1/teams", json!([]));
        rails
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// A client for this fake, with a token that is not checked.
    pub fn client(&self) -> ApiClient {
        ApiClient::new(&self.base_url, "fake-token").expect("fake client")
    }

    /// Answer `method path` with `200` and `body`, replacing an earlier route.
    pub fn json(&self, method: &str, path: &str, body: Value) {
        self.on(method, path, move |_| Reply::ok(body.clone()));
    }

    /// Answer `method path` with `handler`, replacing an earlier route.
    pub fn on(
        &self,
        method: &str,
        path: &str,
        handler: impl Fn(&Recorded) -> Reply + Send + Sync + 'static,
    ) {
        let mut s = self.state.lock().unwrap();
        s.routes.retain(|r| !(r.method == method && r.path == path));
        s.routes.push(Route {
            method: method.into(),
            path: path.into(),
            handler: Box::new(handler),
        });
    }

    /// Make `GET path` carry `ETag: etag` and answer `304 Not Modified` to a
    /// request whose `If-None-Match` is that same tag.
    pub fn set_etag(&self, path: &str, etag: &str) {
        self.state.lock().unwrap().etags.insert(path.into(), etag.into());
    }

    /// Make `GET /api/v1/me` report a token with exactly these scopes.
    pub fn set_scopes(&self, scopes: &[&str]) {
        self.json("GET", "/api/v1/me", me(scopes));
    }

    /// Every request received so far, oldest first.
    pub fn requests(&self) -> Vec<Recorded> {
        self.state.lock().unwrap().requests.clone()
    }

    /// The requests with `method` and `path`.
    pub fn requests_to(&self, method: &str, path: &str) -> Vec<Recorded> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == method && r.path == path)
            .collect()
    }
}

fn me(scopes: &[&str]) -> Value {
    json!({
        "id": 7, "name": "Fake User", "email": "fake@example.com",
        "token": { "name": "fake", "scopes": scopes }
    })
}

fn serve(mut stream: TcpStream, state: &Mutex<State>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some(req) = read_request(&mut stream) else {
        return;
    };
    let (reply, etag) = {
        let mut s = state.lock().unwrap();
        s.requests.push(req.clone());
        let etag = if req.method == "GET" { s.etags.get(&req.path).cloned() } else { None };
        if etag.is_some() && req.if_none_match == etag {
            let head = "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes());
            return;
        }
        let hit = s
            .routes
            .iter()
            .find(|r| r.method == req.method && r.path == req.path);
        let reply = match hit {
            Some(r) => (r.handler)(&req),
            None if req.method == "GET" => Reply::ok(json!([])),
            None => Reply {
                status: 404,
                body: json!({ "error": "not found" }),
            },
        };
        (reply, etag)
    };
    let etag = etag.map(|t| format!("ETag: {t}\r\n")).unwrap_or_default();
    let body = reply.body.to_string();
    // Cursor endpoints send the server clock; the Activity feeds need it to page.
    let clock = if req.path.ends_with("/activity") { "X-Server-Time: 2026-12-09T10:00:00.000Z\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\n{clock}{etag}Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.status,
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn read_request(stream: &mut TcpStream) -> Option<Recorded> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let length = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buf.len() < header_end + length {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let if_none_match = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
        .map(|(_, v)| v.trim().to_string());
    let body = serde_json::from_slice(&buf[header_end..]).ok();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    Some(Recorded {
        method,
        path: path.to_string(),
        query: query.to_string(),
        body,
        if_none_match,
    })
}
