//! A new desktop Tab for a team or project, asked from the phone. Only the
//! desktop app makes Tabs (ADR 0007), so the Host relays the ask to it and
//! answers with the new Tab's id once the Tab is in the Host's list; the phone
//! then starts a Terminal in it with `create_terminal`.

use std::time::Duration;

use jait_proto::control::{Call, ErrorCode, OpenTabResult, Outcome};

use crate::error::TermError;
use crate::TermCore;

/// The Host waits up to 10 s for the desktop; this leaves room for the trip.
const ANSWER_WITHIN: Duration = Duration::from_secs(15);

#[uniffi::export]
impl TermCore {
    /// Ask JAIT on `host_id`'s Mac to open a new Tab on the team keyed
    /// `team_key` ("JRAN"), on the page of the project whose server id is
    /// `project_remote_id` when given, and return the Tab's id. The Tab is in
    /// the Host's list by then (`TermChange.Roster` follows), so
    /// `create_terminal` into it works at once. Its folder is the project's,
    /// else the team's, as for a Tab opened on the Mac.
    ///
    /// Blocking: call off the main thread, never from a callback. Throws
    /// `TermException.NotConnected`, or `OpenTabFailed(message)` with a message
    /// fit to show (JAIT isn't open on the Mac, didn't answer, has no such
    /// team, or is too old to open Tabs for a phone).
    pub fn open_tab(&self, host_id: String, team_key: String, project_remote_id: Option<i64>) -> Result<String, TermError> {
        let live = self.live()?;
        let call = Call::OpenTab { team_key, project_remote_id };
        let r = self.replies.ask(&host_id, || live.call(&host_id, call).ok(), ANSWER_WITHIN).map_err(|e| match e {
            TermError::HostTimeout => TermError::OpenTabFailed("The Mac did not answer in time".into()),
            e => e,
        })?;
        match &r.outcome {
            Outcome::Ok(_) => r
                .result_as::<OpenTabResult>()
                .map(|o| o.tab_id)
                .ok_or_else(|| TermError::OpenTabFailed("The Mac's answer was not understood".into())),
            // A Host from before open_tab answers any call it doesn't know this way.
            Outcome::Err(e) if e.code == ErrorCode::Invalid => {
                Err(TermError::OpenTabFailed("Update JAIT on this Mac to start a new Tab from the phone".into()))
            }
            Outcome::Err(e) => Err(TermError::OpenTabFailed(e.message.clone())),
        }
    }
}
