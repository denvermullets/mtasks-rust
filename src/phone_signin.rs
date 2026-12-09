//! The "Sign in a phone" sheet's logic (JRAN-131, ADR 0014), plain: what the QR
//! says and what the sheet shows. The view is `views::phone_signin`; the wiring
//! is in `app.rs` (`Message::SignInPhone*`). Not the Host's "Pair a phone"
//! (`host_client::pair`), which pairs a phone with a Terminal Host.
//!
//! # QR payload (read by the phone's QR sign-in, JRAN-132)
//!
//! ```text
//! jait://signin?url=<percent-encoded Rails base URL>&code=<24-char base58 code>
//! ```
//!
//! e.g. `jait://signin?url=https%3A%2F%2Fjait.example.com&code=3mJr7AoUXx2Wqd5Tq9ZhKbPn`.
//! Query values are percent-encoded (RFC 3986 unreserved characters stay). `url`
//! has no trailing slash and no `/api/v1`. The phone decodes both, then calls
//! `POST {url}/api/v1/device_tokens/exchange` with `{"code","name"}` (no auth)
//! and gets `{"token"}`. The code is single use and dies after 5 minutes.

use jait_data::api::device_tokens::PairingCode;

/// What the sheet is showing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Sheet {
    #[default]
    Closed,
    /// Waiting for Rails to mint a code.
    Requesting,
    /// A live code: the QR and its countdown.
    Showing(Code),
    /// No API token is configured, so there is nothing to ask Rails with.
    NotSignedIn,
    /// Rails refused or could not be reached; the text is shown as is.
    Failed(String),
}

/// A code on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    /// The QR's text.
    pub payload: String,
    /// Unix seconds the code dies.
    pub expires_at: u64,
}

/// Rails' code lifetime, used when its `expires_at` cannot be read.
const FALLBACK_TTL_SECS: u64 = 300;

impl Sheet {
    pub fn is_counting(&self) -> bool {
        matches!(self, Sheet::Showing(_))
    }

    /// Seconds left on the code; `None` when there is no code.
    pub fn remaining(&self, now: u64) -> Option<u64> {
        match self {
            Sheet::Showing(c) => Some(c.expires_at.saturating_sub(now)),
            _ => None,
        }
    }

    /// The code ran out (the sheet offers a new one).
    pub fn is_expired(&self, now: u64) -> bool {
        self.remaining(now) == Some(0)
    }

    /// The sheet for Rails' answer. `now` is unix seconds.
    pub fn from_mint(base_url: &str, result: Result<PairingCode, String>, now: u64) -> Sheet {
        match result {
            Ok(minted) => {
                let expires_at = chrono::DateTime::parse_from_rfc3339(&minted.expires_at)
                    .ok()
                    .and_then(|t| u64::try_from(t.timestamp()).ok())
                    .unwrap_or(now + FALLBACK_TTL_SECS);
                Sheet::Showing(Code { payload: payload(base_url, &minted.code), expires_at })
            }
            Err(why) => Sheet::Failed(why),
        }
    }
}

/// The QR's text (format in the module docs).
pub fn payload(base_url: &str, code: &str) -> String {
    format!("jait://signin?url={}&code={}", encode(base_url.trim().trim_end_matches('/')), encode(code))
}

/// Percent-encode everything but unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minted(expires_at: &str) -> PairingCode {
        PairingCode { code: "3mJr7AoUXx2Wqd5Tq9ZhKbPn".into(), expires_at: expires_at.into() }
    }

    #[test]
    fn payload_carries_encoded_base_url_and_code() {
        assert_eq!(
            payload("https://jait.example.com/", "3mJr7AoUXx2Wqd5Tq9ZhKbPn"),
            "jait://signin?url=https%3A%2F%2Fjait.example.com&code=3mJr7AoUXx2Wqd5Tq9ZhKbPn"
        );
        assert_eq!(payload("http://10.0.2.2:3000", "c"), "jait://signin?url=http%3A%2F%2F10.0.2.2%3A3000&code=c");
    }

    #[test]
    fn a_minted_code_shows_with_the_servers_expiry() {
        let s = Sheet::from_mint("http://x", Ok(minted("2026-12-09T10:05:00Z")), 0);
        let Sheet::Showing(c) = &s else { panic!("{s:?}") };
        assert_eq!(c.expires_at, 1_796_810_700);
        assert!(c.payload.starts_with("jait://signin?url=http%3A%2F%2Fx&code="));
        assert!(s.is_counting());
    }

    #[test]
    fn an_unreadable_expiry_falls_back_to_five_minutes() {
        let s = Sheet::from_mint("http://x", Ok(minted("soon")), 1000);
        assert_eq!(s.remaining(1000), Some(300));
    }

    #[test]
    fn the_code_expires_and_stops_the_countdown_math_at_zero() {
        let s = Sheet::from_mint("http://x", Ok(minted("2026-12-09T10:05:00Z")), 0);
        assert!(!s.is_expired(1_796_810_699));
        assert!(s.is_expired(1_796_810_700));
        assert_eq!(s.remaining(1_796_810_900), Some(0));
    }

    #[test]
    fn a_failure_shows_its_text_and_has_no_countdown() {
        let s = Sheet::from_mint("http://x", Err("forbidden: no".into()), 0);
        assert_eq!(s, Sheet::Failed("forbidden: no".into()));
        assert!(!s.is_counting());
        assert_eq!(s.remaining(5), None);
    }
}
