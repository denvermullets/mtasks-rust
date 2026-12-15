//! The Host reports to Rails once the desktop registers it (ADR 0012): a real
//! Host, a real local client, and a fake Rails that records each request.

use std::time::Duration;

use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, Outcome, RailsResult};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// One request as the fake Rails saw it.
#[derive(Debug)]
struct Seen {
    method: String,
    path: String,
    auth: Option<String>,
    body: Value,
}

/// A one-request-per-connection HTTP/1.1 server answering every request with
/// `status`. Returns its base URL and the requests it receives.
async fn fake_rails(status: u16) -> (String, mpsc::UnboundedReceiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let header = |name: &str| {
                    head.lines()
                        .find(|l| l.to_ascii_lowercase().starts_with(&format!("{name}:")))
                        .map(|l| l[name.len() + 1..].trim().to_string())
                };
                let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                while buf.len() < head_end + len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let mut first = head.lines().next().unwrap_or_default().split(' ');
                let seen = Seen {
                    method: first.next().unwrap_or_default().into(),
                    path: first.next().unwrap_or_default().into(),
                    auth: header("authorization"),
                    body: serde_json::from_slice(&buf[head_end..]).unwrap_or(Value::Null),
                };
                let _ = tx.send(seen);
                let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    (base, rx)
}

async fn next(rx: &mut mpsc::UnboundedReceiver<Seen>) -> Seen {
    tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("a report within 10 s").unwrap()
}

async fn desktop(host: &TestHost) -> TestClient {
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let _ = c.next_event().await; // RosterFull
    c
}

fn done(o: &Outcome) {
    assert!(matches!(o, Outcome::Ok(_)), "{o:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn set_rails_starts_reporting_in_the_shape_rails_accepts() {
    let (base, mut rx) = fake_rails(204).await;
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    let set = Call::SetRails { host_id: "7".into(), token: "host-token".into(), base_url: format!("{base}/") };
    done(&c.call(set).await.outcome);

    let r = next(&mut rx).await;
    assert_eq!((r.method.as_str(), r.path.as_str()), ("PUT", "/api/v1/hosts/7/state"));
    assert_eq!(r.auth.as_deref(), Some("Bearer host-token"));
    // Exactly Hosts::ApplyReport's REPORT_KEYS; it refuses anything else.
    let mut keys: Vec<&str> = r.body.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, ["host_id", "notify", "protocol_version", "status", "terminals"]);
    assert_eq!(r.body["host_id"], "7");
    assert!(r.body["protocol_version"].as_u64().is_some_and(|v| v > 0));
    assert_eq!(r.body["status"], "online");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rails_answers_the_registration_without_its_token_and_clear_forgets_it() {
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    let empty = c.call(Call::Rails {}).await.result_as::<RailsResult>().unwrap();
    assert_eq!(empty, RailsResult::default());

    let set = Call::SetRails { host_id: "7".into(), token: "SECRET".into(), base_url: "http://127.0.0.1:9".into() };
    done(&c.call(set).await.outcome);
    let got = c.call(Call::Rails {}).await;
    assert!(!format!("{got:?}").contains("SECRET"));
    let got = got.result_as::<RailsResult>().unwrap();
    assert_eq!((got.host_id.as_deref(), got.base_url.as_deref()), (Some("7"), Some("http://127.0.0.1:9")));

    done(&c.call(Call::ClearRails {}).await.outcome);
    assert_eq!(c.call(Call::Rails {}).await.result_as::<RailsResult>().unwrap(), RailsResult::default());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_field_is_invalid() {
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    let set = Call::SetRails { host_id: "7".into(), token: " ".into(), base_url: "http://x".into() };
    assert!(matches!(c.call(set).await.outcome, Outcome::Err(_)));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_token_forgets_the_registration() {
    let (base, mut rx) = fake_rails(401).await;
    let host = TestHost::start();
    let mut c = desktop(&host).await;
    done(&c.call(Call::SetRails { host_id: "7".into(), token: "old".into(), base_url: base }).await.outcome);
    let _ = next(&mut rx).await;
    for _ in 0..50 {
        if c.call(Call::Rails {}).await.result_as::<RailsResult>().unwrap() == RailsResult::default() {
            host.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the registration was kept after a 401");
}
