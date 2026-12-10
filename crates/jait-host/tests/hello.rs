//! Seam 1: a real client talking to an in-process Host over the socket.
//! This file is the pattern later Host tickets copy: start a `TestHost`,
//! `connect_as`, `call`, assert, `shutdown`.

use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, Event, Outcome};
use jait_proto::hello::{Hello, HelloAnswer, ProtocolVersion, SnapshotFormat};

#[tokio::test]
async fn hello_is_accepted() {
    let host = TestHost::start();
    let mut c = TestClient::connect(host.socket_path()).await;
    let answer = c.hello(Hello::new(ClientKind::Desktop)).await;
    assert_eq!(
        answer,
        HelloAnswer::Accepted {
            host_version: ProtocolVersion::CURRENT,
            snapshot_format: SnapshotFormat::Versioned(1),
            host_id: None,
            device_name: None,
        }
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_registered_host_names_its_rails_host_id_in_the_answer() {
    use jait_host::store::rails::{self, Registration};
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        let reg = Registration { host_id: "host-7".into(), token: "t".into(), base_url: "http://x".into() };
        rails::set(&db, &reg).unwrap();
    }
    let mut c = TestClient::connect(host.socket_path()).await;
    match c.hello(Hello::new(ClientKind::Desktop)).await {
        HelloAnswer::Accepted { host_id, .. } => assert_eq!(host_id.as_deref(), Some("host-7")),
        other => panic!("expected accepted, got {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test]
async fn unsupported_major_is_refused_with_a_reason_and_closed() {
    let host = TestHost::start();
    let mut c = TestClient::connect(host.socket_path()).await;
    let mut hello = Hello::new(ClientKind::Device);
    hello.version = ProtocolVersion { major: ProtocolVersion::CURRENT.major + 5, minor: 0 };
    match c.hello(hello).await {
        HelloAnswer::Refused { reason, .. } => assert!(!reason.is_empty()),
        other => panic!("expected refusal, got {other:?}"),
    }
    c.expect_closed().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_non_hello_first_frame_is_closed() {
    let host = TestHost::start();
    let mut c = TestClient::connect(host.socket_path()).await;
    c.send_text(r#"{"type":"list","id":1}"#.into()).await;
    c.expect_closed().await;
    host.shutdown().await;
}

#[tokio::test]
async fn two_clients_at_once_get_their_own_responses() {
    let host = TestHost::start();
    let mut desktop = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut device = TestClient::connect_as(&host, ClientKind::Device).await;
    // Interleave: both send before either reads.
    let a = desktop.send(Call::List).await;
    let b = device.send(Call::List).await;
    let rb = device.response(b).await;
    let ra = desktop.response(a).await;
    assert_eq!(ra.id, a);
    assert_eq!(rb.id, b);
    assert!(matches!(ra.outcome, Outcome::Ok(_)));
    host.shutdown().await;
}

#[tokio::test]
async fn host_events_reach_every_client() {
    let host = TestHost::start();
    let mut one = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let mut two = TestClient::connect_as(&host, ClientKind::Device).await;
    let event = Event::RosterDelta { revision: 3, upserted: vec![], removed: vec!["t".into()] };
    // Each client first gets the full roster after hello.
    assert!(matches!(one.next_event().await, Event::RosterFull { .. }));
    assert!(matches!(two.next_event().await, Event::RosterFull { .. }));
    host.host().ctx().broadcast(event.clone());
    assert_eq!(one.next_event().await, event);
    assert_eq!(two.next_event().await, event);
    host.shutdown().await;
}

#[tokio::test]
async fn shutdown_closes_clients_and_releases_the_socket() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let path = host.socket_path().to_path_buf();
    host.shutdown().await;
    c.expect_closed().await;
    assert!(!path.exists());
}
