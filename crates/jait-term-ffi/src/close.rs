//! C17 (JRAN-173): close a Terminal from the phone. `Call::Close` goes to the
//! Host; a Busy Terminal answers `NeedsConfirm` and nothing changes until the
//! app asks again with `confirmed = true`. Stop, reorder and move are not exposed.

use std::time::Duration;

use jait_host_client::terminals::{close_answer, CloseAnswer};
use jait_proto::control::Call;

use crate::error::TermError;
use crate::TermCore;

const ANSWER_WITHIN: Duration = Duration::from_secs(15);

/// What `close` found.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CloseOutcome {
    /// The Terminal is closed (an already-gone Terminal counts); it leaves every client's roster.
    Closed,
    /// A program is running: ask the person, then call again with `confirmed = true`.
    /// `program` is the foreground program's name when the Host reported one.
    NeedsConfirm { program: Option<String> },
}

#[uniffi::export]
impl TermCore {
    /// Close a Terminal. Blocking (up to 15 s): call off the main thread, never
    /// from a callback. A Busy Terminal answers `NeedsConfirm(program)` and
    /// changes nothing; call again with `confirmed = true` to close it. Throws
    /// `NotConnected` when the Host has no live connection and `HostRefused`
    /// when the Host refused. The roster updates through `TermChange::Roster`.
    pub fn close(&self, host_id: String, terminal_id: String, confirmed: bool) -> Result<CloseOutcome, TermError> {
        let live = self.live()?;
        let call = Call::Close { terminal_id: terminal_id.clone(), confirm: confirmed };
        let r = self.replies.ask(&host_id, || live.call(&host_id, call).ok(), ANSWER_WITHIN)?;
        match close_answer(&r) {
            CloseAnswer::Closed => Ok(CloseOutcome::Closed),
            CloseAnswer::NeedsConfirm => {
                Ok(CloseOutcome::NeedsConfirm { program: self.roster.program(&host_id, &terminal_id) })
            }
            CloseAnswer::Failed(m) => Err(TermError::HostRefused(m)),
        }
    }
}
