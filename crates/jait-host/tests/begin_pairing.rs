use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{BeginPairingResult, Call, ClientKind, ErrorCode, Outcome};

fn fake_address(host: &TestHost) {
    host.host()
        .ctx()
        .pairing
        .set_address_source(std::sync::Arc::new(|| Some("mac.test.ts.net".into())));
}

#[tokio::test(flavor = "multi_thread")]
async fn desktop_gets_a_token_and_address() {
    let host = TestHost::start();
    fake_address(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let r = c.call(Call::BeginPairing).await.result_as::<BeginPairingResult>().unwrap();
    assert_eq!(r.address.as_deref(), Some("mac.test.ts.net"));
    assert_eq!(r.ttl_secs, 300);
    assert_eq!(r.token.len(), 64);
    let live = host.host().ctx().pairing.live().unwrap();
    assert_eq!((live.token, live.expires_at, live.used), (r.token, r.expires_at, false));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn second_call_voids_the_first_token() {
    let host = TestHost::start();
    fake_address(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let a = c.call(Call::BeginPairing).await.result_as::<BeginPairingResult>().unwrap();
    let b = c.call(Call::BeginPairing).await.result_as::<BeginPairingResult>().unwrap();
    assert_ne!(a.token, b.token);
    let p = &host.host().ctx().pairing;
    assert!(!p.spend(&a.token));
    assert!(p.spend(&b.token));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn device_client_is_refused_and_no_token_is_minted() {
    let host = TestHost::start();
    fake_address(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    match c.call(Call::BeginPairing).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected refusal, got {other:?}"),
    }
    assert!(host.host().ctx().pairing.live().is_none());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn end_pairing_voids_the_token() {
    use jait_proto::control::Done;
    let host = TestHost::start();
    fake_address(&host);
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let a = c.call(Call::BeginPairing).await.result_as::<BeginPairingResult>().unwrap();
    assert!(c.call(Call::EndPairing).await.result_as::<Done>().is_some());
    assert!(!host.host().ctx().pairing.spend(&a.token));
    // Ending with nothing live is fine.
    assert!(c.call(Call::EndPairing).await.result_as::<Done>().is_some());
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn device_cannot_end_pairing() {
    let host = TestHost::start();
    fake_address(&host);
    let mut owner = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let a = owner.call(Call::BeginPairing).await.result_as::<BeginPairingResult>().unwrap();
    let mut c = TestClient::connect_as(&host, ClientKind::Device).await;
    match c.call(Call::EndPairing).await.outcome {
        Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly),
        other => panic!("expected refusal, got {other:?}"),
    }
    assert!(host.host().ctx().pairing.spend(&a.token));
    host.shutdown().await;
}
