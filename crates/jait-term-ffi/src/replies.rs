//! One request/answer helper over `Live`, shared by rename, close, create and
//! the input calls: register a waiter keyed by (Host, request id), send under
//! the lock, block for the `Response`. Each Host connection numbers its
//! requests from 1, so the Host id is part of the key.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

use jait_host_client::connection::Event;
use jait_proto::control::{RequestId, Response};

use crate::error::TermError;
use crate::live::LiveEvent;

#[derive(Default)]
pub(crate) struct Replies {
    waiting: Mutex<HashMap<(String, RequestId), mpsc::Sender<Response>>>,
}

impl Replies {
    /// The `Live` consumer half: hand a `Response` to whoever asked for it.
    pub(crate) fn on_live(&self, host_id: &str, ev: LiveEvent) {
        match ev {
            LiveEvent::Event(Event::Response(r)) => {
                if let Some(tx) = self.waiting.lock().unwrap().remove(&(host_id.to_string(), r.id)) {
                    let _ = tx.send(r);
                }
            }
            // A dead connection never answers: drop that Host's senders so its askers return.
            LiveEvent::Down => self.waiting.lock().unwrap().retain(|(h, _), _| h != host_id),
            _ => {}
        }
    }

    /// Send a call and wait for its answer. `send` queues it and returns its id
    /// (or `None` when not connected). Blocking: never from a callback.
    /// `Err(HostTimeout)` when `timeout` passes; the waiter is removed then.
    pub(crate) fn ask(
        &self,
        host_id: &str,
        send: impl FnOnce() -> Option<RequestId>,
        timeout: Duration,
    ) -> Result<Response, TermError> {
        let (tx, rx) = mpsc::channel();
        let key = {
            // Hold the lock across send + insert so a fast answer cannot slip past.
            let mut w = self.waiting.lock().unwrap();
            let id = send().ok_or(TermError::NotConnected)?;
            let key = (host_id.to_string(), id);
            w.insert(key.clone(), tx);
            key
        };
        rx.recv_timeout(timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => {
                self.waiting.lock().unwrap().remove(&key);
                TermError::HostTimeout
            }
            mpsc::RecvTimeoutError::Disconnected => TermError::NotConnected,
        })
    }

    #[cfg(test)]
    fn waiters(&self) -> usize {
        self.waiting.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::Outcome;
    use std::sync::Arc;

    fn answer(id: RequestId) -> LiveEvent {
        LiveEvent::Event(Event::Response(Response { id, outcome: Outcome::Ok(serde_json::json!({})) }))
    }

    /// Wait until `n` waiters are registered.
    fn until_waiting(r: &Replies, n: usize) {
        for _ in 0..500 {
            if r.waiters() == n {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("waiters never reached {n}");
    }

    #[test]
    fn an_answer_from_another_host_with_the_same_id_does_not_wake_the_waiter() {
        let r = Arc::new(Replies::default());
        let r2 = r.clone();
        let asker = std::thread::spawn(move || r2.ask("host-a", || Some(1), Duration::from_millis(400)));
        until_waiting(&r, 1);
        r.on_live("host-b", answer(1));
        // Host B's id 1 is not Host A's id 1: A still waits, then times out.
        assert!(matches!(asker.join().unwrap(), Err(TermError::HostTimeout)));
    }

    #[test]
    fn an_answer_from_the_right_host_wakes_it() {
        let r = Arc::new(Replies::default());
        let r2 = r.clone();
        let asker = std::thread::spawn(move || r2.ask("host-a", || Some(1), Duration::from_secs(5)));
        until_waiting(&r, 1);
        r.on_live("host-a", answer(1));
        assert!(asker.join().unwrap().is_ok());
    }

    #[test]
    fn one_host_going_down_leaves_the_other_hosts_waiter_alone() {
        let r = Arc::new(Replies::default());
        let (ra, rb) = (r.clone(), r.clone());
        let a = std::thread::spawn(move || ra.ask("host-a", || Some(1), Duration::from_secs(5)));
        until_waiting(&r, 1);
        let b = std::thread::spawn(move || rb.ask("host-b", || Some(1), Duration::from_secs(5)));
        until_waiting(&r, 2);
        r.on_live("host-a", LiveEvent::Down);
        assert!(matches!(a.join().unwrap(), Err(TermError::NotConnected)));
        assert_eq!(r.waiters(), 1);
        r.on_live("host-b", answer(1));
        assert!(b.join().unwrap().is_ok());
    }

    #[test]
    fn a_timed_out_waiter_is_removed() {
        let r = Replies::default();
        assert!(matches!(r.ask("h", || Some(1), Duration::from_millis(20)), Err(TermError::HostTimeout)));
        assert_eq!(r.waiters(), 0);
    }
}
