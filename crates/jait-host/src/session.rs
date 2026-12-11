//! One client connection: `hello`, then request/response and pushed frames.
//!
//! Framing (ADR 0011): the first text frame is a bare-JSON `Hello`; the Host
//! answers with a bare-JSON `HelloAnswer`. After an accepted hello, text frames
//! are control `Request`s (answered by id via `calls::dispatch`) and binary
//! frames are stream data (no handler yet; stream tickets add one in
//! `Session::on_binary`). A refused or malformed hello gets a Close frame.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use jait_proto::control::{ClientKind, Decoded, Event, Request, ServerMessage};
use jait_proto::hello::{self, Hello, HelloAnswer, ProtocolVersion, SnapshotFormat};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;

use crate::auth::{self, Verdict};
use crate::backlog::Backlog;
use crate::calls;
use crate::host::Ctx;
use crate::tailnet::Origin;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;

/// How long an unauthenticated peer has to finish the upgrade and send `hello`
/// before it is dropped (the approval wait has its own, longer limit).
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// What a call handler knows about the connection it is serving.
pub struct Session {
    /// Unique per connection for the life of the process (stream bookkeeping).
    pub id: u64,
    pub client: ClientKind,
    pub device_name: Option<String>,
    /// The Paired device's id (`None` for the desktop); JRST-857.
    pub device_id: Option<String>,
    /// How the connection arrived; `Tailnet` carries the WhoIs identity (JRST-850).
    pub origin: Origin,
    /// What the hello negotiated for catch-up snapshots (JRST-784/814): sent on
    /// attach, resume and catch-up. `VtReemit` when the client reads no format
    /// the Host writes.
    pub snapshot_format: SnapshotFormat,
    out: mpsc::UnboundedSender<Out>,
}

/// One queued message. Live stream frames carry a [`Charge`] so the writer can
/// free the client's backlog as it sends, or discard the frame if the backlog
/// was dropped for a catch-up snapshot (JRST-803).
struct Out {
    msg: Message,
    charge: Option<Charge>,
}

struct Charge {
    backlog: Arc<Mutex<Backlog>>,
    generation: u64,
    len: usize,
}

impl Out {
    fn plain(msg: Message) -> Out {
        Out { msg, charge: None }
    }
}

impl Charge {
    /// True if the backlog was dropped since this frame was queued: do not send it.
    fn stale(&self) -> bool {
        self.backlog.lock().unwrap_or_else(|p| p.into_inner()).is_stale(self.generation)
    }

    /// Leaving the queue (sent or discarded): free its bytes.
    fn done(self) {
        self.backlog.lock().unwrap_or_else(|p| p.into_inner()).sent(self.generation, self.len);
    }
}

/// A cloneable handle for pushing binary stream frames to one client from any
/// thread (the per-Terminal runtime holds one per attached session).
#[derive(Clone)]
pub struct Sink(mpsc::UnboundedSender<Out>);

impl Sink {
    /// Queue a binary frame; false once the connection is gone.
    pub fn send_binary(&self, bytes: Vec<u8>) -> bool {
        self.0.send(Out::plain(Message::binary(bytes))).is_ok()
    }

    /// Queue a live frame charged to `backlog` under `generation` (the value
    /// `Backlog::charge` returned). False once the connection is gone.
    pub fn send_charged(&self, bytes: Vec<u8>, backlog: &Arc<Mutex<Backlog>>, generation: u64) -> bool {
        let charge = Charge { backlog: backlog.clone(), generation, len: bytes.len() };
        self.0.send(Out { msg: Message::binary(bytes), charge: Some(charge) }).is_ok()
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
        let _ = self.out.send(Out::plain(Message::text(text)));
    }

    /// Push a binary stream frame to this client.
    pub fn send_binary(&self, bytes: Vec<u8>) {
        let _ = self.out.send(Out::plain(Message::binary(bytes)));
    }

    /// Handle a binary frame from the client (stream input). No stream yet.
    fn on_binary(&self, _ctx: &Ctx, _bytes: &[u8]) {}
}

fn refused(r: auth::Refusal) -> HelloAnswer {
    HelloAnswer::Refused { host_version: ProtocolVersion::CURRENT, reason: r.reason, code: r.code }
}

