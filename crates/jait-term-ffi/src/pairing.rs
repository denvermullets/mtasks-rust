//! Reading a scanned "Pair a phone" QR (ADR 0022). The parsing itself lives in
//! `jait_host_client::pair` (shared with the desktop's QR writer); this is the
//! UniFFI shape of it.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jait_host_client::pair::{self, ParseError};
use jait_proto::hello::RefuseCode;

use crate::changes::TermChange;
use crate::handshake::{self, Ended, Endpoint};
use crate::hosts::PairedHost;
use crate::{TermCore, TermError};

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

/// Why a Host refused a pairing, for the app to act on without reading English
/// (mirrors `jait_proto::hello::RefuseCode`, ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RefuseKind {
    UnsupportedVersion,
    NotADevice,
    LoginUnknown,
    Unavailable,
    Tagged,
    SharedIn,
    DifferentLogin,
    PairingVoid,
    NothingPresented,
    UnknownSecret,
    WrongNode,
    UnknownToken,
    TokenExpired,
    TokenUsed,
    /// The owner pressed Deny on the Mac.
    Denied,
    /// Nobody approved in time.
    ApprovalTimedOut,
    Unknown,
}

impl From<RefuseCode> for RefuseKind {
    fn from(c: RefuseCode) -> Self {
        use RefuseCode as C;
        match c {
            C::UnsupportedVersion => Self::UnsupportedVersion,
            C::NotADevice => Self::NotADevice,
            C::LoginUnknown => Self::LoginUnknown,
            C::Unavailable => Self::Unavailable,
            C::Tagged => Self::Tagged,
            C::SharedIn => Self::SharedIn,
            C::DifferentLogin => Self::DifferentLogin,
            C::PairingVoid => Self::PairingVoid,
            C::NothingPresented => Self::NothingPresented,
            C::UnknownSecret => Self::UnknownSecret,
            C::WrongNode => Self::WrongNode,
            C::UnknownToken => Self::UnknownToken,
            C::TokenExpired => Self::TokenExpired,
            C::TokenUsed => Self::TokenUsed,
            C::Denied => Self::Denied,
            C::ApprovalTimedOut => Self::ApprovalTimedOut,
            C::Unknown => Self::Unknown,
        }
    }
}

/// Where a pairing is. `Connecting` and `Pending` are progress; the rest end it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PairProgress {
    /// Dialing the Host (10 s limit).
    Connecting,
    /// The Mac is asking its owner to Approve; `host_name` is the Mac's name.
    Pending { host_name: String },
    /// Approved: the secret is in the secret store and the Host is in `hosts()`.
    Paired { host: PairedHost },
    /// The Host said no (Deny, approval timeout, wrong account, ...).
    Refused { code: RefuseKind, reason: String },
    /// No connection, or it broke or timed out before the Host answered.
    CantReach { detail: String },
    /// The code is expired, already used, or not one this Host knows.
    CodeExpired,
    /// `cancel_pairing` was called. Nothing was stored.
    Cancelled,
}

/// Registered per `pair` call. Called on the thread running `pair`, in order.
#[uniffi::export(with_foreign)]
pub trait PairListener: Send + Sync {
    fn on_progress(&self, progress: PairProgress);
}

/// Test and tuning knobs; the app never touches these.
pub(crate) struct PairSettings {
    pub(crate) endpoint: Option<Endpoint>,
    pub(crate) connect_timeout: Duration,
}

