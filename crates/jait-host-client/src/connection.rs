//! The Host connection, free of Iced and of any one transport (ADR 0017).
//!
//! A connection is: a byte stream to the Host (a Unix socket on the desktop,
//! TCP over the tailnet for a Paired device), upgraded to a WebSocket, then
//! [`serve`]: `hello`, wait for the answer, and pump frames both ways until
//! either side closes. The app side is an [`Event`] sink (any `Sink<Event>`:
//! Iced's channel on the desktop, an FFI queue on the phone) and a [`Handle`]
//! for sending calls.
//!
//! The caller builds the [`Hello`]: the desktop uses
//! `Hello::new(ClientKind::Desktop)` plus `resume::current()`; a phone sets
//! `ClientKind::Device`, `device_secret` (or `pairing_token`), its resume
//! points and `roster_revision`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use futures_util::{FutureExt, Sink, SinkExt, StreamExt};
use jait_proto::control::{Call, Decoded, Event as HostEvent, Request, RequestId, Response, ServerMessage};
use jait_proto::hello::{Hello, HelloAnswer, ProtocolVersion, RefuseCode};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::WebSocketStream;

/// Stop adding to one binary batch past this many bytes (keeps the UI fed during a flood).
const BATCH_BYTES: usize = 512 * 1024;

/// What the connection task tells the app.
#[derive(Debug, Clone)]
pub enum Event {
    /// `hello` was accepted. Keep the handle to send calls.
    Connected(Handle),
    /// The answer to a call made through [`Handle::call`].
    Response(Response),
    /// A Host-pushed event (roster, notify, ...).
    Host(HostEvent),
    /// Terminal stream frames (binary WebSocket messages), batched: everything
    /// that was already waiting on the socket arrives as one event.
    Binary(Vec<Vec<u8>>),
    /// The Host could not be started or reached.
    Failed(String),
    /// The Host answered `hello` with a refusal (JRST-843): `host` is its
    /// protocol version, `reason` its words.
    Refused { host: ProtocolVersion, reason: String },
    /// The connection closed after it was up.
    Disconnected,
}

/// Sends calls to the Host. Cheap to clone; sending never blocks.
#[derive(Debug, Clone)]
pub struct Handle {
    tx: mpsc::UnboundedSender<Request>,
    next_id: Arc<AtomicU64>,
    /// The name the Host stores for this device, from its `hello` answer (K9).
    device_name: Option<String>,
}

impl Handle {
    pub fn new(tx: mpsc::UnboundedSender<Request>) -> Handle {
        Handle { tx, next_id: Arc::new(AtomicU64::new(1)), device_name: None }
    }

    /// This device's own name as the Host stores it; `None` for the desktop or
    /// a Host that does not say.
    pub fn device_name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    /// Queue a call; its `Response` arrives as `Event::Response` with this id.
    pub fn call(&self, call: Call) -> RequestId {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(Request::new(id, call));
        id
    }
}

/// How a served connection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Closed,
    /// The Host refused `hello`; the `Refused` event is already sent.
    Refused,
}

/// WebSocket handshake over any connected byte stream.
pub async fn upgrade<S>(stream: S) -> Result<WebSocketStream<S>, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    tokio_tungstenite::client_async("ws://host/", stream)
        .await
        .map(|(ws, _)| ws)
        .map_err(|e| format!("websocket handshake failed: {e}"))
}

/// Connect to a Host listening on a Unix socket (the desktop's own Host).
#[cfg(unix)]
pub async fn connect_unix(path: &std::path::Path) -> Result<WebSocketStream<tokio::net::UnixStream>, String> {
    let s = tokio::net::UnixStream::connect(path).await.map_err(|e| e.to_string())?;
    upgrade(s).await
}

/// Connect to a Host over TCP (a Paired device, over the tailnet). `addr` is
/// anything `TcpStream::connect` takes, e.g. `"100.64.0.1:7421"`.
pub async fn connect_tcp<A: tokio::net::ToSocketAddrs>(
    addr: A,
) -> Result<WebSocketStream<tokio::net::TcpStream>, String> {
    let s = tokio::net::TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    upgrade(s).await
}

