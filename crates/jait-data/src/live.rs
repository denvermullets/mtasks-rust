//! The Live connection's socket (ADR 0015, JRAN-146): plain ActionCable to
//! Rails, authenticated with the phone's user token (`Authorization: Bearer`)
//! and an `Origin`, subscribed to the per-user `LiveChannel`.
//!
//! This is the transport only. It reports a [`LiveState`] and hands every
//! broadcast payload to the caller untouched; deciding what a payload means
//! (raise / replace / clear) is the core's job (later tickets).
//!
//! One [`spawn`] makes one connection attempt: connect, wait for ActionCable's
//! `welcome`, subscribe, wait for `confirm_subscription` (`Live`), then deliver
//! broadcasts until the socket ends. A rejected handshake (401/403) or an
//! ActionCable `disconnect` with reason `unauthorized` ends in `Unauthorized`;
//! anything else that ends the socket ends in `Stopped`. Reconnect, backoff and
//! the missed-ping watchdog are L2 (JRAN-151): they wrap [`connect_once`].

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{header, HeaderValue};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

/// The ActionCable mount point on Rails.
pub const CABLE_PATH: &str = "/cable";
/// The channel the phone subscribes to.
pub const LIVE_CHANNEL: &str = "LiveChannel";

/// Where the Live connection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveState {
    /// Connecting or subscribing; no confirmed subscription yet.
    Connecting,
    /// Subscribed to `LiveChannel`: broadcasts will arrive.
    Live,
    /// Not connected: never started, stopped, or the socket ended.
    Stopped,
    /// Rails rejected the token. The connection is stopped for good.
    Unauthorized,
}

/// What a connection attempt needs.
#[derive(Debug, Clone)]
pub struct LiveParams {
    /// The Rails base URL (`http(s)://host[:port]`).
    pub base_url: String,
    pub token: String,
}

/// Why [`connect_once`] ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// 401/403 at the handshake, or an ActionCable `disconnect` for `unauthorized`.
    Unauthorized,
    /// The caller asked to stop.
    StopRequested,
    /// The socket closed or failed (or Rails refused the subscription).
    Closed(String),
}

/// The websocket URL for `base_url`: `http` becomes `ws`, `https` becomes `wss`.
pub fn cable_url(base_url: &str) -> Result<String, String> {
    let base = base_url.trim_end_matches('/');
    if let Some(rest) = base.strip_prefix("https://") {
        Ok(format!("wss://{rest}{CABLE_PATH}"))
    } else if let Some(rest) = base.strip_prefix("http://") {
        Ok(format!("ws://{rest}{CABLE_PATH}"))
    } else {
        Err(format!("not an http(s) URL: {base_url}"))
    }
}

/// The `Origin` the phone sends: the Rails server's own origin (scheme, host
/// and port of the base URL, no path), which is what a browser on that site
/// would send and so what Rails' default origin check accepts.
pub fn origin_for(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let host = rest.split('/').next().unwrap_or(rest);
    format!("{scheme}://{host}")
}

