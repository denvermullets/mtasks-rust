//! Keeps the Host registered with Rails while the desktop is signed in (ADR
//! 0012), so the Host can report its Terminals and a phone hears "A Terminal
//! needs you" through Rails even when it cannot reach the Host.
//!
//! Plain: the app asks [`RailsLink::next`] what to do after each Host event
//! and does it (ask the Host, register with Rails and hand the result over, or
//! tell the Host to forget). One question at a time; no timer.
//!
//! - The link came up, or Settings were saved: ask the Host what it holds.
//! - Signed in, and the Host holds nothing (or a registration for another
//!   server, or the account changed): register a new Host with Rails.
//! - Signed out, and the Host holds one: clear it, so it stops reporting.

use jait_proto::control::{RailsResult, Response};

/// What the app should do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Send `Call::Rails {}` tracked as `Pending::Rails`.
    Ask,
    /// Register with the Rails at `base_url` (signed-in token), then send
    /// `Call::SetRails` with the answer and call [`RailsLink::registered`].
    Register { base_url: String },
    /// Send `Call::ClearRails {}`.
    Clear,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Stage {
    /// Nothing known on this connection yet.
    #[default]
    Stale,
    /// `Call::Rails` sent, no answer yet.
    Asking,
    /// The Host answered.
    Known(RailsResult),
    /// A registration is on its way.
    Registering,
    /// In step (or nothing more to try until the next connect or save).
    Settled,
}

#[derive(Debug, Default)]
pub struct RailsLink {
    stage: Stage,
    /// Register even when the Host already holds this server's registration:
    /// the signed-in account may have changed.
    force: bool,
}

fn same_server(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

impl RailsLink {
    /// Look again: the Host link came up, or Settings were saved.
    /// `account_changed` (the token changed) registers anew even for the
    /// same server.
    pub fn mark_stale(&mut self, account_changed: bool) {
        self.force |= account_changed;
        self.stage = Stage::Stale;
    }

    /// The `Call::Rails` call could not be sent (no connection).
    pub fn unsent(&mut self) {
        self.stage = Stage::Stale;
    }

    /// The Host's answer to `Call::Rails`. An error (a Host from before
    /// Rails reporting) settles: there is nothing to keep in step.
    pub fn answered(&mut self, response: &Response) {
        if self.stage != Stage::Asking {
            return;
        }
        self.stage = match response.result_as::<RailsResult>() {
            Some(r) => Stage::Known(r),
            None => Stage::Settled,
        };
    }

    /// The registration finished (`ok`: the Host was told) or failed; either
    /// way no retry until the next connect or save.
    pub fn registered(&mut self, ok: bool) {
        if ok {
            self.force = false;
        }
        self.stage = Stage::Settled;
    }

    /// What to do now. `base_url` is the server while signed in, `None`
    /// while signed out.
    pub fn next(&mut self, host_up: bool, base_url: Option<&str>) -> Option<Step> {
        if !host_up {
            return None;
        }
        match &self.stage {
            Stage::Stale => {
                self.stage = Stage::Asking;
                Some(Step::Ask)
            }
            Stage::Asking | Stage::Registering | Stage::Settled => None,
            Stage::Known(held) => {
                let held = held.clone();
                match base_url {
                    Some(base) => {
                        let current = !self.force && held.base_url.as_deref().is_some_and(|b| same_server(b, base));
                        if current {
                            self.stage = Stage::Settled;
                            None
                        } else {
                            self.stage = Stage::Registering;
                            Some(Step::Register { base_url: base.trim().trim_end_matches('/').to_string() })
                        }
                    }
                    None => {
                        self.stage = Stage::Settled;
                        held.host_id.is_some().then_some(Step::Clear)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://jait.example";

    fn held(base: Option<&str>) -> Response {
        let r = RailsResult { host_id: base.map(|_| "7".into()), base_url: base.map(Into::into) };
        Response::ok(1, &r)
    }

    fn asked(l: &mut RailsLink, signed_in: Option<&str>) {
        assert_eq!(l.next(true, signed_in), Some(Step::Ask));
        assert_eq!(l.next(true, signed_in), None, "one question at a time");
    }

    #[test]
    fn nothing_happens_while_the_host_is_down() {
        let mut l = RailsLink::default();
        assert_eq!(l.next(false, Some(BASE)), None);
    }

    #[test]
    fn a_signed_in_desktop_registers_an_unregistered_host_once() {
        let mut l = RailsLink::default();
        asked(&mut l, Some(BASE));
        l.answered(&held(None));
        assert_eq!(l.next(true, Some(BASE)), Some(Step::Register { base_url: BASE.into() }));
        assert_eq!(l.next(true, Some(BASE)), None);
        l.registered(true);
        assert_eq!(l.next(true, Some(BASE)), None);
    }

    #[test]
    fn a_host_registered_with_this_server_is_left_alone() {
        let mut l = RailsLink::default();
        asked(&mut l, Some(BASE));
        l.answered(&held(Some("https://jait.example/")));
        assert_eq!(l.next(true, Some(BASE)), None);
    }

    #[test]
    fn another_server_or_another_account_registers_again() {
        let mut l = RailsLink::default();
        asked(&mut l, Some(BASE));
        l.answered(&held(Some("https://old.example")));
        assert_eq!(l.next(true, Some(BASE)), Some(Step::Register { base_url: BASE.into() }));
        l.registered(true);

        l.mark_stale(true);
        asked(&mut l, Some(BASE));
        l.answered(&held(Some(BASE)));
        assert_eq!(l.next(true, Some(BASE)), Some(Step::Register { base_url: BASE.into() }));
        l.registered(true);
        l.mark_stale(false);
        asked(&mut l, Some(BASE));
        l.answered(&held(Some(BASE)));
        assert_eq!(l.next(true, Some(BASE)), None, "force is spent once it worked");
    }

    #[test]
    fn signing_out_clears_a_held_registration_and_nothing_else() {
        let mut l = RailsLink::default();
        asked(&mut l, None);
        l.answered(&held(Some(BASE)));
        assert_eq!(l.next(true, None), Some(Step::Clear));
        assert_eq!(l.next(true, None), None);

        let mut l = RailsLink::default();
        asked(&mut l, None);
        l.answered(&held(None));
        assert_eq!(l.next(true, None), None);
    }

    #[test]
    fn a_failed_registration_waits_for_the_next_connect() {
        let mut l = RailsLink::default();
        asked(&mut l, Some(BASE));
        l.answered(&held(None));
        assert!(matches!(l.next(true, Some(BASE)), Some(Step::Register { .. })));
        l.registered(false);
        assert_eq!(l.next(true, Some(BASE)), None);
        l.mark_stale(false);
        assert_eq!(l.next(true, Some(BASE)), Some(Step::Ask));
    }

    #[test]
    fn an_old_host_that_does_not_know_the_call_settles() {
        let mut l = RailsLink::default();
        asked(&mut l, Some(BASE));
        l.answered(&Response::err(1, jait_proto::control::ErrorCode::Unknown, "?"));
        assert_eq!(l.next(true, Some(BASE)), None);
    }
}