/// Send `hello`, wait for the answer, then pump until the socket closes. `Err`
/// is a socket error. `out` gets `Connected` (once), then `Response`, `Host`
/// and `Binary` events; a refusal sends `Event::Refused` and returns
/// `Ok(Ended::Refused)`. Ends `Ok(Ended::Closed)` when the socket closes or
/// `out` is dropped; the caller sends `Disconnected`/`Failed` itself.
pub async fn serve<S, O>(ws: WebSocketStream<S>, hello: &Hello, out: &mut O) -> Result<Ended, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
    O: Sink<Event> + Unpin,
{
    match serve_coded(ws, hello, out).await? {
        Served::Closed => Ok(Ended::Closed),
        Served::Refused { host, reason, .. } => {
            let _ = out.send(Event::Refused { host, reason }).await;
            Ok(Ended::Refused)
        }
    }
}

/// How [`serve_coded`] ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Served {
    Closed,
    /// The Host refused `hello`. No `Refused` event is sent: the caller has the
    /// whole answer, including the machine-readable `code`.
    Refused { host: ProtocolVersion, reason: String, code: RefuseCode },
}

/// [`serve`] for a caller that needs the refusal's `code` (the phone: a
/// voiding code ends a pairing). The one pump; `serve` is a thin wrapper.
pub async fn serve_coded<S, O>(mut ws: WebSocketStream<S>, hello: &Hello, out: &mut O) -> Result<Served, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
    O: Sink<Event> + Unpin,
{
    let hello = serde_json::to_string(hello).map_err(|e| e.to_string())?;
    ws.send(Ws::text(hello)).await.map_err(|e| format!("hello send failed: {e}"))?;
    let device_name = loop {
        match ws.next().await {
            Some(Ok(Ws::Text(t))) => match serde_json::from_str::<HelloAnswer>(t.as_str()) {
                Ok(HelloAnswer::Accepted { device_name, .. }) => break device_name,
                Ok(HelloAnswer::Refused { host_version, reason, code }) => {
                    return Ok(Served::Refused { host: host_version, reason, code });
                }
                _ => return Err("unrecognised hello answer".into()),
            },
            Some(Ok(Ws::Close(_))) | None => return Err("Host closed before hello answer".into()),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(format!("socket error before hello answer: {e}")),
        }
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Request>();
    // Held so `rx` stays open even if the app drops every Handle.
    let mut handle = Handle::new(tx);
    handle.device_name = device_name;
    if out.send(Event::Connected(handle.clone())).await.is_err() {
        return Ok(Served::Closed);
    }
    let _keep = handle;
    loop {
        tokio::select! {
            frame = ws.next() => match frame {
                Some(Ok(Ws::Text(t))) => {
                    let event = match ServerMessage::decode(t.as_str()) {
                        Ok(Decoded::Message(ServerMessage::Response(r))) => Event::Response(r),
                        Ok(Decoded::Message(ServerMessage::Event(e))) => Event::Host(e),
                        _ => continue,
                    };
                    if out.send(event).await.is_err() {
                        return Ok(Served::Closed);
                    }
                }
                // Terminal stream frames: take everything already waiting on
                // the socket as one batch, so a flood is one UI wake, not one
                // per 64 KB frame.
                Some(Ok(Ws::Binary(first))) => {
                    let mut batch = vec![first.to_vec()];
                    let mut bytes = batch[0].len();
                    let mut closed = false;
                    while bytes < BATCH_BYTES {
                        match ws.next().now_or_never() {
                            Some(Some(Ok(Ws::Binary(b)))) => {
                                bytes += b.len();
                                batch.push(b.to_vec());
                            }
                            Some(Some(Ok(Ws::Ping(_) | Ws::Pong(_) | Ws::Frame(_)))) => {}
                            // A text message in the middle: flush the batch first
                            // (order matters), forward it, and end the batch.
                            Some(Some(Ok(Ws::Text(t)))) => {
                                if out.send(Event::Binary(std::mem::take(&mut batch))).await.is_err() {
                                    return Ok(Served::Closed);
                                }
                                match ServerMessage::decode(t.as_str()) {
                                    Ok(Decoded::Message(ServerMessage::Response(r))) => {
                                        if out.send(Event::Response(r)).await.is_err() {
                                            return Ok(Served::Closed);
                                        }
                                    }
                                    Ok(Decoded::Message(ServerMessage::Event(e))) => {
                                        if out.send(Event::Host(e)).await.is_err() {
                                            return Ok(Served::Closed);
                                        }
                                    }
                                    _ => {}
                                }
                                break;
                            }
                            Some(Some(Ok(Ws::Close(_)))) | Some(None) => {
                                closed = true;
                                break;
                            }
                            Some(Some(Err(e))) => return Err(format!("socket error: {e}")),
                            None => break,
                        }
                    }
                    if !batch.is_empty() && out.send(Event::Binary(batch)).await.is_err() {
                        return Ok(Served::Closed);
                    }
                    if closed {
                        return Ok(Served::Closed);
                    }
                }
                Some(Ok(Ws::Ping(_) | Ws::Pong(_) | Ws::Frame(_))) => {}
                Some(Ok(Ws::Close(_))) | None => return Ok(Served::Closed),
                Some(Err(e)) => return Err(format!("socket error: {e}")),
            },
            Some(req) = rx.recv() => {
                ws.send(Ws::text(req.encode()))
                    .await
                    .map_err(|e| format!("send failed: {e}"))?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_channel::mpsc as fmpsc;
    use jait_proto::control::{ClientKind, Response};
    use jait_proto::hello::SnapshotFormat;
    use tokio::net::TcpListener;

    /// A fake Host over TCP: reads `hello`, answers `answer`, then answers the
    /// first request with an empty-ok response and pushes one binary frame.
    async fn fake_host(answer: HelloAnswer) -> (std::net::SocketAddr, tokio::task::JoinHandle<Hello>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
            let hello = match ws.next().await {
                Some(Ok(Ws::Text(t))) => serde_json::from_str::<Hello>(t.as_str()).unwrap(),
                other => panic!("expected hello, got {other:?}"),
            };
            let accepted = matches!(answer, HelloAnswer::Accepted { .. });
            ws.send(Ws::text(serde_json::to_string(&answer).unwrap())).await.unwrap();
            if accepted {
                ws.send(Ws::binary(vec![1u8, 2, 3])).await.unwrap();
                // Wait for the client's request, then close.
                let _ = ws.next().await;
                let _ = ws.close(None).await;
            }
            hello
        });
        (addr, task)
    }

    fn accepted() -> HelloAnswer {
        HelloAnswer::Accepted {
            host_version: ProtocolVersion::CURRENT,
            snapshot_format: SnapshotFormat::VtReemit,
            host_id: None,
            device_name: Some("Pixel".into()),
        }
    }

    #[tokio::test]
    async fn a_device_connects_over_tcp_with_its_secret_and_resume_points() {
        let (addr, host) = fake_host(accepted()).await;
        let ws = connect_tcp(addr).await.unwrap();
        let mut hello = Hello::new(ClientKind::Device);
        hello.device_secret = Some("s3cret".into());
        hello.resume.insert("t1".into(), 9);
        let (mut tx, mut rx) = fmpsc::channel(8);
        let task = tokio::spawn(async move { serve(ws, &hello, &mut tx).await });

        let handle = match rx.next().await {
            Some(Event::Connected(h)) => h,
            other => panic!("expected Connected, got {other:?}"),
        };
        assert_eq!(handle.device_name(), Some("Pixel"));
        match rx.next().await {
            Some(Event::Binary(b)) => assert_eq!(b, vec![vec![1u8, 2, 3]]),
            other => panic!("expected Binary, got {other:?}"),
        }
        assert_eq!(handle.call(Call::List), 1);
        assert_eq!(task.await.unwrap(), Ok(Ended::Closed));
        let seen = host.await.unwrap();
        assert_eq!(seen.client, ClientKind::Device);
        assert_eq!(seen.device_secret.as_deref(), Some("s3cret"));
        assert_eq!(seen.resume.get("t1"), Some(&9));
        let _: Option<Response> = None;
    }

    #[tokio::test]
    async fn a_refusal_is_one_refused_event() {
        let answer = HelloAnswer::Refused {
            host_version: ProtocolVersion::CURRENT,
            reason: "nope".into(),
            code: Default::default(),
        };
        let (addr, _host) = fake_host(answer).await;
        let ws = connect_tcp(addr).await.unwrap();
        let (mut tx, mut rx) = fmpsc::channel(8);
        let hello = Hello::new(ClientKind::Device);
        assert_eq!(serve(ws, &hello, &mut tx).await, Ok(Ended::Refused));
        match rx.next().await {
            Some(Event::Refused { reason, .. }) => assert_eq!(reason, "nope"),
            other => panic!("expected Refused, got {other:?}"),
        }
    }
}
