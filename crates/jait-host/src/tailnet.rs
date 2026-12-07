//! The tailnet listener (JRST-850, ADR 0010).
//!
//! The Host listens on `127.0.0.1:<port>` only. The installed Tailscale app
//! publishes that port on the tailnet with `tailscale serve`, which terminates
//! TLS and proxies to us. Every proxied connection arrives from 127.0.0.1, so
//! the peer is identified from Serve's `X-Forwarded-For` header (trusted only
//! because we bind loopback behind Serve) and then looked up with
//! `tailscale whois`. We authorise on WhoIs, never on the `Tailscale-User-*`
//! headers (a tagged node has none, and a local client could forge them).
//!
//! Everything that touches Tailscale goes through the [`Tailscale`] trait so
//! tests never run the CLI or touch the machine's real Serve config. Serve
//! config is machine-global: we only ever set up and tear down our own port,
//! and never Funnel.

use std::net::{IpAddr, SocketAddr};
use std::process::Command;
use std::sync::{Arc, Mutex};

use jait_proto::control::{Event, TailnetState};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::WebSocketStream;

use crate::admission::WhoIs;
use crate::host::Ctx;
use crate::socket::{MAX_FRAME, MAX_MESSAGE};

/// The Tailscale app's CLI. The Homebrew `tailscale` on PATH talks to a
/// different (usually stopped) daemon, so never use it.
pub const TAILSCALE_APP_CLI: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";

/// The localhost port, and the HTTPS port Serve publishes it on. Debug builds
/// use their own so a dev Host never fights the installed one over a port.
pub const PORT: u16 = if cfg!(debug_assertions) { 47822 } else { 47821 };

/// Where a connection came from: the local socket, or the tailnet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The owner-only Unix socket (the desktop app).
    Local,
    /// Through Serve; the node WhoIs found.
    Tailnet(WhoIs),
}

/// What `tailscale status --json` says about this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailStatus {
    /// This Mac's tailnet DNS name, no trailing dot.
    pub address: String,
    /// The signed-in Tailscale login, when the output names it.
    pub login: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhoIsError {
    /// Tailscale does not know the address (not a tailnet peer).
    NotFound,
    /// The CLI could not run or its output was not understood.
    Failed(String),
}

/// Everything the Host needs from Tailscale. The real one shells to the app's
/// CLI (blocking: call from `spawn_blocking`); tests supply canned answers.
pub trait Tailscale: Send + Sync + 'static {
    /// `Some` only while Tailscale is running and signed in.
    fn status(&self) -> Option<TailStatus>;
    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError>;
    /// Publish `127.0.0.1:port` on the tailnet over HTTPS at `port`.
    fn serve(&self, port: u16) -> Result<(), String>;
    /// Remove our Serve entry for `port` (only ours).
    fn unserve(&self, port: u16);
}

/// The installed Tailscale app's CLI.
pub struct Cli;

impl Cli {
    /// The app binary picks CLI or GUI from its environment: without a
    /// terminal (launchd, or a child of an app opened from Finder) it tries to
    /// start the GUI and prints no JSON. `TAILSCALE_BE_CLI` forces the CLI
    /// (JRST-878).
    fn command(args: &[&str]) -> Command {
        let mut cmd = Command::new(TAILSCALE_APP_CLI);
        cmd.env("TAILSCALE_BE_CLI", "1").args(args);
        cmd
    }

    fn run(args: &[&str]) -> std::io::Result<std::process::Output> {
        Cli::command(args).output()
    }
}

impl Tailscale for Cli {
    fn status(&self) -> Option<TailStatus> {
        let out = Cli::run(&["status", "--json"]).ok()?;
        parse_status(&String::from_utf8_lossy(&out.stdout))
    }

