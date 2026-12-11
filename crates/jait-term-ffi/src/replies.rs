//! One request/answer helper over `Live`, shared by rename, close, create and
//! the input calls: register a waiter keyed by (Host, request id), send under
//! the lock, block for the `Response`. Each Host connection numbers its
//! requests from 1, so the Host id is part of the key.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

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

    /// Send several calls back to back, then wait for all their answers,
    /// returned in call order. One round trip for the lot instead of one each:
    /// the connection is one ordered socket and every call has its own id, so
    /// the Host takes them in order. `send` queues one call and returns its id
    /// (`None` when not connected: the calls already queued still go, their
    /// waiters are dropped, and the result is `NotConnected`). `timeout` covers
    /// the whole batch; on `HostTimeout` the remaining waiters are removed.
    pub(crate) fn ask_all<C>(
        &self,
        host_id: &str,
        calls: Vec<C>,
        mut send: impl FnMut(C) -> Option<RequestId>,
        timeout: Duration,
    ) -> Result<Vec<Response>, TermError> {
        let mut pending = Vec::with_capacity(calls.len());
        {
            // Hold the lock across every send + insert so a fast answer cannot slip past.
            let mut w = self.waiting.lock().unwrap();
            for call in calls {
                let Some(id) = send(call) else {
                    for (key, _) in &pending {
                        w.remove(key);
                    }
                    return Err(TermError::NotConnected);
                };
                let (tx, rx) = mpsc::channel();
                let key = (host_id.to_string(), id);
                w.insert(key.clone(), tx);
                pending.push((key, rx));
            }
        }
        let deadline = Instant::now() + timeout;
        let mut answers = Vec::with_capacity(pending.len());
        for (i, (_, rx)) in pending.iter().enumerate() {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(r) => answers.push(r),
                Err(e) => {
                    let mut w = self.waiting.lock().unwrap();
                    for (key, _) in &pending[i..] {
                        w.remove(key);
                    }
                    return Err(match e {
                        mpsc::RecvTimeoutError::Timeout => TermError::HostTimeout,
                        mpsc::RecvTimeoutError::Disconnected => TermError::NotConnected,
                    });
                }
            }
        }
        Ok(answers)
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

    #[test]
    fn ask_all_sends_every_call_before_waiting_and_answers_in_call_order() {
        let r = Arc::new(Replies::default());
        let r2 = r.clone();
        let asker = std::thread::spawn(move || {
            let mut next = 0;
            r2.ask_all("h", vec!["a", "b", "c"], |_| { next += 1; Some(next) }, Duration::from_secs(5))
        });
        // All three are in flight at once: nothing waited for an answer before sending the next.
        until_waiting(&r, 3);
        for id in [3, 1, 2] {
            r.on_live("h", answer(id));
        }
        let ids: Vec<_> = asker.join().unwrap().unwrap().iter().map(|a| a.id).collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn ask_all_not_connected_partway_drops_its_waiters() {
        let r = Replies::default();
        let mut n = 0;
        let out = r.ask_all("h", vec![(), (), ()], |_| { n += 1; (n < 3).then_some(n) }, Duration::from_secs(5));
        assert!(matches!(out, Err(TermError::NotConnected)));
        assert_eq!(r.waiters(), 0);
    }

    #[test]
    fn ask_all_times_out_as_a_batch_and_removes_what_is_left() {
        let r = Arc::new(Replies::default());
        let r2 = r.clone();
        let asker = std::thread::spawn(move || {
            let mut next = 0;
            r2.ask_all("h", vec![(), ()], |_| { next += 1; Some(next) }, Duration::from_millis(200))
        });
        until_waiting(&r, 2);
        r.on_live("h", answer(1));
        assert!(matches!(asker.join().unwrap(), Err(TermError::HostTimeout)));
        assert_eq!(r.waiters(), 0);
    }
}
