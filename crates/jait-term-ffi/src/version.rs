//! C13 (JRAN-180): version notices (ADRs 0009, 0011).
//!
//! Two ways the phone and a Host can be out of step:
//! - The Host speaks a protocol major outside the phone's window: the Host
//!   refuses `hello` (`UnsupportedVersion`). [`classify`] says which side must
//!   update; `ConnectionState::VersionNotice` carries it as [`UpdateSide`].
//! - The Host's snapshot format is newer than the ones the phone reads
//!   (`hello.snapshot_formats`): the Host sends a VT re-emit instead. The
//!   Terminal still shows (see `screen.rs`) and [`Notices`] raises the per-Host
//!   "update JAIT" flag, `HostConnection.update_jait`.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use jait_proto::hello::ProtocolVersion;

use crate::changes::{Emitter, TermChange};
use crate::TermCore;

/// Which side of a protocol mismatch has to be updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UpdateSide {
    /// The Host is newer than this app can talk to: update the app.
    App,
    /// The Host is older than this app can talk to: update JAIT on the Mac.
    Host,
}

/// A Host is served when the phone's major is the Host's or one older, so a
/// Host with a bigger major than ours has outgrown the app and a smaller one
/// is too old for it.
pub(crate) fn classify(host: ProtocolVersion, current: ProtocolVersion) -> UpdateSide {
    if host.major < current.major {
        UpdateSide::Host
    } else {
        UpdateSide::App
    }
}

/// Which Hosts have sent a VT re-emit, by Terminal. A Host stays flagged while
/// any attached Terminal of it is shown from a re-emit; a later attach that
/// gets a normal snapshot (after the phone updated) clears it.
pub(crate) struct Notices {
    emitter: Emitter,
    reemit: Mutex<HashMap<String, HashSet<String>>>,
}

impl Notices {
    pub(crate) fn new(emitter: Emitter) -> Self {
        Self { emitter, reemit: Default::default() }
    }

    /// Record that attaching `terminal` did (or did not) use the re-emit fallback.
    pub(crate) fn set(&self, host_id: &str, terminal_id: &str, reemit: bool) {
        let changed = {
            let mut m = self.reemit.lock().unwrap();
            let before = m.get(host_id).is_some_and(|s| !s.is_empty());
            if reemit {
                m.entry(host_id.to_string()).or_default().insert(terminal_id.to_string());
            } else if let Some(s) = m.get_mut(host_id) {
                s.remove(terminal_id);
            }
            before != m.get(host_id).is_some_and(|s| !s.is_empty())
        };
        if changed {
            self.emitter.emit(vec![TermChange::Connection]);
        }
    }

    pub(crate) fn update_jait(&self, host_id: &str) -> bool {
        self.reemit.lock().unwrap().get(host_id).is_some_and(|s| !s.is_empty())
    }

    /// The Terminal was detached: it no longer counts.
    pub(crate) fn detach(&self, host_id: &str, terminal_id: &str) {
        self.set(host_id, terminal_id, false);
    }

    /// Unpair or forget.
    pub(crate) fn forget(&self, host_id: &str) {
        let had = self.reemit.lock().unwrap().remove(host_id).is_some_and(|s| !s.is_empty());
        if had {
            self.emitter.emit(vec![TermChange::Connection]);
        }
    }
}

impl TermCore {
    /// Tests only: the snapshot formats `hello` advertises (empty = the phone
    /// reads none, so the Host answers with VT re-emit, as it would for a
    /// Host whose format is newer than any the phone reads). Applies to the
    /// next connection.
    #[doc(hidden)]
    pub fn set_snapshot_formats_for_tests(&self, formats: Vec<u32>) {
        if let Ok(live) = self.live() {
            live.set_snapshot_formats(formats);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32) -> ProtocolVersion {
        ProtocolVersion { major, minor: 0 }
    }

    #[test]
    fn a_newer_host_means_update_the_app_and_an_older_one_the_host() {
        assert_eq!(classify(v(4), v(2)), UpdateSide::App);
        assert_eq!(classify(v(1), v(3)), UpdateSide::Host);
    }
}
