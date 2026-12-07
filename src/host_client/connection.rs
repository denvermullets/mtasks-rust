//! The connection task: connect (starting the Host if needed), `hello`, then
//! pump frames both ways until either side closes.

use std::path::Path;
use std::time::Duration;

use futures_util::{FutureExt, SinkExt, StreamExt};
use iced::futures::channel::mpsc as iced_mpsc;
use iced::futures::Stream;
use jait_host::store::DataDir;
use jait_proto::control::{ClientKind, Decoded, Request, ServerMessage};
use jait_proto::hello::{Hello, HelloAnswer};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::WebSocketStream;

use super::{login_item, spawn, Event, Handle};

/// A fresh Host needs a moment to bind its socket; retry for this long, once,
/// right after spawning it. (Not a poll: it ends as soon as the socket is up.)
const START_WAIT: Duration = Duration::from_secs(5);
const START_STEP: Duration = Duration::from_millis(50);
/// Stop adding to one binary batch past this many bytes (keeps the UI fed during a flood).
const BATCH_BYTES: usize = 512 * 1024;

/// The subscription stream. Emits events until the connection ends, then parks.
pub fn stream(answer: login_item::Answer) -> impl Stream<Item = Event> {
    iced::stream::channel(32, move |mut out: iced_mpsc::Sender<Event>| async move {
        let socket = DataDir::resolve().socket_path();
        let mut child = None;
        let ws = match UnixStream::connect(&socket).await {
            Ok(s) => upgrade(s).await,
            // No Host listening: our own child (dev switch, "Not now") or the
            // Login Item (register it and wait for launchd).
            Err(_) => match login_item::when_absent(login_item::startup_now(answer)) {
                Some(login_item::Absent::Register) => {
                    let registered = tokio::task::spawn_blocking(login_item::register_now).await;
                    match registered.map(login_item::after_register) {
                        Ok(login_item::AfterRegister::Connect) => connect_fresh(&socket, None).await,
                        // The user turned the Login Item off: run our own child.
                        Ok(login_item::AfterRegister::SpawnChild) => {
                            spawn_and_connect(&socket, &mut child).await
                        }
                        Ok(login_item::AfterRegister::Fail(why)) => Err(why),
                        Err(e) => Err(e.to_string()),
                    }
                }
                Some(login_item::Absent::SpawnChild) => spawn_and_connect(&socket, &mut child).await,
                None => Err("the Terminal host is not enabled".into()),
            },
        };
        let result = match ws {
            Ok(ws) => serve(ws, &mut out).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(Ended::Closed) => {
                let _ = out.send(Event::Disconnected).await;
            }
            // `serve` already sent the Refused event.
            Ok(Ended::Refused) => {}
            Err(e) => {
                let _ = out.send(Event::Failed(e)).await;
            }
        }
        // Hold the child (kill_on_drop) and the subscription open: reconnecting
        // is JRST-817's job, and a finished stream would be restarted by iced.
        let _child = child;
        std::future::pending::<()>().await;
    })
}

async fn spawn_and_connect(
    socket: &Path,
    child: &mut Option<tokio::process::Child>,
) -> Result<WebSocketStream<UnixStream>, String> {
    *child = Some(spawn::start()?);
    connect_fresh(socket, child.as_mut()).await
}

async fn upgrade(stream: UnixStream) -> Result<WebSocketStream<UnixStream>, String> {
    tokio_tungstenite::client_async("ws://host/", stream)
        .await
        .map(|(ws, _)| ws)
        .map_err(|e| format!("websocket handshake failed: {e}"))
}

async fn connect_fresh(
    socket: &Path,
    mut child: Option<&mut tokio::process::Child>,
) -> Result<WebSocketStream<UnixStream>, String> {
    let deadline = tokio::time::Instant::now() + START_WAIT;
    loop {
        match UnixStream::connect(socket).await {
            Ok(s) => return upgrade(s).await,
            Err(e) => {
                if let Some(Ok(Some(status))) = child.as_deref_mut().map(|c| c.try_wait()) {
                    return Err(format!("dev Host exited at start ({status})"));
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("dev Host socket never came up: {e}"));
                }
                tokio::time::sleep(START_STEP).await;
            }
        }
    }
}

/// How a served connection ended.
enum Ended {
    Closed,
    /// The Host refused `hello`; the `Refused` event is already sent.
    Refused,
}

/// `hello` as the desktop client, then pump until the socket closes. `Err` is
/// a socket error.
async fn serve(
    mut ws: WebSocketStream<UnixStream>,
    out: &mut iced_mpsc::Sender<Event>,
) -> Result<Ended, String> {
    let mut hello = Hello::new(ClientKind::Desktop);
    hello.resume = super::resume::current();
    let hello = serde_json::to_string(&hello).map_err(|e| e.to_string())?;
    ws.send(Ws::text(hello)).await.map_err(|e| format!("hello send failed: {e}"))?;
    loop {
        match ws.next().await {
            Some(Ok(Ws::Text(t))) => match serde_json::from_str::<HelloAnswer>(t.as_str()) {
                Ok(HelloAnswer::Accepted { .. }) => break,
                Ok(HelloAnswer::Refused { host_version, reason }) => {
                    let _ = out.send(Event::Refused { host: host_version, reason }).await;
                    return Ok(Ended::Refused);
                }
                _ => return Err("unrecognised hello answer".into()),
            },
            Some(Ok(Ws::Close(_))) | None => return Err("Host closed before hello answer".into()),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(format!("socket error before hello answer: {e}")),
        }
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<Request>();
    // Held so `rx` stays open even if the app drops every Handle.
    let handle = Handle::new(tx);
    if out.send(Event::Connected(handle.clone())).await.is_err() {
        return Ok(Ended::Closed);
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
                        return Ok(Ended::Closed);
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
                                    return Ok(Ended::Closed);
                                }
                                match ServerMessage::decode(t.as_str()) {
                                    Ok(Decoded::Message(ServerMessage::Response(r))) => {
                                        if out.send(Event::Response(r)).await.is_err() {
                                            return Ok(Ended::Closed);
                                        }
                                    }
                                    Ok(Decoded::Message(ServerMessage::Event(e))) => {
                                        if out.send(Event::Host(e)).await.is_err() {
                                            return Ok(Ended::Closed);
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
                        return Ok(Ended::Closed);
                    }
                    if closed {
                        return Ok(Ended::Closed);
                    }
                }
                Some(Ok(Ws::Ping(_) | Ws::Pong(_) | Ws::Frame(_))) => {}
                Some(Ok(Ws::Close(_))) | None => return Ok(Ended::Closed),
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
    use jait_host::testing::TestHost;
    use jait_proto::control::Call;

    #[tokio::test(flavor = "multi_thread")]
    async fn connects_says_hello_and_round_trips_a_call() {
        let host = TestHost::start();
        let stream = UnixStream::connect(host.socket_path()).await.unwrap();
        let ws = upgrade(stream).await.unwrap();
        let (mut tx, mut rx) = iced_mpsc::channel(8);
        let task = tokio::spawn(async move { serve(ws, &mut tx).await });

        let handle = match rx.next().await {
            Some(Event::Connected(h)) => h,
            other => panic!("expected Connected, got {other:?}"),
        };
        let id = handle.call(Call::List);
        loop {
            match rx.next().await {
                Some(Event::Response(r)) => {
                    assert_eq!(r.id, id);
                    break;
                }
                Some(Event::Host(_)) => {}
                other => panic!("expected Response, got {other:?}"),
            }
        }
        host.shutdown().await;
        assert!(task.await.unwrap().is_ok());
    }
}
