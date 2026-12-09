//! C17 (JRAN-173): close a Terminal from the phone. `Call::Close` goes to the
//! Host; a Busy Terminal answers `NeedsConfirm` and nothing changes until the
//! app asks again with `confirmed = true`. Stop, reorder and move are not exposed.
//!
//! [`Waiters`] is a small request/answer helper over `Live`: register as a
//! consumer, `ask` sends a call and blocks for the `Response` with that id.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

use jait_host_client::connection::Event;
use jait_host_client::terminals::{close_answer, CloseAnswer};
use jait_proto::control::{Call, RequestId, Response};

use crate::error::TermError;
use crate::live::LiveEvent;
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

#[derive(Default)]
pub(crate) struct Waiters {
    waiting: Mutex<HashMap<(String, RequestId), mpsc::Sender<Response>>>,
}

impl Waiters {
    /// The `Live` consumer half: hand a `Response` to whoever asked for it.
    pub(crate) fn on_live(&self, host_id: &str, ev: LiveEvent) {
        match ev {
            LiveEvent::Event(Event::Response(r)) => {
                if let Some(tx) = self.waiting.lock().unwrap().remove(&(host_id.to_string(), r.id)) {
                    let _ = tx.send(r);
                }
            }
            // A dead connection never answers: drop the senders so askers return.
            LiveEvent::Down => self.waiting.lock().unwrap().retain(|(h, _), _| h != host_id),
            _ => {}
        }
    }

    /// Send `call` and wait for its answer. `send` queues it and returns its id
    /// (or `None` when not connected). Blocking: never from a callback.
    pub(crate) fn ask(
        &self,
        host_id: &str,
        send: impl FnOnce() -> Option<RequestId>,
        timeout: Duration,
    ) -> Result<Response, TermError> {
        let (tx, rx) = mpsc::channel();
        {
            // Hold the lock across send + insert so a fast answer cannot slip past.
            let mut w = self.waiting.lock().unwrap();
            let id = send().ok_or(TermError::NotConnected)?;
            w.insert((host_id.to_string(), id), tx);
        }
        rx.recv_timeout(timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => TermError::HostTimeout,
            mpsc::RecvTimeoutError::Disconnected => TermError::NotConnected,
        })
    }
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
        let r = self.closer.ask(&host_id, || live.call(&host_id, call).ok(), ANSWER_WITHIN)?;
        match close_answer(&r) {
            CloseAnswer::Closed => Ok(CloseOutcome::Closed),
            CloseAnswer::NeedsConfirm => {
                Ok(CloseOutcome::NeedsConfirm { program: self.roster.program(&host_id, &terminal_id) })
            }
            CloseAnswer::Failed(m) => Err(TermError::HostRefused(m)),
        }
    }
}
