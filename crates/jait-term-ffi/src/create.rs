//! C15 (JRAN-171): start a Terminal in an existing desktop Tab (ADR 0023).
//! The phone names it and sends no folder, so the Host starts it in the Tab's
//! `cwd`. The Host holds the Tab list, so this works with the desktop closed.
//!
//! `create_terminal` is a blocking call: it sends `Call::Create` through the
//! Host's connection and waits for the `Response`, which a [`Live`](crate::live)
//! consumer ([`Creates::on_live`]) hands over by request id.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;

use jait_host_client::connection::Event;
use jait_proto::control::{Call, CreateResult, ErrorCode, Outcome, RequestId};

use crate::error::TermError;
use crate::live::LiveEvent;
use crate::TermCore;

type Answer = Result<String, TermError>;

#[derive(Default)]
pub(crate) struct Creates {
    waiting: Mutex<HashMap<(String, RequestId), Sender<Answer>>>,
}

impl Creates {
    /// The `Live` consumer. Runs inline on the connection task: no blocking.
    pub(crate) fn on_live(&self, host_id: &str, ev: LiveEvent) {
        match ev {
            LiveEvent::Event(Event::Response(r)) => {
                let Some(tx) = self.waiting.lock().unwrap().remove(&(host_id.to_string(), r.id)) else { return };
                let _ = tx.send(match &r.outcome {
                    Outcome::Ok(_) => r
                        .result_as::<CreateResult>()
                        .map(|c| c.terminal_id)
                        .ok_or_else(|| TermError::CreateFailed("the Host's answer was not understood".into())),
                    Outcome::Err(e) if e.code == ErrorCode::NotFound => Err(TermError::NoSuchTab),
                    Outcome::Err(e) => Err(TermError::CreateFailed(e.message.clone())),
                });
            }
            LiveEvent::Down => {
                // The socket ended: its answers will never come.
                let mut w = self.waiting.lock().unwrap();
                let gone: Vec<_> = w.keys().filter(|(h, _)| h == host_id).cloned().collect();
                for k in gone {
                    if let Some(tx) = w.remove(&k) {
                        let _ = tx.send(Err(TermError::NotConnected));
                    }
                }
            }
            _ => {}
        }
    }
}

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
        let (tx, rx) = channel();
        let key = {
            // Hold the lock across the send so a fast answer finds its waiter.
            let mut w = self.creates.waiting.lock().unwrap();
            let call = Call::Create { tab_id, name, cwd: None, team_id: None, project_id: None };
            let id = live.call(&host_id, call).map_err(|_| TermError::NotConnected)?;
            let key = (host_id, id);
            w.insert(key.clone(), tx);
            key
        };
        match rx.recv_timeout(ANSWER_WITHIN) {
            Ok(a) => a,
            Err(_) => {
                self.creates.waiting.lock().unwrap().remove(&key);
                Err(TermError::CreateFailed("the Host did not answer in time".into()))
            }
        }
    }
}
