//! An unauthenticated peer must get through the upgrade and send `hello` within
//! the deadline, or it is closed (JRST-789, JRST-850).

use std::time::Duration;

use jait_host::testing::{TestClient, TestHost};
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;

#[tokio::test]
async fn a_peer_that_never_upgrades_is_dropped() {
    let host = TestHost::start();
    host.host().ctx().set_hello_timeout(Duration::from_millis(200));
    let mut stream = UnixStream::connect(host.socket_path()).await.unwrap();
    let mut buf = [0u8; 16];
    let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buf))
        .await
        .expect("the Host should drop a silent peer")
        .unwrap_or(0);
    assert_eq!(n, 0, "closed without a reply");
    host.shutdown().await;
}

#[tokio::test]
async fn a_peer_that_upgrades_but_never_sends_hello_is_closed() {
    let host = TestHost::start();
    host.host().ctx().set_hello_timeout(Duration::from_millis(200));
    let mut c = TestClient::connect(host.socket_path()).await;
    c.expect_closed().await;
    host.shutdown().await;
}