    fn whois(&self, ip: IpAddr) -> Result<WhoIs, WhoIsError> {
        let out = Cli::run(&["whois", "--json", &ip.to_string()])
            .map_err(|e| WhoIsError::Failed(e.to_string()))?;
        if !out.status.success() {
            // Exit 1 "peer not found" for an address that is not on the tailnet.
            return Err(WhoIsError::NotFound);
        }
        parse_whois(&String::from_utf8_lossy(&out.stdout))
    }

    fn serve(&self, port: u16) -> Result<(), String> {
        let https = format!("--https={port}");
        let target = format!("http://127.0.0.1:{port}");
        let out = Cli::run(&["serve", "--bg", &https, &target]).map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    fn unserve(&self, port: u16) {
        let https = format!("--https={port}");
        let _ = Cli::run(&["serve", &https, "off"]);
    }
}

/// Parse `tailscale status --json`: `Some` only when the backend is Running
/// and this node has a DNS name.
pub fn parse_status(json: &str) -> Option<TailStatus> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v.get("BackendState")?.as_str()? != "Running" {
        return None;
    }
    let me = v.get("Self")?;
    let address = me.get("DNSName")?.as_str()?.trim_end_matches('.');
    if address.is_empty() {
        return None;
    }
    let login = me
        .get("UserID")
        .and_then(|id| id.as_u64())
        .and_then(|id| v.get("User")?.get(id.to_string())?.get("LoginName")?.as_str())
        .map(str::to_string);
    Some(TailStatus { address: address.to_string(), login })
}

/// Parse `tailscale whois --json <ip>`. Tags and Sharer are null or absent when unset.
pub fn parse_whois(json: &str) -> Result<WhoIs, WhoIsError> {
    let bad = |what: &str| WhoIsError::Failed(format!("whois output: {what}"));
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| bad("not JSON"))?;
    let node = v.get("Node").ok_or_else(|| bad("no Node"))?;
    let stable_id = node.get("StableID").and_then(|s| s.as_str()).unwrap_or("");
    if stable_id.is_empty() {
        return Err(bad("no StableID"));
    }
    let tagged = node.get("Tags").and_then(|t| t.as_array()).is_some_and(|t| !t.is_empty());
    let shared_in = match node.get("Sharer") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Number(n)) => n.as_u64() != Some(0),
        Some(serde_json::Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    };
    let login = v
        .get("UserProfile")
        .and_then(|u| u.get("LoginName"))
        .and_then(|l| l.as_str())
        .unwrap_or("")
        .to_string();
    let node_name = node
        .get("ComputedName")
        .and_then(|n| n.as_str())
        .filter(|n| !n.is_empty())
        .or_else(|| node.get("Hostinfo").and_then(|h| h.get("Hostname")).and_then(|n| n.as_str()))
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let dns = node.get("Name")?.as_str()?.trim_end_matches('.');
            dns.split('.').next().map(str::to_string)
        })
        .unwrap_or_default();
    Ok(WhoIs { login, stable_id: stable_id.to_string(), tagged, shared_in, node_name })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerRefused {
    /// The socket peer is not loopback: Serve is the only way in.
    NotLoopback,
    /// No `X-Forwarded-For`: a direct local connection, not through Serve.
    NoServeHeader,
    /// The header holds no usable tailnet address.
    BadHeader,
}

/// The tailnet address of the connecting device. `socket_peer` must be loopback
/// (Serve proxies from 127.0.0.1) and `forwarded_for` is the request's
/// `X-Forwarded-For`; the LAST entry is the one Serve saw, so it is the original
/// client whether Serve overwrites the header or appends to a client-supplied one
/// (earlier entries are client-controlled and ignored).
pub fn peer_ip(socket_peer: IpAddr, forwarded_for: Option<&str>) -> Result<IpAddr, PeerRefused> {
    if !socket_peer.is_loopback() {
        return Err(PeerRefused::NotLoopback);
    }
    let header = forwarded_for.ok_or(PeerRefused::NoServeHeader)?;
    let last = header.rsplit(',').next().unwrap_or("").trim();
    let ip: IpAddr = last.parse().map_err(|_| PeerRefused::BadHeader)?;
    // A forwarded loopback address is a local client pretending to be Serve.
    if ip.is_loopback() || ip.is_unspecified() {
        return Err(PeerRefused::BadHeader);
    }
    Ok(ip)
}