/// A running connection. Dropping it does not stop it; call [`LiveHandle::stop`].
pub struct LiveHandle {
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl LiveHandle {
    /// Ask the connection to close and end. Returns at once; the task sends a
    /// close frame (briefly) and finishes without reporting a further state.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

/// Start a connection on `runtime`. `on_state` hears each state change in
/// order (starting with `Connecting`); `on_message` hears each `LiveChannel`
/// payload (the `message` of an ActionCable frame). Both run on runtime threads.
pub fn spawn(
    runtime: &tokio::runtime::Handle,
    params: LiveParams,
    on_state: Arc<dyn Fn(LiveState) + Send + Sync>,
    on_message: Arc<dyn Fn(Value) + Send + Sync>,
) -> LiveHandle {
    let (stop, stop_rx) = oneshot::channel();
    let task = runtime.spawn(async move {
        on_state(LiveState::Connecting);
        let mut stop_rx = stop_rx;
        let ended = connect_once(&params, &on_state, &on_message, &mut stop_rx).await;
        match ended {
            Ended::StopRequested => {}
            Ended::Unauthorized => on_state(LiveState::Unauthorized),
            Ended::Closed(_) => on_state(LiveState::Stopped),
        }
    });
    LiveHandle { stop: Some(stop), task }
}

/// One connection, from handshake to the end of the socket. Reports `Live`
/// through `on_state` once the subscription is confirmed; the caller reports
/// the end state from the returned [`Ended`].
pub async fn connect_once(
    params: &LiveParams,
    on_state: &Arc<dyn Fn(LiveState) + Send + Sync>,
    on_message: &Arc<dyn Fn(Value) + Send + Sync>,
    stop: &mut oneshot::Receiver<()>,
) -> Ended {
    let mut request = match cable_url(&params.base_url).and_then(|u| u.into_client_request().map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(e) => return Ended::Closed(e),
    };
    let headers = request.headers_mut();
    let bearer = format!("Bearer {}", params.token);
    match HeaderValue::from_str(&bearer) {
        Ok(v) => headers.insert(header::AUTHORIZATION, v),
        Err(e) => return Ended::Closed(format!("bad token: {e}")),
    };
    if let Ok(v) = HeaderValue::from_str(&origin_for(&params.base_url)) {
        headers.insert(header::ORIGIN, v);
    }

    let connecting = tokio_tungstenite::connect_async_tls_with_config(request, None, false, tls::connector());
    let mut ws = tokio::select! {
        _ = &mut *stop => return Ended::StopRequested,
        r = connecting => match r {
            Ok((ws, _)) => ws,
            Err(WsError::Http(resp)) if matches!(resp.status().as_u16(), 401 | 403) => return Ended::Unauthorized,
            Err(e) => return Ended::Closed(e.to_string()),
        },
    };

    let identifier = json!({ "channel": LIVE_CHANNEL }).to_string();
    loop {
        let frame = tokio::select! {
            _ = &mut *stop => {
                let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
                return Ended::StopRequested;
            }
            f = ws.next() => f,
        };
        let text = match frame {
            None => return Ended::Closed("socket closed".into()),
            Some(Err(e)) => return Ended::Closed(e.to_string()),
            Some(Ok(Message::Text(t))) => t,
            Some(Ok(Message::Close(_))) => return Ended::Closed("closed by server".into()),
            Some(Ok(_)) => continue, // ws-level ping/pong/binary: tungstenite answers pings itself
        };
        let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        match frame.get("type").and_then(Value::as_str) {
            Some("welcome") => {
                let cmd = json!({ "command": "subscribe", "identifier": identifier }).to_string();
                if let Err(e) = ws.send(Message::text(cmd)).await {
                    return Ended::Closed(e.to_string());
                }
            }
            Some("confirm_subscription") => on_state(LiveState::Live),
            Some("reject_subscription") => return Ended::Closed("subscription rejected".into()),
            Some("disconnect") => {
                return match frame.get("reason").and_then(Value::as_str) {
                    Some("unauthorized") => Ended::Unauthorized,
                    other => Ended::Closed(format!("disconnect: {}", other.unwrap_or("no reason"))),
                };
            }
            Some("ping") => {} // L2's watchdog counts these
            Some(_) => {}
            None => {
                if let Some(message) = frame.get("message") {
                    on_message(message.clone());
                }
            }
        }
    }
}

/// TLS for `wss://`. The desktop uses the system's (native-tls). Android
/// verifies with `rustls-platform-verifier`, as the HTTP client does, so the
/// host app's one-time `init_with_env` covers both.
mod tls {
    use tokio_tungstenite::Connector;

    #[cfg(not(target_os = "android"))]
    pub(super) fn connector() -> Option<Connector> {
        None // the default for the enabled TLS feature
    }

    #[cfg(target_os = "android")]
    pub(super) fn connector() -> Option<Connector> {
        use rustls_platform_verifier::BuilderVerifierExt;
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .ok()?
            .with_platform_verifier()
            .ok()?
            .with_no_client_auth();
        Some(Connector::Rustls(std::sync::Arc::new(config)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_cable::{eventually, FakeCable};
    use std::sync::Mutex;

    struct Probe {
        states: Arc<Mutex<Vec<LiveState>>>,
        messages: Arc<Mutex<Vec<Value>>>,
        handle: LiveHandle,
    }

    fn connect(rt: &tokio::runtime::Runtime, cable: &FakeCable, token: &str) -> Probe {
        let states = Arc::new(Mutex::new(Vec::new()));
        let messages = Arc::new(Mutex::new(Vec::new()));
        let (s, m) = (states.clone(), messages.clone());
        let handle = spawn(
            rt.handle(),
            LiveParams { base_url: cable.base_url(), token: token.into() },
            Arc::new(move |st| s.lock().unwrap().push(st)),
            Arc::new(move |v| m.lock().unwrap().push(v)),
        );
        Probe { states, messages, handle }
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap()
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn urls_and_origin_follow_the_base_url() {
        assert_eq!(cable_url("https://tasks.example.com/").unwrap(), "wss://tasks.example.com/cable");
        assert_eq!(cable_url("http://127.0.0.1:3000").unwrap(), "ws://127.0.0.1:3000/cable");
        assert!(cable_url("ftp://x").is_err());
        assert_eq!(origin_for("https://tasks.example.com/"), "https://tasks.example.com");
        assert_eq!(origin_for("http://127.0.0.1:3000/sub"), "http://127.0.0.1:3000");
    }

    #[test]
    fn connects_with_bearer_and_origin_then_subscribes_to_live_channel() {
        let (rt, cable) = (rt(), FakeCable::start());
        let p = connect(&rt, &cable, "tok-1");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Live)));
        assert_eq!(*p.states.lock().unwrap(), vec![LiveState::Connecting, LiveState::Live]);
        let hs = cable.handshakes();
        assert_eq!(hs.len(), 1);
        assert_eq!(hs[0].path, "/cable");
        assert_eq!(hs[0].authorization.as_deref(), Some("Bearer tok-1"));
        assert_eq!(hs[0].origin.as_deref(), Some(cable.base_url().as_str()));
        assert_eq!(cable.subscribe_identifiers(), vec![json!({ "channel": "LiveChannel" }).to_string()]);
    }

    #[test]
    fn broadcasts_arrive_as_their_message_payload() {
        let (rt, cable) = (rt(), FakeCable::start());
        let p = connect(&rt, &cable, "t");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Live)));
        cable.broadcast(json!({ "type": "notification", "id": 5 }));
        assert!(eventually(WAIT, || !p.messages.lock().unwrap().is_empty()));
        assert_eq!(*p.messages.lock().unwrap(), vec![json!({ "type": "notification", "id": 5 })]);
    }

