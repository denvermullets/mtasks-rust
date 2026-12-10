//! The connection task: connect (starting the Host if needed), `hello`, then
//! pump frames both ways until either side closes.

use std::path::Path;
use std::time::Duration;

use futures_util::SinkExt;
use iced::futures::channel::mpsc as iced_mpsc;
use iced::futures::Stream;
use jait_host::store::DataDir;
use jait_host_client::connection::{upgrade, Ended};
use jait_proto::control::ClientKind;
use jait_proto::hello::Hello;
use tokio::net::UnixStream;
use tokio_tungstenite::WebSocketStream;

use super::{login_item, spawn, Event};

/// A fresh Host needs a moment to bind its socket; retry for this long, once,
/// right after spawning it. (Not a poll: it ends as soon as the socket is up.)
const START_WAIT: Duration = Duration::from_secs(5);
const START_STEP: Duration = Duration::from_millis(50);

/// The subscription stream. Emits events until the connection ends, then parks.
pub fn stream(answer: login_item::Answer) -> impl Stream<Item = Event> {
    iced::stream::channel(32, move |mut out: iced_mpsc::Sender<Event>| async move {
        let socket = DataDir::resolve().socket_path();
        let mut child = None;
        let ws = match UnixStream::connect(&socket).await {
            Ok(s) => upgrade(s).await,
            // No Host listening: our own child (unbundled, unasked, "Not now") or
            // the Login Item (register it and wait for launchd).
            Err(_) => match login_item::when_absent(login_item::startup_now(answer)) {
                login_item::Absent::Register => {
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
                login_item::Absent::SpawnChild => spawn_and_connect(&socket, &mut child).await,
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
                    return Err(format!("Host exited at start ({status})"));
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("Host socket never came up: {e}"));
                }
                tokio::time::sleep(START_STEP).await;
            }
        }
    }
}

/// `hello` as the desktop client (with the resume points the app published),
/// then pump until the socket closes.
async fn serve(
    ws: WebSocketStream<UnixStream>,
    out: &mut iced_mpsc::Sender<Event>,
) -> Result<Ended, String> {
    let mut hello = Hello::new(ClientKind::Desktop);
    hello.resume = super::resume::current();
    jait_host_client::connection::serve(ws, &hello, out).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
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
