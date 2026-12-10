//! C16 (JRAN-172): rename a Terminal from the phone. The Host owns names: the
//! phone sends `Call::Rename`, waits for the answer, and the new name reaches
//! every client (this phone's roster included) through the Host's roster delta.

use std::time::Duration;

use jait_proto::control::{Call, Outcome};

use crate::TermError;

const ANSWER_WITHIN: Duration = Duration::from_secs(10);

impl crate::TermCore {
    pub(crate) fn rename_impl(&self, host_id: &str, terminal_id: &str, name: &str) -> Result<(), TermError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(TermError::EmptyName);
        }
        let live = self.live()?;
        let call = Call::Rename { terminal_id: terminal_id.to_string(), name: name.to_string() };
        let r = self.replies.ask(host_id, || live.call(host_id, call).ok(), ANSWER_WITHIN).map_err(|e| match e {
            TermError::HostTimeout => TermError::HostRefused("the Host did not answer".into()),
            e => e,
        })?;
        match r.outcome {
            Outcome::Ok(_) => Ok(()),
            Outcome::Err(e) => Err(TermError::HostRefused(e.message)),
        }
    }
}
