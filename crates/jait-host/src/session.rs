//! One client connection: `hello`, then request/response and pushed frames.
//!
//! Framing (ADR 0011): the first text frame is a bare-JSON `Hello`; the Host
//! answers with a bare-JSON `HelloAnswer`. After an accepted hello, text frames
//! are control `Request`s (answered by id via `calls::dispatch`) and binary
//! frames are stream data (no handler yet; stream tickets add one in
//! `Session::on_binary`). A refused or malformed hello gets a Close frame.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_proto::control::{ClientKind, Decoded, Event, Request, ServerMessage};
use jait_proto::hello::{self, Hello, HelloAnswer, ProtocolVersion, SnapshotFormat};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;

use crate::auth;
use crate::calls;
use crate::host::Ctx;
use crate::socket::Connection;

/// How long a client has to send `hello` before it is dropped.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// What a call handler knows about the connection it is serving.
pub struct Session {
    /// Unique per connection for the life of the process (stream bookkeeping).
    pub id: u64,
    pub client: ClientKind,
    pub device_name: Option<String>,
    /// What the hello negotiated for catch-up snapshots (JRST-784/814): sent on
    /// attach, resume and catch-up. `VtReemit` when the client reads no format
    /// the Host writes.
    pub snapshot_format: SnapshotFormat,
    out: mpsc::UnboundedSender<Message>,
}

/// A cloneable handle for pushing binary stream frames to one client from any
/// thread (the per-Terminal runtime holds one per attached session).
#[derive(Clone)]
pub struct Sink(mpsc::UnboundedSender<Message>);

impl Sink {
    /// Queue a binary frame; false once the connection is gone.
    pub fn send_binary(&self, bytes: Vec<u8>) -> bool {
        self.0.send(Message::binary(bytes)).is_ok()
    }

    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

impl Session {
    /// A handle that outlives this borrow and works from any thread.
    pub fn sink(&self) -> Sink {
        Sink(self.out.clone())
    }

    /// Push an event to this client only (host-wide events: `Ctx::broadcast`).
    pub fn send_event(&self, event: &Event) {
        let text = ServerMessage::Event(event.clone()).encode();
        let _ = self.out.send(Message::text(text));
    }

    /// Push a binary stream frame to this client.
    pub fn send_binary(&self, bytes: Vec<u8>) {
        let _ = self.out.send(Message::binary(bytes));
    }

    /// Handle a binary frame from the client (stream input). No stream yet.
    fn on_binary(&self, _ctx: &Ctx, _bytes: &[u8]) {}
}

fn close(code: CloseCode, reason: &str) -> Message {
    Message::Close(Some(CloseFrame { code, reason: reason.to_string().into() }))
}

/// Serve one upgraded connection until it closes or the Host stops.
pub async fn serve(ctx: Arc<Ctx>, mut ws: Connection, mut stop: watch::Receiver<bool>) {
    let hello = tokio::select! {
        r = tokio::time::timeout(HELLO_TIMEOUT, read_hello(&mut ws)) => match r {
            Ok(Some(h)) => h,
            Ok(None) => return,
            Err(_) => {
                let _ = ws.send(close(CloseCode::Policy, "hello timed out")).await;
                return;
            }
        },
        _ = stop.changed() => {
            let _ = ws.send(close(CloseCode::Away, "host stopping")).await;
            return;
        }
    };

    // Subscribe before answering so no event between hello and the loop is missed.
    let mut events = ctx.events.subscribe();
    let mut answer = hello::answer(&hello);
    let mut admitted = None;
    if matches!(answer, HelloAnswer::Accepted { .. }) {
        match auth::admit(&ctx, &hello) {
            Ok(a) => admitted = Some(a),
            Err(reason) => {
                answer = HelloAnswer::Refused { host_version: ProtocolVersion::CURRENT, reason }
            }
        }
    }
    let text = serde_json::to_string(&answer).expect("hello answer serialises");
    if ws.send(Message::text(text)).await.is_err() {
        return;
    }
    let Some(admitted) = admitted else {
        let _ = ws.send(close(CloseCode::Policy, "hello refused")).await;
        return;
    };

    let (out, mut out_rx) = mpsc::unbounded_channel();
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let snapshot_format = match &answer {
        HelloAnswer::Accepted { snapshot_format, .. } => *snapshot_format,
        _ => SnapshotFormat::VtReemit,
    };
    let session =
        Session { id, client: admitted.kind, device_name: admitted.device_name, snapshot_format, out };
    // The full roster goes right after the answer, whatever revision the client
    // last saw (a resume with an old revision just gets a fresh full roster).
    // Subscribed above, so a delta may already be queued: skip those <= `sent`.
    let mut sent = match send_roster(&ctx, &mut ws).await {
        Some(rev) => rev,
        None => return,
    };

    // Hello `resume` (JRST-802): re-attach each Open Terminal the client names,
    // from the seq it last saw. Not-Open ids are skipped. Frames queue on the
    // session's channel and are sent by the loop below, after the roster.
    for (terminal_id, last_seq) in &hello.resume {
        let _ = ctx.resume(&session, terminal_id, *last_seq).await;
    }

    loop {
        tokio::select! {
            frame = ws.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    // A malformed or unknown frame has no usable id: skip it.
                    if let Ok(Decoded::Message(req)) = Request::decode(text.as_str()) {
                        let resp = calls::dispatch(&ctx, &session, req).await;
                        let text = ServerMessage::Response(resp).encode();
                        if ws.send(Message::text(text)).await.is_err() { break; }
                    }
                }
                Some(Ok(Message::Binary(bytes))) => session.on_binary(&ctx, &bytes),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            Some(msg) = out_rx.recv() => {
                if ws.send(msg).await.is_err() { break; }
            }
            ev = events.recv() => match ev {
                Ok(Event::RosterDelta { revision, .. }) if revision <= sent => {}
                Ok(event) => {
                    if let Event::RosterDelta { revision, .. } = &event { sent = *revision; }
                    let text = ServerMessage::Event(event).encode();
                    if ws.send(Message::text(text)).await.is_err() { break; }
                }
                // Missed some events: resync with a fresh full roster.
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    match send_roster(&ctx, &mut ws).await {
                        Some(rev) => sent = rev,
                        None => break,
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            _ = stop.changed() => {
                let _ = ws.send(close(CloseCode::Away, "host stopping")).await;
                break;
            }
        }
    }
    // However the connection ended, it stops receiving streams (the loop only
    // leaves by `break`).
    ctx.live.detach_all(session.id);
    ctx.release_input(session.id);
}

/// Send `Event::RosterFull` to this client; returns its revision, or `None` if the socket died.
async fn send_roster(ctx: &Ctx, ws: &mut Connection) -> Option<jait_proto::control::Revision> {
    let r = ctx.roster.snapshot();
    let text =
        ServerMessage::Event(Event::RosterFull { revision: r.revision, terminals: r.terminals })
            .encode();
    ws.send(Message::text(text)).await.ok()?;
    Some(r.revision)
}

/// Read the first text frame as a `Hello`. Anything else closes the connection.
async fn read_hello(ws: &mut Connection) -> Option<Hello> {
    loop {
        match ws.next().await? {
            Ok(Message::Text(text)) => match serde_json::from_str::<Hello>(text.as_str()) {
                Ok(h) => return Some(h),
                Err(_) => {
                    let _ = ws.send(close(CloseCode::Policy, "expected hello")).await;
                    return None;
                }
            },
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {}
            Ok(Message::Binary(_)) => {
                let _ = ws.send(close(CloseCode::Policy, "expected hello")).await;
                return None;
            }
            _ => return None,
        }
    }
}
