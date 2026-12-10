//! The Live connection's socket (ADR 0015, JRAN-146): plain ActionCable to
//! Rails, authenticated with the phone's user token (`Authorization: Bearer`)
//! and an `Origin`, subscribed to the per-user `LiveChannel`.
//!
//! This is the transport only. It reports a [`LiveState`] and hands every
//! broadcast payload to the caller untouched; deciding what a payload means
//! (raise / replace / clear) is the core's job (later tickets).
//!
//! One [`spawn`] runs the reconnect loop ([`run`]). Each pass is one
//! [`connect_once`]: connect, wait for ActionCable's `welcome`, subscribe, wait
//! for `confirm_subscription` (`Live`), then deliver broadcasts until the socket
//! ends. A rejected handshake (401/403) or an ActionCable `disconnect` with
//! reason `unauthorized` ends the loop in `Unauthorized`. Anything else that
//! ends a pass (socket error or close, refused subscription, no ping within
//! [`LiveTiming::stale_after`], a `reconnect_now` hint) goes back to
//! `Connecting`, waits a capped, doubling backoff (reset by a confirmed
//! subscription; skipped by `reconnect_now`) and tries again, until stopped.
//! `Stopped` is therefore only the caller's doing (`stop`).
//!
//! Sockets are never bound to a particular network: the OS picks the route for
//! each new connection, so a reconnect after a network change follows the new
//! default network on its own.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{oneshot, Notify};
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
    /// Rails refused the connection. It is stopped for good; whether that
    /// signs anyone out is the caller's call (jait-ffi does not, JRAN-229).
    Unauthorized,
}

/// The reconnect loop's clocks. `Default` is the production setting; tests
/// shrink them.
#[derive(Debug, Clone, Copy)]
pub struct LiveTiming {
    /// No `ping` for this long and the socket is declared dead. ActionCable
    /// pings every 3 s, so 6 s is two missed beats.
    pub stale_after: Duration,
    /// The wait before the first retry; doubles on each failed attempt.
    pub backoff_initial: Duration,
    /// The backoff never grows past this.
    pub backoff_max: Duration,
}

impl Default for LiveTiming {
    fn default() -> Self {
        Self { stale_after: STALE_AFTER, backoff_initial: BACKOFF_INITIAL, backoff_max: BACKOFF_MAX }
    }
}

