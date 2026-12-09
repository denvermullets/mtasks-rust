//! C16 (JRAN-172): rename a Terminal from the phone. The Host owns names: the
//! phone sends `Call::Rename`, waits for the answer, and the new name reaches
//! every client (this phone's roster included) through the Host's roster delta.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;

use jait_host_client::connection::Event;
use jait_proto::control::{Call, Outcome, RequestId, Response};

use crate::live::LiveEvent;
use crate::TermError;

const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// Waiters for `Rename` answers, fed by a `Live` consumer.
#[derive(Default)]
pub(crate) struct RenameReplies {
    waiting: Mutex<HashMap<RequestId, Sender<Response>>>,
}

impl RenameReplies {
    pub(crate) fn on_live(&self, _host_id: &str, ev: LiveEvent) {
        match ev {
            LiveEvent::Event(Event::Response(r)) => {
                if let Some(tx) = self.waiting.lock().unwrap().remove(&r.id) {
                    let _ = tx.send(r);
                }
            }
            // The socket ended: dropping the senders wakes every waiter.
            LiveEvent::Down => self.waiting.lock().unwrap().clear(),
            _ => {}
        }
    }

    /// Send `call` and wait for its answer. The lock is held across the send so
    /// the consumer cannot see the answer before the waiter is registered.
    fn ask(&self, send: impl FnOnce() -> Option<RequestId>) -> Result<Response, TermError> {
        let (tx, rx) = mpsc::channel();
        let id = {
            let mut waiting = self.waiting.lock().unwrap();
            let id = send().ok_or(TermError::NotConnected)?;
            waiting.insert(id, tx);
            id
        };
        match rx.recv_timeout(ANSWER_WITHIN) {
            Ok(r) => Ok(r),
            Err(RecvTimeoutError::Disconnected) => Err(TermError::NotConnected),
            Err(RecvTimeoutError::Timeout) => {
                self.waiting.lock().unwrap().remove(&id);
                Err(TermError::HostRefused("the Host did not answer".into()))
            }
        }
    }
}

impl crate::TermCore {
    pub(crate) fn rename_impl(&self, host_id: &str, terminal_id: &str, name: &str) -> Result<(), TermError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(TermError::EmptyName);
        }
        let live = self.live()?;
        let call = Call::Rename { terminal_id: terminal_id.to_string(), name: name.to_string() };
        let r = self.rename_replies.ask(|| live.call(host_id, call).ok())?;
        match r.outcome {
            Outcome::Ok(_) => Ok(()),
            Outcome::Err(e) => Err(TermError::HostRefused(e.message)),
        }
    }
}
