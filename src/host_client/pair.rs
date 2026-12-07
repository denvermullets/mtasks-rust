//! The "Pair a phone" sheet's logic (JRST-854), plain: what the QR says, what
//! the sheet shows for each Host answer, and the countdown. The sheet's view is
//! `views::pair_phone`; the wiring is in `app.rs` (`Message::PairPhone*`).
//!
//! The QR holds a `jait://pair` URL: the Host's tailnet address, its Rails Host
//! id (once registered) and the one-time token. JRST-866 adds a Rails exchange
//! code: pass it as `exchange_code` to [`payload`] (the one seam; nothing here
//! calls Rails).

use jait_proto::control::{BeginPairingResult, ErrorCode, Outcome, Response};
use qrcode::{Color, EcLevel, QrCode};

/// What the sheet is showing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Sheet {
    /// No sheet open (or none asked for yet).
    #[default]
    Closed,
    /// `begin_pairing` sent; waiting for the Host.
    Starting,
    /// A live token: the QR and its countdown.
    Showing(Code),
    /// The Host answered but has no tailnet address.
    NoTailscale,
    /// The Host is not running / not connected, so there is nothing to pair with.
    HostOffline,
    /// The Host refused or failed; the text is shown as is.
    Failed(String),
}

/// A pairing code on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    /// The QR's text.
    pub payload: String,
    /// Unix seconds the token dies (the Host's clock, same machine).
    pub expires_at: u64,
    /// The token's length in seconds, for "5:00".
    pub ttl_secs: u64,
}

impl Sheet {
    /// Whether closing the sheet must tell the Host to void a token.
    pub fn holds_token(&self) -> bool {
        // `Starting` too: the token may be minted by the time the user closes.
        matches!(self, Sheet::Showing(_) | Sheet::Starting)
    }

    /// Whether a 1 s countdown tick is needed.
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

    /// The code has run out (the sheet offers a new one).
    pub fn is_expired(&self, now: u64) -> bool {
        self.remaining(now) == Some(0)
    }

    /// The sheet for the Host's answer to `begin_pairing`.
    pub fn from_response(response: &Response, exchange_code: Option<&str>) -> Sheet {
        match &response.outcome {
            Outcome::Ok(_) => match response.result_as::<BeginPairingResult>() {
                Some(r) => match payload(&r, exchange_code) {
                    Some(payload) => {
                        Sheet::Showing(Code { payload, expires_at: r.expires_at, ttl_secs: r.ttl_secs })
                    }
                    None => Sheet::NoTailscale,
                },
                None => Sheet::Failed("The Terminal Host sent an answer JAIT could not read.".into()),
            },
            Outcome::Err(e) if e.code == ErrorCode::LocalOnly => {
                Sheet::Failed("Pairing can only be started from this Mac.".into())
            }
            Outcome::Err(e) => Sheet::Failed(e.message.clone()),
        }
    }
}

/// "4:07".
pub fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The QR's text, or `None` when the Host has no tailnet address (a phone could
/// not reach it, so there is no QR to show). `exchange_code` is JRST-866's seam.
pub fn payload(r: &BeginPairingResult, exchange_code: Option<&str>) -> Option<String> {
    let address = r.address.as_deref().filter(|a| !a.is_empty())?;
    let mut url = format!("jait://pair?host={}", encode(address));
    if let Some(id) = r.host_id.as_deref().filter(|i| !i.is_empty()) {
        url.push_str(&format!("&id={}", encode(id)));
    }
    url.push_str(&format!("&token={}", encode(&r.token)));
    if let Some(code) = exchange_code.filter(|c| !c.is_empty()) {
        url.push_str(&format!("&code={}", encode(code)));
    }
    Some(url)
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

/// The QR's dark modules, one row per `Vec` (square). `None` if the text does not fit.
pub fn modules(text: &str) -> Option<Vec<Vec<bool>>> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M).ok()?;
    let width = code.width();
    Some(code.to_colors().chunks(width).map(|row| row.iter().map(|c| *c == Color::Dark).collect()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::{ErrorBody, RequestId};

    fn result(address: Option<&str>, host_id: Option<&str>) -> BeginPairingResult {
        BeginPairingResult {
            address: address.map(Into::into),
            host_id: host_id.map(Into::into),
            token: "ab".repeat(32),
            expires_at: 1300,
            ttl_secs: 300,
        }
    }

    fn ok(r: &BeginPairingResult) -> Response {
        Response::ok(1 as RequestId, r)
    }

    #[test]
    fn payload_has_address_id_and_token() {
        let p = payload(&result(Some("mac.tail.ts.net"), Some("h 1")), None).unwrap();
        assert_eq!(p, format!("jait://pair?host=mac.tail.ts.net&id=h%201&token={}", "ab".repeat(32)));
    }

    #[test]
    fn payload_skips_missing_host_id_and_adds_the_exchange_code() {
        let p = payload(&result(Some("m.ts.net"), None), Some("x/y")).unwrap();
        assert_eq!(p, format!("jait://pair?host=m.ts.net&token={}&code=x%2Fy", "ab".repeat(32)));
    }

    #[test]
    fn no_address_means_no_payload() {
        assert_eq!(payload(&result(None, Some("h")), None), None);
        assert_eq!(payload(&result(Some(""), None), None), None);
    }

    #[test]
    fn answer_without_tailscale_is_explained_not_drawn() {
        assert_eq!(Sheet::from_response(&ok(&result(None, None)), None), Sheet::NoTailscale);
    }

    #[test]
    fn answer_with_address_shows_a_code() {
        match Sheet::from_response(&ok(&result(Some("m.ts.net"), None)), None) {
            Sheet::Showing(c) => assert_eq!((c.expires_at, c.ttl_secs), (1300, 300)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn host_errors_become_a_failed_sheet() {
        let r = Response::err(1, ErrorCode::Internal, "boom");
        assert_eq!(Sheet::from_response(&r, None), Sheet::Failed("boom".into()));
        let r = Response::err(1, ErrorCode::LocalOnly, "x");
        assert!(matches!(Sheet::from_response(&r, None), Sheet::Failed(_)));
        let _ = ErrorBody { code: ErrorCode::Internal, message: String::new() };
    }

    #[test]
    fn countdown_runs_down_and_expires() {
        let s = Sheet::from_response(&ok(&result(Some("m.ts.net"), None)), None);
        assert_eq!(s.remaining(1000), Some(300));
        assert_eq!(s.remaining(1299), Some(1));
        assert!(!s.is_expired(1299));
        assert!(s.is_expired(1300));
        assert!(s.is_expired(9999));
        assert_eq!(Sheet::NoTailscale.remaining(0), None);
        assert_eq!(clock(300), "5:00");
        assert_eq!(clock(247), "4:07");
        assert_eq!(clock(0), "0:00");
    }

    #[test]
    fn only_a_live_or_starting_sheet_voids_on_close() {
        let live = Sheet::from_response(&ok(&result(Some("m.ts.net"), None)), None);
        assert!(live.holds_token());
        assert!(Sheet::Starting.holds_token());
        assert!(!Sheet::NoTailscale.holds_token());
        assert!(!Sheet::Closed.holds_token());
        assert!(live.is_counting() && !Sheet::Starting.is_counting());
    }

    #[test]
    fn qr_is_square_and_fits_a_real_payload() {
        let p = payload(&result(Some("mac.tail.ts.net"), Some("host-123")), Some("code")).unwrap();
        let m = modules(&p).expect("fits");
        assert!(m.len() >= 21);
        assert!(m.iter().all(|row| row.len() == m.len()));
        assert!(m.iter().flatten().any(|d| *d));
    }
}
