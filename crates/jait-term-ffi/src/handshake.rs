//! The phone's side of the Pairing handshake (ADR 0010, ADR 0022): dial a Host,
//! send the one-time token, wait for Approve on the Mac. Written against
//! `jait-proto` only and kept free of `TermCore`, so the connection ticket (C5)
//! and the desktop (K8) can fold the dial and the `hello` into one shared
//! connection later.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_proto::control::{Call, ClientKind, Decoded, Outcome, Request, ServerMessage};
use jait_proto::hello::{Hello, HelloAnswer, RefuseCode};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;

/// How long dialing, the WebSocket upgrade and the Host's first answer may take.
/// Waiting for Approve afterwards is bounded by the Host, not by this.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The HTTPS port Tailscale Serve publishes a release Host on (`jait-host`'s
/// `tailnet::PORT`). A scanned address may carry its own `:port`.
pub(crate) const HOST_PORT: u16 = 47821;

/// Where to dial. `Tailnet` is the real thing (`wss://`); `Plain` is for tests,
/// which stand in for Tailscale Serve (plain `ws://`, plus the `x-forwarded-for`
/// header Serve adds).
#[derive(Debug, Clone)]
pub(crate) enum Endpoint {
    Tailnet { address: String },
    #[allow(dead_code)] // built by tests through `TermCore::use_plain_endpoint_for_tests`
    Plain { port: u16, forwarded_for: String },
}

/// How the handshake ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ended {
    Paired { device_secret: String, host_id: Option<String>, device_name: Option<String> },
    Refused { code: RefuseCode, reason: String },
    /// Could not connect, timed out, or the connection broke before an answer.
    CantReach(String),
    Cancelled,
}

fn url_for(endpoint: &Endpoint) -> (String, Option<String>) {
    match endpoint {
        Endpoint::Tailnet { address } => {
            let hostport = if address.contains(':') { address.clone() } else { format!("{address}:{HOST_PORT}") };
            (format!("wss://{hostport}/"), None)
        }
        Endpoint::Plain { port, forwarded_for } => {
            (format!("ws://127.0.0.1:{port}/"), Some(forwarded_for.clone()))
        }
    }
}

/// The one dial every connection to a Host uses (pairing, the check, unpair
/// and the long-lived connection): `wss://` to the tailnet name (or plain `ws://`
/// under test), WebSocket upgrade done. The caller sends `hello` and bounds the
/// time. Never bound to a specific network (JRAN-138).
pub(crate) async fn dial(endpoint: &Endpoint) -> Result<Socket, String> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (url, forwarded) = url_for(endpoint);
    let mut req = url.into_client_request().map_err(|e| e.to_string())?;
    if let Some(ip) = forwarded {
        req.headers_mut().insert("x-forwarded-for", ip.parse().map_err(|_| "bad header".to_string())?);
    }
    let (ws, _) = tokio_tungstenite::connect_async_tls_with_config(req, None, false, tls::connector())
        .await
        .map_err(|e| e.to_string())?;
    Ok(ws)
}

/// What [`dial`] returns.
pub(crate) type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Run the handshake with `token`. `on_pending` is called once when the Host
/// says the Mac is waiting for Approve. Dropping the future (or `cancel`)
/// closes the connection.
pub(crate) async fn run(
    endpoint: &Endpoint,
    token: &str,
    connect_timeout: Duration,
    cancel: &Notify,
    mut on_pending: impl FnMut(),
) -> Ended {
    let mut hello = Hello::new(ClientKind::Device);
    hello.pairing_token = Some(token.to_string());
    let hello = serde_json::to_string(&hello).expect("hello encodes");

    let connect = async {
        let mut ws = dial(endpoint).await?;
        ws.send(Message::text(hello)).await.map_err(|e| e.to_string())?;
        let first = next_answer(&mut ws).await?;
        Ok::<_, String>((ws, first))
    };
    let (mut ws, mut answer) = tokio::select! {
        _ = cancel.notified() => return Ended::Cancelled,
        r = tokio::time::timeout(connect_timeout, connect) => match r {
            Err(_) => return Ended::CantReach("timed out".into()),
            Ok(Err(e)) => return Ended::CantReach(e),
            Ok(Ok(x)) => x,
        },
    };
    loop {
        match answer {
            HelloAnswer::Pending { .. } => on_pending(),
            HelloAnswer::Paired { device_secret, host_id, device_name, .. } => {
                return Ended::Paired { device_secret, host_id, device_name }
            }
            HelloAnswer::Refused { code, reason, .. } => return Ended::Refused { code, reason },
            HelloAnswer::Accepted { .. } | HelloAnswer::Unknown => {
                return Ended::Refused { code: RefuseCode::Unknown, reason: "unexpected answer from the Host".into() }
            }
        }
        answer = tokio::select! {
            _ = cancel.notified() => return Ended::Cancelled,
            r = next_answer(&mut ws) => match r {
                Ok(a) => a,
                Err(e) => return Ended::CantReach(e),
            },
        };
    }
}

/// What a device-secret connection to a Host came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reached {
    /// The Host accepted the secret (and, for an unpair, answered `Done`).
    Accepted,
    Refused { code: RefuseCode, reason: String },
    CantReach(String),
}

/// Dial `endpoint` as a Paired device with `secret`. With `unpair`, also send
/// `Unpair` and wait for the Host's `Done`.
pub(crate) async fn reach_with_secret(endpoint: &Endpoint, secret: &str, connect_timeout: Duration, unpair: bool) -> Reached {
    let mut hello = Hello::new(ClientKind::Device);
    hello.device_secret = Some(secret.to_string());
    let hello = serde_json::to_string(&hello).expect("hello encodes");
    let work = async {
        let mut ws = dial(endpoint).await?;
        ws.send(Message::text(hello)).await.map_err(|e| e.to_string())?;
        match next_answer(&mut ws).await? {
            HelloAnswer::Accepted { .. } => {}
            HelloAnswer::Refused { code, reason, .. } => return Ok(Reached::Refused { code, reason }),
            _ => return Err("unexpected answer from the Host".to_string()),
        }
        if unpair {
            let id = 1;
            ws.send(Message::text(Request::new(id, Call::Unpair {}).encode())).await.map_err(|e| e.to_string())?;
            loop {
                match ws.next().await {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(Decoded::Message(ServerMessage::Response(r))) = ServerMessage::decode(t.as_str()) {
                            if r.id == id {
                                return match r.outcome {
                                    Outcome::Ok(_) => Ok(Reached::Accepted),
                                    Outcome::Err(e) => Err(e.message),
                                };
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => return Err("the Host closed the connection".into()),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e.to_string()),
                }
            }
        }
        let _ = ws.close(None).await;
        Ok(Reached::Accepted)
    };
    match tokio::time::timeout(connect_timeout, work).await {
        Err(_) => Reached::CantReach("timed out".into()),
        Ok(Err(e)) => Reached::CantReach(e),
        Ok(Ok(r)) => r,
    }
}

async fn next_answer<S>(ws: &mut tokio_tungstenite::WebSocketStream<S>) -> Result<HelloAnswer, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) => return serde_json::from_str(t.as_str()).map_err(|e| e.to_string()),
            Some(Ok(Message::Close(_))) | None => return Err("the Host closed the connection".into()),
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.to_string()),
        }
    }
}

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