/// Missed-ping threshold. Tune here.
pub const STALE_AFTER: Duration = Duration::from_secs(6);
/// First retry delay. Tune here.
pub const BACKOFF_INITIAL: Duration = Duration::from_secs(1);
/// Retry delay cap. Tune here.
pub const BACKOFF_MAX: Duration = Duration::from_secs(30);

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
    /// No `ping` within [`LiveTiming::stale_after`]: the socket is presumed dead.
    Stale,
    /// `reconnect_now` was called: drop this socket and connect again at once.
    ReconnectNow,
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
    nudge: Arc<Notify>,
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

    /// Drop the current socket (or skip the backoff wait) and connect again
    /// immediately. For when the default network changed.
    pub fn reconnect_now(&self) {
        self.nudge.notify_one();
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

/// Start the connection loop on `runtime` with the default [`LiveTiming`].
/// `on_state` hears each state change in order (starting with `Connecting`);
/// `on_message` hears each `LiveChannel` payload (the `message` of an
/// ActionCable frame). Both run on runtime threads.
pub fn spawn(
    runtime: &tokio::runtime::Handle,
    params: LiveParams,
    on_state: Arc<dyn Fn(LiveState) + Send + Sync>,
    on_message: Arc<dyn Fn(Value) + Send + Sync>,
) -> LiveHandle {
    spawn_with_timing(runtime, params, LiveTiming::default(), on_state, on_message)
}

/// [`spawn`] with explicit clocks.
pub fn spawn_with_timing(
    runtime: &tokio::runtime::Handle,
    params: LiveParams,
    timing: LiveTiming,
    on_state: Arc<dyn Fn(LiveState) + Send + Sync>,
    on_message: Arc<dyn Fn(Value) + Send + Sync>,
) -> LiveHandle {
    let (stop, stop_rx) = oneshot::channel();
    let nudge = Arc::new(Notify::new());
    let task = runtime.spawn(run(params, timing, on_state, on_message, stop_rx, Arc::clone(&nudge)));
    LiveHandle { stop: Some(stop), nudge, task }
}

/// The reconnect loop: one [`connect_once`] per pass, with backoff between.
async fn run(
    params: LiveParams,
    timing: LiveTiming,
    on_state: Arc<dyn Fn(LiveState) + Send + Sync>,
    on_message: Arc<dyn Fn(Value) + Send + Sync>,
    mut stop: oneshot::Receiver<()>,
    nudge: Arc<Notify>,
) {
    // Tell `on_state` only about changes, so a failing attempt that stays
    // `Connecting` is reported once.
    let last = Arc::new(std::sync::Mutex::new(None::<LiveState>));
    let report: Arc<dyn Fn(LiveState) + Send + Sync> = {
        let last = Arc::clone(&last);
        Arc::new(move |s| {
            let changed = last.lock().unwrap().replace(s) != Some(s);
            if changed {
                on_state(s);
            }
        })
    };
    let mut delay = timing.backoff_initial;
    loop {
        report(LiveState::Connecting);
        // ON (RE)CONNECT HOOK: the top of every attempt, first connect and each
        // reconnect alike. For work that needs the subscription confirmed, use
        // the `Live` report in `connect_once` (the `confirm_subscription` arm).
        let mut subscribed = false;
        let ended = connect_once(&params, &timing, &report, &on_message, &mut stop, &nudge, &mut subscribed).await;
        match ended {
            Ended::StopRequested => return,
            Ended::Unauthorized => {
                report(LiveState::Unauthorized);
                return;
            }
            Ended::ReconnectNow => {
                delay = timing.backoff_initial;
                continue; // no wait
            }
            Ended::Closed(_) | Ended::Stale => {}
        }
        if subscribed {
            delay = timing.backoff_initial; // it worked; start the ladder over
        }
        report(LiveState::Connecting); // not live; waiting to retry
        tokio::select! {
            _ = &mut stop => return,
            _ = nudge.notified() => delay = timing.backoff_initial, // skip the wait
            _ = tokio::time::sleep(delay) => delay = (delay * 2).min(timing.backoff_max),
        }
    }
}

/// One connection, from handshake to the end of the socket. Reports `Live`
/// through `on_state` once the subscription is confirmed; the caller reports
/// the end state from the returned [`Ended`].
///
/// Ends with `Stale` when no `ping` arrives for `timing.stale_after` (the clock
/// starts when the socket opens), and with `ReconnectNow` when `nudge` fires.
/// `subscribed` is set once the subscription is confirmed (the loop resets its
/// backoff on it).
pub async fn connect_once(
    params: &LiveParams,
    timing: &LiveTiming,
    on_state: &Arc<dyn Fn(LiveState) + Send + Sync>,
    on_message: &Arc<dyn Fn(Value) + Send + Sync>,
    stop: &mut oneshot::Receiver<()>,
    nudge: &Notify,
    subscribed: &mut bool,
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
        _ = nudge.notified() => return Ended::ReconnectNow,
        r = connecting => match r {
            Ok((ws, _)) => ws,
            Err(WsError::Http(resp)) if matches!(resp.status().as_u16(), 401 | 403) => return Ended::Unauthorized,
            Err(e) => return Ended::Closed(e.to_string()),
        },
    };

    let identifier = json!({ "channel": LIVE_CHANNEL }).to_string();
    let mut stale_at = tokio::time::Instant::now() + timing.stale_after;
    loop {
        let frame = tokio::select! {
            _ = tokio::time::sleep_until(stale_at) => return Ended::Stale,
            _ = nudge.notified() => return Ended::ReconnectNow,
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
            Some("confirm_subscription") => {
                *subscribed = true;
                on_state(LiveState::Live);
            }
            Some("reject_subscription") => return Ended::Closed("subscription rejected".into()),
            Some("disconnect") => {
                return match frame.get("reason").and_then(Value::as_str) {
                    Some("unauthorized") => Ended::Unauthorized,
                    other => Ended::Closed(format!("disconnect: {}", other.unwrap_or("no reason"))),
                };
            }
            Some("ping") => stale_at = tokio::time::Instant::now() + timing.stale_after,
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

    fn fast() -> LiveTiming {
        LiveTiming {
            stale_after: Duration::from_millis(300),
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(400),
        }
    }

    fn connect_with(rt: &tokio::runtime::Runtime, cable: &FakeCable, timing: LiveTiming) -> Probe {
        let states = Arc::new(Mutex::new(Vec::new()));
        let messages = Arc::new(Mutex::new(Vec::new()));
        let (s, m) = (states.clone(), messages.clone());
        let handle = spawn_with_timing(
            rt.handle(),
            LiveParams { base_url: cable.base_url(), token: "t".into() },
            timing,
            Arc::new(move |st| s.lock().unwrap().push(st)),
            Arc::new(move |v| m.lock().unwrap().push(v)),
        );
        Probe { states, messages, handle }
    }

    fn is_live(p: &Probe) -> bool {
        p.states.lock().unwrap().last() == Some(&LiveState::Live)
    }

    #[test]
    fn a_dropped_socket_reconnects_and_a_refused_subscription_keeps_retrying() {
        let (rt, cable) = (rt(), FakeCable::start());
        let p = connect_with(&rt, &cable, fast());
        assert!(eventually(WAIT, || is_live(&p)));
        cable.drop_connections();
        assert!(eventually(WAIT, || cable.handshakes().len() == 2 && is_live(&p)));
        assert_eq!(
            *p.states.lock().unwrap(),
            vec![LiveState::Connecting, LiveState::Live, LiveState::Connecting, LiveState::Live]
        );
        assert_eq!(cable.subscribe_identifiers().len(), 2);

        let (rt2, cable2) = (rt, FakeCable::start());
        cable2.reject_subscriptions(true);
        let p = connect_with(&rt2, &cable2, fast());
        assert!(eventually(WAIT, || cable2.handshakes().len() >= 3));
        assert!(!p.states.lock().unwrap().contains(&LiveState::Live));
        assert_eq!(*p.states.lock().unwrap(), vec![LiveState::Connecting]);
    }

    #[test]
    fn no_ping_within_the_stale_threshold_closes_and_reconnects() {
        let (rt, cable) = (rt(), FakeCable::start()); // mute server: welcome, confirm, no pings
        let p = connect_with(&rt, &cable, fast());
        assert!(eventually(WAIT, || is_live(&p)));
        assert!(eventually(WAIT, || cable.handshakes().len() >= 2));
        assert!(p.states.lock().unwrap().contains(&LiveState::Connecting));
    }

    #[test]
    fn pings_keep_the_socket_alive() {
        let (rt, cable) = (rt(), FakeCable::start());
        cable.ping_every(Some(Duration::from_millis(80)));
        let p = connect_with(&rt, &cable, fast());
        assert!(eventually(WAIT, || is_live(&p)));
        std::thread::sleep(Duration::from_millis(1000)); // >3 stale windows
        assert_eq!(cable.handshakes().len(), 1);
        assert!(is_live(&p));
        // and when the pings stop, it goes stale
        cable.ping_every(None);
        cable.drop_connections();
        assert!(eventually(WAIT, || cable.handshakes().len() == 2));
    }

    #[test]
    fn a_down_server_is_retried_with_growing_capped_backoff_reset_by_a_subscribe() {
        let (rt, cable) = (rt(), FakeCable::start());
        cable.refuse_handshakes(5);
        let p = connect_with(&rt, &cable, fast()); // delays: 100, 200, 400, 400 (cap), then up
        assert!(eventually(WAIT, || is_live(&p)));
        let at: Vec<_> = cable.handshakes().iter().map(|h| h.at).collect();
        assert_eq!(at.len(), 6);
        let gaps: Vec<u128> = at.windows(2).map(|w| w[1].duration_since(w[0]).as_millis()).collect();
        assert!(gaps[0] >= 100 && gaps[0] < 190, "{gaps:?}");
        assert!(gaps[1] >= 200 && gaps[1] < 380, "{gaps:?}");
        assert!(gaps[2] >= 400 && gaps[2] < 700, "{gaps:?}");
        assert!(gaps[3] >= 400 && gaps[3] < 700, "{gaps:?}"); // capped
        assert!(gaps[4] >= 400 && gaps[4] < 700, "{gaps:?}");
        assert_eq!(*p.states.lock().unwrap(), vec![LiveState::Connecting, LiveState::Live]);

        // After the subscribe the ladder starts over: the next retry waits the initial delay again.
        cable.refuse_handshakes(1);
        cable.drop_connections();
        assert!(eventually(WAIT, || cable.handshakes().len() == 8));
        let hs = cable.handshakes();
        let first = hs[6].at.duration_since(hs[5].at).as_millis(); // not the 400 it had climbed to
        assert!((100..190).contains(&first), "{first}");
    }

    #[test]
    fn reconnect_now_skips_the_backoff_and_replaces_a_live_socket() {
        let (rt, cable) = (rt(), FakeCable::start());
        let slow = LiveTiming { stale_after: Duration::from_secs(30), backoff_initial: Duration::from_secs(30), backoff_max: Duration::from_secs(30) };
        let p = connect_with(&rt, &cable, slow);
        assert!(eventually(WAIT, || is_live(&p)));
        // 1. Live socket: dropped for a fresh one.
        p.handle.reconnect_now();
        assert!(eventually(WAIT, || cable.handshakes().len() == 2 && is_live(&p)));
        assert!(eventually(WAIT, || cable.open_connections() == 1));
        // 2. Waiting out a 30 s backoff: skipped.
        cable.drop_connections();
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Connecting)));
        p.handle.reconnect_now();
        assert!(eventually(WAIT, || cable.handshakes().len() == 3 && is_live(&p)));
    }

    #[test]
    fn stop_ends_the_loop_even_while_backing_off() {
        let (rt, cable) = (rt(), FakeCable::start());
        cable.refuse_handshakes(1000);
        let slow = LiveTiming { stale_after: Duration::from_secs(30), backoff_initial: Duration::from_secs(30), backoff_max: Duration::from_secs(30) };
        let mut p = connect_with(&rt, &cable, slow);
        assert!(eventually(WAIT, || cable.handshakes().len() == 1));
        p.handle.stop();
        assert!(eventually(WAIT, || p.handle.is_finished()));
    }

    #[test]
    fn unauthorized_on_a_reconnect_ends_the_loop() {
        let (rt, cable) = (rt(), FakeCable::start());
        let p = connect_with(&rt, &cable, fast());
        assert!(eventually(WAIT, || is_live(&p)));
        cable.require_token("other"); // the token was revoked while connected
        cable.drop_connections();
        assert!(eventually(WAIT, || p.states.lock().unwrap().last() == Some(&LiveState::Unauthorized)));
        assert!(eventually(WAIT, || p.handle.is_finished()));
    }
}
