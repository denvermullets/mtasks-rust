//! The Approve dialog's state (JRST-855), plain. The Host holds a connecting
//! device until the user approves it (`Event::Pairing`); the dialog shows the
//! device's Tailscale node name and login. The view is `views::approve_pairing`.
//!
//! Policy for two pairings at once: they queue in arrival order and the dialog
//! shows the oldest; answering or ending it shows the next. A repeated
//! `Event::Pairing` for a known id (the Host re-sends to a late desktop) is
//! ignored. A lost link clears the queue (the Host re-sends on reconnect).

use jait_proto::control::{ErrorCode, Outcome, RequestId, Response};

/// One device waiting for approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub pairing_id: String,
    pub node_name: String,
    pub login: String,
}

/// What a Host answer to Approve / Deny means for the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Approved: close the Pair sheet, the device is paired.
    Paired { node_name: String },
    /// Denied.
    Denied,
    /// The Host had already ended it (timeout, device left): nothing to do.
    AlreadyEnded,
    /// The Host refused or failed; the text is toasted.
    Failed(String),
}

#[derive(Debug, Default)]
pub struct Approvals {
    queue: Vec<Request>,
    /// Approve/Deny sent, awaiting the answer: (request id, node name, approve?).
    sent: Vec<(RequestId, String, bool)>,
}

impl Approvals {
    /// The request the dialog shows, if any.
    pub fn current(&self) -> Option<&Request> {
        self.queue.first()
    }

    /// How many more wait behind the shown one.
    pub fn waiting_behind(&self) -> usize {
        self.queue.len().saturating_sub(1)
    }

    /// `Event::Pairing`. True when the dialog changed.
    pub fn opened(&mut self, req: Request) -> bool {
        if self.queue.iter().any(|r| r.pairing_id == req.pairing_id) {
            return false;
        }
        self.queue.push(req);
        true
    }

    /// `Event::PairingEnded`. An unknown id is fine (already closed). True when it changed.
    pub fn ended(&mut self, pairing_id: &str) -> bool {
        let before = self.queue.len();
        self.queue.retain(|r| r.pairing_id != pairing_id);
        self.queue.len() != before
    }

    /// The link dropped or reconnected: the Host re-sends what is still pending.
    pub fn link_lost(&mut self) -> bool {
        self.sent.clear();
        !std::mem::take(&mut self.queue).is_empty()
    }

    /// The user pressed Approve or Deny on the shown request: the request to
    /// send. It leaves the queue now so the next one shows at once.
    pub fn answer(&mut self) -> Option<Request> {
        if self.queue.is_empty() {
            return None;
        }
        Some(self.queue.remove(0))
    }

    /// Remember a sent call so its answer can be understood.
    pub fn sent(&mut self, id: RequestId, node_name: String, approve: bool) {
        self.sent.push((id, node_name, approve));
    }

    /// The Host's answer to a call recorded with [`sent`](Self::sent).
    pub fn resolved(&mut self, id: RequestId, response: &Response) -> Option<Resolved> {
        let at = self.sent.iter().position(|(i, ..)| *i == id)?;
        let (_, node_name, approve) = self.sent.remove(at);
        Some(match &response.outcome {
            Outcome::Ok(_) if approve => Resolved::Paired { node_name },
            Outcome::Ok(_) => Resolved::Denied,
            Outcome::Err(e) if e.code == ErrorCode::NotFound => Resolved::AlreadyEnded,
            Outcome::Err(e) => Resolved::Failed(e.message.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(id: &str) -> Request {
        Request { pairing_id: id.into(), node_name: format!("phone-{id}"), login: "a@b.c".into() }
    }

    #[test]
    fn opens_on_pairing_and_closes_on_ended() {
        let mut a = Approvals::default();
        assert!(a.current().is_none());
        assert!(a.opened(req("1")));
        assert_eq!(a.current().unwrap().node_name, "phone-1");
        assert!(a.ended("1"));
        assert!(a.current().is_none());
    }

    #[test]
    fn resent_pairing_is_ignored() {
        let mut a = Approvals::default();
        a.opened(req("1"));
        assert!(!a.opened(req("1")));
        assert_eq!(a.waiting_behind(), 0);
    }

    #[test]
    fn two_pairings_queue_oldest_first() {
        let mut a = Approvals::default();
        a.opened(req("1"));
        a.opened(req("2"));
        assert_eq!(a.current().unwrap().pairing_id, "1");
        assert_eq!(a.waiting_behind(), 1);
        a.ended("1");
        assert_eq!(a.current().unwrap().pairing_id, "2");
        a.opened(req("3"));
        assert!(a.ended("3"));
        assert_eq!(a.current().unwrap().pairing_id, "2");
    }

    #[test]
    fn ending_an_unknown_id_changes_nothing() {
        let mut a = Approvals::default();
        a.opened(req("1"));
        assert!(!a.ended("9"));
        assert!(a.current().is_some());
    }

    #[test]
    fn answering_advances_to_the_next() {
        let mut a = Approvals::default();
        a.opened(req("1"));
        a.opened(req("2"));
        assert_eq!(a.answer().unwrap().pairing_id, "1");
        assert_eq!(a.current().unwrap().pairing_id, "2");
        a.answer();
        assert_eq!(a.answer(), None);
    }

    #[test]
    fn link_loss_clears_the_queue() {
        let mut a = Approvals::default();
        assert!(!a.link_lost());
        a.opened(req("1"));
        assert!(a.link_lost());
        assert!(a.current().is_none());
    }

    #[test]
    fn answers_map_to_outcomes() {
        let mut a = Approvals::default();
        a.sent(1, "phone".into(), true);
        a.sent(2, "tab".into(), false);
        a.sent(3, "gone".into(), true);
        a.sent(4, "x".into(), true);
        let ok = |id| Response::ok(id, &serde_json::json!({}));
        assert_eq!(a.resolved(1, &ok(1)), Some(Resolved::Paired { node_name: "phone".into() }));
        assert_eq!(a.resolved(2, &ok(2)), Some(Resolved::Denied));
        let nf = Response::err(3, ErrorCode::NotFound, "no such pairing");
        assert_eq!(a.resolved(3, &nf), Some(Resolved::AlreadyEnded));
        let bad = Response::err(4, ErrorCode::Internal, "boom");
        assert_eq!(a.resolved(4, &bad), Some(Resolved::Failed("boom".into())));
        assert_eq!(a.resolved(5, &ok(5)), None);
    }
}