    #[test]
    fn stop_closes_the_socket_and_reports_no_further_state() {
        let (rt, cable) = (rt(), FakeCable::start());
        let mut p = connect(&rt, &cable, "t");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Live)));
        p.handle.stop();
        assert!(eventually(WAIT, || cable.open_connections() == 0));
        assert!(eventually(WAIT, || p.handle.is_finished()));
        assert_eq!(p.states.lock().unwrap().last(), Some(&LiveState::Live));
    }

    #[test]
    fn a_401_at_the_handshake_is_unauthorized() {
        let (rt, cable) = (rt(), FakeCable::start());
        cable.require_token("right");
        let p = connect(&rt, &cable, "wrong");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Unauthorized)));
        assert_eq!(*p.states.lock().unwrap(), vec![LiveState::Connecting, LiveState::Unauthorized]);
        assert_eq!(cable.open_connections(), 0);
    }

    #[test]
    fn an_actioncable_unauthorized_disconnect_is_unauthorized() {
        let (rt, cable) = (rt(), FakeCable::start());
        let p = connect(&rt, &cable, "t");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Live)));
        cable.disconnect("unauthorized", false);
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Unauthorized)));
    }

    #[test]
    fn a_dropped_socket_or_refused_subscription_is_stopped_not_unauthorized() {
        let (rt, cable) = (rt(), FakeCable::start());
        let p = connect(&rt, &cable, "t");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Live)));
        cable.drop_connections();
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Stopped)));

        cable.reject_subscriptions(true);
        let p = connect(&rt, &cable, "t");
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Stopped)));
        assert!(!p.states.lock().unwrap().contains(&LiveState::Live));
    }
}