/// The tailnet state, shared with call handlers.
pub struct Tailnet {
    state: Mutex<TailnetState>,
    /// Wakes the bring-up task to try again (Tailscale may have started).
    retry: Notify,
    /// What `bring_up` uses; `None` = the tailnet is not configured (tests).
    backend: Mutex<Option<Arc<dyn Tailscale>>>,
}

impl Default for Tailnet {
    fn default() -> Self {
        Tailnet {
            state: Mutex::new(TailnetState::Unavailable { reason: "not configured".into() }),
            retry: Notify::new(),
            backend: Mutex::new(None),
        }
    }
}

impl Tailnet {
    pub fn state(&self) -> TailnetState {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Record `state`; returns true if it changed.
    fn set(&self, state: TailnetState) -> bool {
        let mut cur = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if *cur == state {
            return false;
        }
        *cur = state;
        true
    }

    /// Ask the bring-up task to try again. Only does anything while Unavailable.
    pub fn retry(&self) {
        if matches!(self.state(), TailnetState::Unavailable { .. }) {
            self.retry.notify_one();
        }
    }

    pub(crate) fn backend(&self) -> Option<Arc<dyn Tailscale>> {
        self.backend.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

fn publish(ctx: &Ctx, state: TailnetState) {
    if ctx.tailnet.set(state.clone()) {
        ctx.broadcast(Event::Tailnet { state });
    }
}

/// Start the tailnet task: bring the listener up, and while Tailscale is
/// unavailable wait (no timer) for a retry request. `port` 0 = any free port.
pub fn spawn(
    ctx: &Arc<Ctx>,
    backend: Arc<dyn Tailscale>,
    port: u16,
    stop: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    *ctx.tailnet.backend.lock().unwrap_or_else(|p| p.into_inner()) = Some(backend.clone());
    *ctx.tailnet.state.lock().unwrap_or_else(|p| p.into_inner()) = TailnetState::Starting;
    let ctx = ctx.clone();
    tokio::spawn(async move {
        let mut stop = stop;
        loop {
            match bring_up(&backend, port).await {
                Ok((listener, ready)) => {
                    publish(&ctx, ready);
                    accept_loop(listener, &ctx, &backend, stop.clone()).await;
                    return;
                }
                Err(reason) => publish(&ctx, TailnetState::Unavailable { reason }),
            }
            tokio::select! {
                _ = ctx.tailnet.retry.notified() => {}
                _ = stop.changed() => return,
            }
        }
    })
}

/// Check Tailscale, bind loopback, publish through Serve. `Err` = the reason
/// the tailnet is unavailable (the local socket is unaffected).
async fn bring_up(
    backend: &Arc<dyn Tailscale>,
    port: u16,
) -> Result<(TcpListener, TailnetState), String> {
    let b = backend.clone();
    let status = tokio::task::spawn_blocking(move || b.status())
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Tailscale is not running or not signed in")?;
    // Loopback only: never a public interface.
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .map_err(|e| format!("port {port} is not available: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let b = backend.clone();
    tokio::task::spawn_blocking(move || b.serve(port))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("tailscale serve failed: {e}"))?;
    Ok((listener, TailnetState::Ready { address: status.address, port }))
}

/// Remove our Serve entry (clean shutdown). Best effort.
pub async fn tear_down(ctx: &Ctx) {
    if let (Some(backend), TailnetState::Ready { port, .. }) = (ctx.tailnet.backend(), ctx.tailnet.state()) {
        let _ = tokio::task::spawn_blocking(move || backend.unserve(port)).await;
    }
}

async fn accept_loop(
    listener: TcpListener,
    ctx: &Arc<Ctx>,
    backend: &Arc<dyn Tailscale>,
    mut stop: watch::Receiver<bool>,
) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.changed() => break,
            accepted = listener.accept() => {
                let Ok((stream, peer)) = accepted else { continue };
                let (ctx, backend, stop) = (ctx.clone(), backend.clone(), stop.clone());
                conns.spawn(async move {
                    // A peer that never finishes the upgrade is dropped at the hello deadline.
                    let upgraded = tokio::time::timeout(ctx.hello_timeout(), handshake(stream, peer.ip(), &backend));
                    if let Ok(Some((conn, who))) = upgraded.await {
                        crate::session::serve(ctx, conn, stop, Origin::Tailnet(who)).await;
                    }
                });
            }
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
    while conns.join_next().await.is_some() {}
}

/// Upgrade a proxied connection and identify its peer. `None` = refused (the
/// connection is dropped; a direct local connection gets HTTP 403).
pub async fn handshake(
    stream: TcpStream,
    socket_peer: IpAddr,
    backend: &Arc<dyn Tailscale>,
) -> Option<(WebSocketStream<TcpStream>, WhoIs)> {
    let forwarded = Arc::new(Mutex::new(None::<String>));
    let seen = forwarded.clone();
    let callback = move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let header = req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok());
        *seen.lock().unwrap_or_else(|p| p.into_inner()) = header.map(str::to_string);
        // No Serve header: a direct connection. Refuse before upgrading.
        match peer_ip(socket_peer, header) {
            Ok(_) => Ok(resp),
            Err(_) => {
                let mut r = ErrorResponse::new(Some("not through tailscale serve".to_string()));
                *r.status_mut() = StatusCode::FORBIDDEN;
                Err(r)
            }
        }
    };
    let config =
        WebSocketConfig::default().max_frame_size(Some(MAX_FRAME)).max_message_size(Some(MAX_MESSAGE));
    let mut ws = tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(config))
        .await
        .ok()?;
    let header = forwarded.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let ip = peer_ip(socket_peer, header.as_deref()).ok()?;
    let b = backend.clone();
    let who = tokio::task::spawn_blocking(move || b.whois(ip)).await.ok()?;
    match who {
        Ok(who) => Some((ws, who)),
        Err(_) => {
            // Not a tailnet peer (a forged header) or Tailscale is gone: refuse.
            let _ = ws.close(None).await;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOIS_USER: &str = r#"{
      "Node": {"StableID": "nABC123CNTRL", "Name": "phone.tail1.ts.net.", "Key": "nodekey:x", "Tags": null, "Sharer": null},
      "UserProfile": {"ID": 1, "LoginName": "me@example.com", "DisplayName": "Me"}
    }"#;
    const WHOIS_TAGGED: &str = r#"{
      "Node": {"StableID": "nTAG", "Name": "ci.tail1.ts.net.", "Tags": ["tag:server"]},
      "UserProfile": {"ID": 2, "LoginName": "tagged-devices"}
    }"#;
    const WHOIS_SHARED: &str = r#"{
      "Node": {"StableID": "nSHR", "Name": "friend.other.ts.net.", "Sharer": 4242},
      "UserProfile": {"ID": 3, "LoginName": "friend@example.org"}
    }"#;
    const STATUS: &str = r#"{
      "BackendState": "Running",
      "Self": {"ID": "n1", "UserID": 1, "DNSName": "mac.tail1.ts.net.", "Tags": null},
      "User": {"1": {"LoginName": "me@example.com"}}
    }"#;

    #[test]
    fn the_cli_is_forced_into_cli_mode() {
        let cmd = Cli::command(&["status", "--json"]);
        let forced = cmd.get_envs().any(|(k, v)| k == "TAILSCALE_BE_CLI" && v == Some("1".as_ref()));
        assert!(forced, "without it the app binary tries to start the GUI under launchd");
    }

    #[test]
    fn whois_untagged_user_node() {
        let w = parse_whois(WHOIS_USER).unwrap();
        assert_eq!(
            w,
            WhoIs {
                login: "me@example.com".into(),
                stable_id: "nABC123CNTRL".into(),
                tagged: false,
                shared_in: false,
                node_name: "phone".into()
            }
        );
    }

    #[test]
    fn whois_tagged_and_shared_in() {
        assert!(parse_whois(WHOIS_TAGGED).unwrap().tagged);
        let s = parse_whois(WHOIS_SHARED).unwrap();
        assert!(s.shared_in && !s.tagged);
    }

    #[test]
    fn whois_absent_tags_and_sharer_mean_unset() {
        let w = parse_whois(r#"{"Node":{"StableID":"n1"},"UserProfile":{"LoginName":"a@b"}}"#).unwrap();
        assert!(!w.tagged && !w.shared_in);
        let w = parse_whois(r#"{"Node":{"StableID":"n1","Tags":[],"Sharer":0},"UserProfile":{}}"#).unwrap();
        assert!(!w.tagged && !w.shared_in);
        assert_eq!(w.login, "");
    }

    #[test]
    fn whois_without_a_stable_id_or_json_is_an_error() {
        assert!(parse_whois(r#"{"Node":{},"UserProfile":{}}"#).is_err());
        assert!(parse_whois("peer not found").is_err());
        assert!(parse_whois(r#"{"UserProfile":{}}"#).is_err());
    }

    #[test]
    fn status_running_gives_address_and_login() {
        let s = parse_status(STATUS).unwrap();
        assert_eq!(s.address, "mac.tail1.ts.net");
        assert_eq!(s.login.as_deref(), Some("me@example.com"));
    }

    #[test]
    fn status_not_running_is_none() {
        assert_eq!(parse_status(r#"{"BackendState":"Stopped","Self":{"DNSName":"mac.ts.net."}}"#), None);
        assert_eq!(parse_status(r#"{"BackendState":"NeedsLogin"}"#), None);
        assert_eq!(parse_status("not json"), None);
        assert_eq!(parse_status(r#"{"BackendState":"Running","Self":{"DNSName":""}}"#), None);
    }

    fn lo() -> IpAddr {
        "127.0.0.1".parse().unwrap()
    }

    #[test]
    fn peer_ip_is_the_last_forwarded_entry() {
        // A client-forged first entry is ignored: Serve's own entry is last.
        let ip = peer_ip(lo(), Some("100.64.0.7, 100.64.0.9")).unwrap();
        assert_eq!(ip, "100.64.0.9".parse::<IpAddr>().unwrap());
        assert_eq!(
            peer_ip(lo(), Some("fd7a:115c:a1e0::1")).unwrap(),
            "fd7a:115c:a1e0::1".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn peer_ip_refuses_a_direct_connection() {
        assert_eq!(peer_ip(lo(), None), Err(PeerRefused::NoServeHeader));
    }

    #[test]
    fn peer_ip_refuses_bad_or_loopback_headers() {
        assert_eq!(peer_ip(lo(), Some("")), Err(PeerRefused::BadHeader));
        assert_eq!(peer_ip(lo(), Some("not-an-ip")), Err(PeerRefused::BadHeader));
        assert_eq!(peer_ip(lo(), Some("127.0.0.1")), Err(PeerRefused::BadHeader));
        assert_eq!(peer_ip(lo(), Some("::1")), Err(PeerRefused::BadHeader));
    }

    #[test]
    fn peer_ip_trusts_the_header_only_from_loopback() {
        let other: IpAddr = "192.168.1.5".parse().unwrap();
        assert_eq!(peer_ip(other, Some("100.64.0.7")), Err(PeerRefused::NotLoopback));
    }
}
