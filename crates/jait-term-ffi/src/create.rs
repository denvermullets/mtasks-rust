//! C15 (JRAN-171): start a Terminal in an existing desktop Tab (ADR 0023).
//! The phone names it and sends no folder, so the Host starts it in the Tab's
//! `cwd`. The Host holds the Tab list, so this works with the desktop closed.
//!
//! `create_terminal` is a blocking call: it sends `Call::Create` through the
//! Host's connection and waits for the `Response` via [`Replies`](crate::replies).

use std::time::Duration;

use jait_proto::control::{Call, CreateResult, ErrorCode, Outcome};

use crate::error::TermError;
use crate::TermCore;

const ANSWER_WITHIN: Duration = Duration::from_secs(15);

#[uniffi::export]
impl TermCore {
    /// Start a new Terminal named `name` at the end of the desktop Tab `tab_id`
    /// on `host_id`, and return its id. No folder is sent: the Host starts the
    /// shell in the Tab's own folder. The Terminal starts Stopped and appears
    /// in `roster()` under that Tab (`TermChange.Roster`).
    ///
    /// Blocking: call off the main thread, never from a callback. Throws
    /// `TermException.NotConnected` (no live connection to that Host),
    /// `NoSuchTab` (the Host has no such Tab, including when it has no Tab list
    /// at all; nothing is created) or `CreateFailed(message)`.
    pub fn create_terminal(&self, host_id: String, tab_id: String, name: String) -> Result<String, TermError> {
        let live = self.live()?;
        let call = Call::Create { tab_id, name, cwd: None, team_id: None, project_id: None };
        let r = self.replies.ask(&host_id, || live.call(&host_id, call).ok(), ANSWER_WITHIN).map_err(|e| match e {
            TermError::HostTimeout => TermError::CreateFailed("the Host did not answer in time".into()),
            e => e,
        })?;
        match &r.outcome {
            Outcome::Ok(_) => r
                .result_as::<CreateResult>()
                .map(|c| c.terminal_id)
                .ok_or_else(|| TermError::CreateFailed("the Host's answer was not understood".into())),
            Outcome::Err(e) if e.code == ErrorCode::NotFound => Err(TermError::NoSuchTab),
            Outcome::Err(e) => Err(TermError::CreateFailed(e.message.clone())),
        }
    }
}
