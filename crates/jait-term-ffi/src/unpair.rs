//! Dropping a pairing, and noticing that a Host dropped it (ADR 0022).
//!
//! `unpair` tells the Host when it can, then always forgets the Host locally.
//! A Refused answer whose code means "this pairing is gone" (`unknown_secret`,
//! `pairing_void`, `wrong_node`) deletes the secret and marks the Host "not
//! paired"; any other refusal or a failed dial leaves it alone. A secret the
//! store cannot read (Keystore key gone) marks the Host "not paired" too.

use std::time::Duration;

use jait_proto::hello::RefuseCode;

use crate::changes::TermChange;
use crate::handshake::{self, Endpoint, Reached};
use crate::pairing::RefuseKind;
use crate::{PairedHost, TermCore, TermError};

/// What `unpair_all` did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnpairAllReport {
    /// The Hosts that were told (their entries and secrets are gone).
    pub told: Vec<PairedHost>,
    /// The Hosts that could not be reached: forgotten here, but still listing
    /// this phone as a Paired device until removed on the Mac.
    pub not_told: Vec<PairedHost>,
}

/// What `check_host` found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum HostCheck {
    /// The Host accepted this phone's secret.
    Reachable,
    /// The pairing is gone (already marked, no secret, a voiding refusal, or an
    /// unreadable secret). The Host is marked "not paired" in `hosts()`.
    NotPaired,
    /// The Host refused for a reason that leaves the pairing alone (version, ...).
    Refused { code: RefuseKind, reason: String },
    CantReach { detail: String },
}

/// Refusals that end the pairing itself.
pub(crate) fn voids_pairing(code: RefuseCode) -> bool {
    matches!(code, RefuseCode::UnknownSecret | RefuseCode::PairingVoid | RefuseCode::WrongNode)
}

#[uniffi::export]
impl TermCore {
    /// Unpair one Host. BLOCKING (it dials the Host, 10 s limit): call it off
    /// the main thread. Tells the Host when it is reachable, then always deletes
    /// the secret and the Host entry. Returns whether the Host was told.
    /// An unknown `host_id` is `Ok(false)`.
    pub fn unpair(&self, host_id: String) -> Result<bool, TermError> {
        let Some(host) = self.hosts.lock().unwrap().find(&host_id) else { return Ok(false) };
        self.stop_host_connection(&host_id);
        let told = self.tell_host_unpair(&host);
        self.forget(&host)?;
        self.emitter.emit(vec![TermChange::Hosts]);
        Ok(told)
    }

    /// Unpair every Host (sign-out). BLOCKING; each Host is dialed in turn.
    /// Everything is forgotten here; the report names the Macs that were not told.
    pub fn unpair_all(&self) -> Result<UnpairAllReport, TermError> {
        let mut report = UnpairAllReport { told: vec![], not_told: vec![] };
        let mut first_err = None;
        for host in self.hosts() {
            self.stop_host_connection(&host.host_id);
            let told = self.tell_host_unpair(&host);
            match self.forget(&host) {
                Ok(()) if told => report.told.push(host),
                Ok(()) => report.not_told.push(host),
                Err(e) => first_err = first_err.or(Some(e)),
            }
        }
        self.emitter.emit(vec![TermChange::Hosts]);
        match first_err {
            Some(e) => Err(e),
            None => Ok(report),
        }
    }

    /// Dial a Host with the stored secret to see whether the pairing still
    /// holds. BLOCKING. A voiding refusal (or an unreadable or missing secret)
    /// deletes the secret and marks the Host "not paired"; this is the rule the
    /// connection applies on every connect.
    pub fn check_host(&self, host_id: String) -> Result<HostCheck, TermError> {
        let Some(host) = self.hosts.lock().unwrap().find(&host_id) else { return Ok(HostCheck::NotPaired) };
        let Some(secret) = self.read_secret(&host)? else { return Ok(HostCheck::NotPaired) };
        match self.reach(&host, &secret, false) {
            Reached::Accepted => Ok(HostCheck::Reachable),
            Reached::Refused { code, reason } => {
                if voids_pairing(code) {
                    self.mark_void(&host)?;
                    Ok(HostCheck::NotPaired)
                } else {
                    Ok(HostCheck::Refused { code: code.into(), reason })
                }
            }
            Reached::CantReach(detail) => Ok(HostCheck::CantReach { detail }),
        }
    }
}

impl TermCore {
    pub(crate) fn endpoint_for(&self, host: &PairedHost) -> (Endpoint, Duration) {
        let s = self.pair_settings.lock().unwrap();
        (s.endpoint.clone().unwrap_or(Endpoint::Tailnet { address: host.tailnet_name.clone() }), s.connect_timeout)
    }

    fn reach(&self, host: &PairedHost, secret: &str, unpair: bool) -> Reached {
        let (endpoint, timeout) = self.endpoint_for(host);
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => return Reached::CantReach(e.to_string()),
        };
        rt.block_on(handshake::reach_with_secret(&endpoint, secret, timeout, unpair))
    }

    /// The stored secret as text. A store that cannot read it, or holds none,
    /// means the pairing is gone: mark the Host "not paired" and return `None`.
    pub(crate) fn read_secret(&self, host: &PairedHost) -> Result<Option<String>, TermError> {
        match self.secrets.get(host.host_id.clone()) {
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(s) => Ok(Some(s)),
                Err(_) => self.mark_void(host).map(|_| None),
            },
            Ok(None) | Err(_) => self.mark_void(host).map(|_| None),
        }
    }

    /// Delete the secret and mark the Host "not paired".
    pub(crate) fn mark_void(&self, host: &PairedHost) -> Result<(), TermError> {
        let _ = self.secrets.delete(host.host_id.clone());
        let changed = self.hosts.lock().unwrap().mark_not_paired(&host.host_id)?;
        if changed {
            self.emitter.emit(vec![TermChange::Hosts]);
        }
        Ok(())
    }

    /// Best effort: whether the Host answered `Done`.
    fn tell_host_unpair(&self, host: &PairedHost) -> bool {
        if host.not_paired {
            return false;
        }
        let Ok(Some(secret)) = self.secrets.get(host.host_id.clone()) else { return false };
        let Ok(secret) = String::from_utf8(secret) else { return false };
        matches!(self.reach(host, &secret, true), Reached::Accepted)
    }

    /// Delete the secret, then the entry. A secret-store failure does not stop
    /// the entry going (the secret is useless without it) but is reported after.
    fn forget(&self, host: &PairedHost) -> Result<(), TermError> {
        let deleted = self.secrets.delete(host.host_id.clone()).map_err(|e| TermError::SecretStore(e.to_string()));
        self.screen.set_host_name(&host.host_id, None);
        self.hosts.lock().unwrap().remove(&host.host_id)?;
        deleted
    }
}
