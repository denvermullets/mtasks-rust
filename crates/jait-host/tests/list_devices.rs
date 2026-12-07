use jait_host::store::devices::{self, PairedDevice};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, DevicesResult};

fn device(id: &str, stable: &str, at: i64) -> PairedDevice {
    PairedDevice {
        id: id.into(),
        name: format!("phone-{id}"),
        stable_id: stable.into(),
        login: "me@example.com".into(),
        secret_hash: devices::hash_secret("s3cret"),
        paired_at: at,
        last_seen: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_the_store_without_secrets() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let empty = c.call(Call::ListDevices).await.result_as::<DevicesResult>().unwrap();
    assert!(empty.devices.is_empty());
    {
        let db = host.host().ctx().db.lock().unwrap();
        devices::pair(&db, &device("a", "n1", 10)).unwrap();
        devices::pair(&db, &device("b", "n2", 20)).unwrap();
    }
    let raw = c.call(Call::ListDevices).await;
    let r = raw.clone().result_as::<DevicesResult>().unwrap();
    let ids: Vec<_> = r.devices.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(r.devices[0].name, "phone-a");
    assert_eq!(r.devices[0].login, "me@example.com");
    assert_eq!(r.devices[0].paired_at, 10);
    assert!(!format!("{raw:?}").contains("secret_hash"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_changed_reaches_clients() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let _ = c.next_event().await; // RosterFull
    host.host().ctx().devices_changed();
    assert_eq!(c.next_event().await, jait_proto::control::Event::DevicesChanged {});
    host.shutdown().await;
}
