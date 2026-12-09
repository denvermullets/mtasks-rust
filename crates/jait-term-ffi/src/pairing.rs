//! Reading a scanned "Pair a phone" QR (ADR 0022). The parsing itself lives in
//! `jait_host_client::pair` (shared with the desktop's QR writer); this is the
//! UniFFI shape of it.

use jait_host_client::pair::{self, ParseError};

use crate::TermError;

/// What a Pair a phone QR names: where to dial and the one-time token.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairTarget {
    /// The Host's tailnet address.
    pub address: String,
    /// The Host's id, `None` when the Mac was not registered with Rails yet.
    pub host_id: Option<String>,
    /// The one-time pairing token.
    pub token: String,
    /// The Mac's name (first label of the tailnet name for an older desktop).
    pub name: String,
}

/// Parse a scanned QR text. A Sign in a phone code gives
/// [`TermError::WrongKindSignInCode`]; anything else that is not a Pair a phone
/// code gives [`TermError::NotJaitCode`]. Pure: no `TermCore` needed.
#[uniffi::export]
pub fn parse_pair_code(text: String) -> Result<PairTarget, TermError> {
    match pair::parse_payload(&text) {
        Ok(t) => Ok(PairTarget { address: t.address, host_id: t.host_id, token: t.token, name: t.name }),
        Err(ParseError::SignInCode) => Err(TermError::WrongKindSignInCode),
        Err(ParseError::NotJait) => Err(TermError::NotJaitCode),
    }
}
