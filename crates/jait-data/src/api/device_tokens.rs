use serde::Deserialize;

use super::{ApiClient, ApiError};

/// A one-time pairing code: 24 base58 characters, single use, 5 minutes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PairingCode {
    pub code: String,
    /// ISO 8601, the server's clock.
    pub expires_at: String,
}

/// Ask Rails for a code a phone can trade (`POST /device_tokens/exchange`) for a
/// full read+write all-teams user token (ADR 0014). `kind: "user"` is required:
/// without it Rails mints only a narrow device code. Needs the desktop's own
/// user token; device, host and read-only tokens get 403.
pub async fn mint_user_code(client: &ApiClient) -> Result<PairingCode, ApiError> {
    client
        .post("api/v1/device_tokens", &serde_json::json!({ "kind": "user" }))
        .await
}

/// What the phone gets for a pairing code.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExchangedToken {
    pub token: String,
}

/// Trade a one-time code for a user token (`POST /device_tokens/exchange`), named
/// `name` in the web `/api-tokens` list. Needs no token: use
/// [`ApiClient::anonymous`]. A bad, used or expired code is a 401; too many tries
/// is a 429 (`ApiError::Server { status: 429, .. }`).
pub async fn exchange_code(client: &ApiClient, code: &str, name: &str) -> Result<ExchangedToken, ApiError> {
    client
        .post("api/v1/device_tokens/exchange", &serde_json::json!({ "code": code, "name": name }))
        .await
}