impl Default for PairSettings {
    fn default() -> Self {
        Self { endpoint: None, connect_timeout: handshake::CONNECT_TIMEOUT }
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[uniffi::export]
impl TermCore {
    /// Pair with the Host a scanned code names. BLOCKING until the pairing ends
    /// (the Mac's owner may take minutes to Approve): call it off the main
    /// thread, never from a callback. Progress (`Connecting`, `Pending`, then the
    /// end state) goes to `listener` as it happens; the end state is also the
    /// return value. `Err` is only for a storage or secret-store failure, in
    /// which case nothing is kept. Pairing a Host again replaces its entry.
    /// Only one pairing runs at a time (`TermException.PairingBusy`).
    pub fn pair(&self, target: PairTarget, listener: Arc<dyn PairListener>) -> Result<PairProgress, TermError> {
        let cancel = Arc::new(tokio::sync::Notify::new());
        {
            let mut slot = self.pairing.lock().unwrap();
            if slot.is_some() {
                return Err(TermError::PairingBusy);
            }
            *slot = Some(cancel.clone());
        }
        let result = self.run_pairing(&target, &listener, &cancel);
        *self.pairing.lock().unwrap() = None;
        result
    }

    /// Drop a running `pair` connection; it returns `Cancelled` and stores
    /// nothing. Safe to call from any thread, and when nothing is running.
    pub fn cancel_pairing(&self) {
        if let Some(c) = self.pairing.lock().unwrap().as_ref() {
            c.notify_one();
        }
    }
}

impl TermCore {
    fn run_pairing(
        &self,
        target: &PairTarget,
        listener: &Arc<dyn PairListener>,
        cancel: &tokio::sync::Notify,
    ) -> Result<PairProgress, TermError> {
        let (endpoint, timeout) = {
            let s = self.pair_settings.lock().unwrap();
            (s.endpoint.clone().unwrap_or(Endpoint::Tailnet { address: target.address.clone() }), s.connect_timeout)
        };
        listener.on_progress(PairProgress::Connecting);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| TermError::Setup(e.to_string()))?;
        let ended = rt.block_on(handshake::run(&endpoint, &target.token, timeout, cancel, || {
            listener.on_progress(PairProgress::Pending { host_name: target.name.clone() })
        }));
        let outcome = match ended {
            Ended::Paired { device_secret, host_id, device_name } => {
                // The Host's own id wins; then the QR's; an unregistered Host is keyed by its address.
                let host_id = host_id.or_else(|| target.host_id.clone()).unwrap_or_else(|| target.address.clone());
                let host = PairedHost {
                    host_id,
                    name: target.name.clone(),
                    tailnet_name: target.address.clone(),
                    paired_at: now_secs(),
                    last_connected: None,
                    not_paired: false,
                };
                self.store_pairing(&host, device_secret)?;
                // K9: the Host told us our name; hold it from now, not from the first connect.
                self.screen.set_host_name(&host.host_id, device_name);
                PairProgress::Paired { host }
            }
            Ended::Refused { code: RefuseCode::TokenExpired | RefuseCode::UnknownToken | RefuseCode::TokenUsed, .. } => {
                PairProgress::CodeExpired
            }
            Ended::Refused { code, reason } => PairProgress::Refused { code: code.into(), reason },
            Ended::CantReach(detail) => PairProgress::CantReach { detail },
            Ended::Cancelled => PairProgress::Cancelled,
        };
        listener.on_progress(outcome.clone());
        Ok(outcome)
    }

    /// Secret first, then the list; if the list cannot be written the secret is
    /// taken back out, so a failure keeps nothing.
    fn store_pairing(&self, host: &PairedHost, secret: String) -> Result<(), TermError> {
        self.secrets
            .put(host.host_id.clone(), secret.into_bytes())
            .map_err(|e| TermError::SecretStore(e.to_string()))?;
        let saved = self.hosts.lock().unwrap().replace(host.clone());
        if let Err(e) = saved {
            let _ = self.secrets.delete(host.host_id.clone());
            return Err(e);
        }
        self.emitter.emit(vec![TermChange::Hosts]);
        self.host_paired(&host.host_id);
        Ok(())
    }

    /// Tests only: dial `127.0.0.1:port` over plain `ws://` as `forwarded_for`
    /// (what Tailscale Serve would add) instead of `wss://` to the tailnet name.
    #[doc(hidden)]
    pub fn use_plain_endpoint_for_tests(&self, port: u16, forwarded_for: &str) {
        self.pair_settings.lock().unwrap().endpoint = Some(Endpoint::Plain { port, forwarded_for: forwarded_for.into() });
    }

    /// Tests only: shorten the reconnect backoff (`initial` doubling up to `max`)
    /// and the failures in a row before Reconnecting becomes Can't reach.
    #[doc(hidden)]
    pub fn set_backoff_for_tests(&self, initial: Duration, max: Duration, cant_reach_after: u32) {
        if let Ok(live) = self.live() {
            live.set_tuning(crate::live::Tuning { initial, max, cant_reach_after });
        }
    }

    /// Tests only: the name `host_id` gave this phone, as the holder badge would use it.
    #[doc(hidden)]
    pub fn own_name_for_tests(&self, host_id: String) -> Option<String> {
        self.screen.own_name(&host_id)
    }

    /// Tests only: shorten the 10 s connect limit.
    #[doc(hidden)]
    pub fn set_connect_timeout_for_tests(&self, timeout: Duration) {
        self.pair_settings.lock().unwrap().connect_timeout = timeout;
    }
}