fn close(code: CloseCode, reason: &str) -> Message {
    Message::Close(Some(CloseFrame { code, reason: reason.to_string().into() }))
}

/// Serve one upgraded connection until it closes or the Host stops.
pub async fn serve<S>(
    ctx: Arc<Ctx>,
    mut ws: WebSocketStream<S>,
    mut stop: watch::Receiver<bool>,
    origin: Origin,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let hello = tokio::select! {
        r = tokio::time::timeout(ctx.hello_timeout(), read_hello(&mut ws)) => match r {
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
    let mut new_secret = None;
    if matches!(answer, HelloAnswer::Accepted { .. }) {
        match auth::admit(&ctx, &hello, &origin).await {
            Ok(Verdict::Admitted(a)) => admitted = Some(a),
            Ok(Verdict::Approval(req)) => match wait_for_approval(&ctx, &mut ws, &mut stop, req).await {
                Ok(Some((a, secret))) => {
                    admitted = Some(a);
                    new_secret = Some(secret);
                }
                Ok(None) => return,
                Err(r) => answer = refused(r),
            },
            Err(r) => answer = refused(r),
        }
    }
    // A newly approved device gets its secret now, once.
    if let (Some(device_secret), HelloAnswer::Accepted { host_version, snapshot_format, .. }) =
        (new_secret, &answer)
    {
        answer = HelloAnswer::Paired {
            host_version: *host_version,
            snapshot_format: *snapshot_format,
            device_secret,
            host_id: None,
            device_name: None,
        };
    }
    // Tell the client which Rails Host this is, when it has registered (ADR 0022).
    if let HelloAnswer::Accepted { host_id: id, .. } | HelloAnswer::Paired { host_id: id, .. } =
        &mut answer
    {
        *id = crate::store::rails::get(&crate::locked(&ctx.db)).ok().flatten().map(|r| r.host_id);
    }
    // A Paired device is told the name the Host stores for it (K9), read fresh
    // from its record on every connection so a rename shows on reconnect.
    if let Some(device_id) = admitted.as_ref().and_then(|a| a.device_id.as_deref()) {
        if let HelloAnswer::Accepted { device_name: n, .. } | HelloAnswer::Paired { device_name: n, .. } =
            &mut answer
        {
            *n = crate::store::devices::get(&crate::locked(&ctx.db), device_id).ok().flatten().map(|d| d.name);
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
        HelloAnswer::Accepted { snapshot_format, .. } | HelloAnswer::Paired { snapshot_format, .. } => {
            *snapshot_format
        }
        _ => SnapshotFormat::VtReemit,
    };
    let session = Session {
        id,
        client: admitted.kind,
        device_name: admitted.device_name,
        device_id: admitted.device_id,
        origin,
        snapshot_format,
        out,
    };
    // A device connection can be ended from outside (removed, unpaired, voided).
    // While it lives, a desktop connection can be asked to open Tabs.
    let _desktop = (session.client == ClientKind::Desktop).then(|| ctx.tab_requests.desktop_connected());
    let mut kill = match &session.device_id {
        Some(device) => Some(ctx.device_sessions.register(session.id, device)),
        None => None,
    };
    // The full roster goes right after the answer, whatever revision the client
    // last saw (a resume with an old revision just gets a fresh full roster).
    // Subscribed above, so a delta may already be queued: skip those <= `sent`.
    let mut sent = match send_roster(&ctx, &mut ws).await {
        Some(rev) => rev,
        None => return,
    };

    // A desktop that connects while a device waits for Approve shows it too.
    if session.client == ClientKind::Desktop {
        for p in ctx.pairing.pending() {
            let ev = Event::Pairing { pairing_id: p.pairing_id, node_name: p.node_name, login: p.login };
            if ws.send(Message::text(ServerMessage::Event(ev).encode())).await.is_err() {
                return;
            }
        }
    }

    // A waiting Host upgrade (JRST-842): the desktop shows its restart action.
    if ctx.is_update_waiting() {
        let text = ServerMessage::Event(Event::UpdateWaiting { waiting: true }).encode();
        if ws.send(Message::text(text)).await.is_err() {
            return;
        }
    }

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
            Some(Out { msg, charge }) = out_rx.recv() => {
                let mut failed = false;
                if !charge.as_ref().is_some_and(Charge::stale) {
                    failed = ws.send(msg).await.is_err();
                }
                if let Some(c) = charge { c.done(); }
                if failed { break; }
            }
            ev = events.recv() => match ev {
                Ok(Event::RosterDelta { revision, .. }) if revision <= sent => {}
                // Who is asking to pair is for the owner at the Mac only.
                Ok(Event::Pairing { .. } | Event::PairingEnded { .. })
                    if session.client == ClientKind::Device => {}
                // Only the desktop app opens Tabs.
                Ok(Event::OpenTab { .. }) if session.client == ClientKind::Device => {}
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
            _ = async {
                match kill.as_mut() {
                    Some(k) => { let _ = k.changed().await; }
                    None => std::future::pending::<()>().await,
                }
            } => {
                let _ = ws.send(close(CloseCode::Policy, "device removed")).await;
                break;
            }
        }
    }
    ctx.device_sessions.unregister(session.id);
    // However the connection ended, it stops receiving streams (the loop only
    // leaves by `break`).
    ctx.live.detach_all(session.id);
    ctx.release_input(session.id);
}

/// Hold a device that presented a valid pairing token until the owner decides
/// (JRST-853, ADR 0010). The token is spent first, so approve, deny and timeout
/// all leave it spent. `Ok(Some)` = approved and stored; `Err(reason)` = refuse
/// the device; `Ok(None)` = the device went away.
async fn wait_for_approval<S: AsyncRead + AsyncWrite + Unpin>(
    ctx: &Ctx,
    ws: &mut WebSocketStream<S>,
    stop: &mut watch::Receiver<bool>,
    req: auth::NeedsApproval,
) -> Result<Option<(auth::Admitted, String)>, auth::Refusal> {
    if !ctx.pairing.spend(&req.token) {
        return Err(auth::token_spent());
    }
    let (info, mut decision) = ctx.pairing.hold(&req.who.node_name, &req.who.login);
    let pending = HelloAnswer::Pending {
        host_version: ProtocolVersion::CURRENT,
        message: "waiting for approval on the Mac".to_string(),
    };
    let text = serde_json::to_string(&pending).expect("hello answer serialises");
    if ws.send(Message::text(text)).await.is_err() {
        ctx.pairing.release(&info.pairing_id);
        return Ok(None);
    }
    ctx.broadcast(Event::Pairing {
        pairing_id: info.pairing_id.clone(),
        node_name: info.node_name.clone(),
        login: info.login.clone(),
    });
    let timeout = tokio::time::sleep(ctx.pairing.approval_timeout());
    tokio::pin!(timeout);
    let outcome = loop {
        tokio::select! {
            d = &mut decision => break Some(d.unwrap_or(false)),
            _ = &mut timeout => break None,
            _ = stop.changed() => {
                ctx.pairing.release(&info.pairing_id);
                ctx.broadcast(Event::PairingEnded { pairing_id: info.pairing_id });
                return Ok(None);
            }
            frame = ws.next() => match frame {
                // The device gave up: forget it.
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                    ctx.pairing.release(&info.pairing_id);
                    ctx.broadcast(Event::PairingEnded { pairing_id: info.pairing_id });
                    return Ok(None);
                }
                Some(Ok(_)) => {}
            },
        }
    };
    ctx.pairing.release(&info.pairing_id);
    ctx.broadcast(Event::PairingEnded { pairing_id: info.pairing_id });
    match outcome {
        Some(true) => auth::approve(ctx, &req.who).map(Some),
        Some(false) => Err(auth::denied()),
        None => Err(auth::approval_timed_out()),
    }
}

/// Send `Event::RosterFull` to this client; returns its revision, or `None` if the socket died.
async fn send_roster<S: AsyncRead + AsyncWrite + Unpin>(
    ctx: &Ctx,
    ws: &mut WebSocketStream<S>,
) -> Option<jait_proto::control::Revision> {
    let r = ctx.roster.snapshot();
    let text =
        ServerMessage::Event(Event::RosterFull { revision: r.revision, terminals: r.terminals })
            .encode();
    ws.send(Message::text(text)).await.ok()?;
    Some(r.revision)
}

/// Read the first text frame as a `Hello`. Anything else closes the connection.
async fn read_hello<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Option<Hello> {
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
