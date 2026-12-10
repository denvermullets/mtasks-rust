//! C14 (JRAN-181): start a new shell in a Stopped Terminal (`Call::Restart`).
//! The Terminal keeps its name, folder and Tab. Attaching a Terminal that was
//! restored as Stopped already starts it (C7's `attach`); a Terminal whose
//! program exited by itself is only shown until `start_again`.

use crate::error::TermError;
use crate::TermCore;

#[uniffi::export]
impl TermCore {
    /// Start a new shell in a Stopped Terminal and show it: the Host answers
    /// and streams like an attach, so the existing screen stays (stale) until
    /// the new snapshot replaces it (`TermChange::Screen`, `attach_status`,
    /// `grid`). Attaches the Terminal first when it is not attached. Returns at
    /// once; throws `NotConnected` when the Host has no live connection. A
    /// refusal shows as `AttachStatus.Failed`. Read `TerminalRow.stopped` to
    /// know why it was stopped.
    pub fn start_again(&self, host_id: String, terminal_id: String) -> Result<(), TermError> {
        self.live()?;
        self.screen.restart_terminal(&host_id, &terminal_id)
    }
}
