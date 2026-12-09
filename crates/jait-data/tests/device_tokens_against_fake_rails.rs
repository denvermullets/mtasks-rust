//! JRAN-131: the desktop asks Rails for a one-time code that a phone trades for
//! a full user token (ADR 0014). Seen through the public API and the fake Rails.

use jait_data::api::{device_tokens, ApiError};
use jait_data::fake_rails::{FakeRails, Reply};
use serde_json::json;

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

#[test]
fn mints_a_user_code_asking_for_kind_user() {
    let rails = FakeRails::start();
    rails.on("POST", "/api/v1/device_tokens", |_| Reply {
        status: 201,
        body: json!({ "code": "3mJr7AoUXx2Wqd5Tq9ZhKbPn", "expires_at": "2026-12-09T10:05:00Z" }),
    });
    let code = block_on(device_tokens::mint_user_code(&rails.client())).unwrap();
    assert_eq!(code.code, "3mJr7AoUXx2Wqd5Tq9ZhKbPn");
    assert_eq!(code.expires_at, "2026-12-09T10:05:00Z");
    let sent = rails.requests_to("POST", "/api/v1/device_tokens");
    assert_eq!(sent.len(), 1);
    // Without kind, Rails mints only a narrow device code: Q1 must say "user".
    assert_eq!(sent[0].body, Some(json!({ "kind": "user" })));
}

#[test]
fn a_read_only_or_device_token_is_forbidden() {
    let rails = FakeRails::start();
    rails.on("POST", "/api/v1/device_tokens", |_| Reply {
        status: 403,
        body: json!({ "error": "forbidden" }),
    });
    let err = block_on(device_tokens::mint_user_code(&rails.client())).unwrap_err();
    assert!(matches!(err, ApiError::Forbidden(_)), "{err:?}");
}
