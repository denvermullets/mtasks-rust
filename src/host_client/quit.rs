//! Quitting with a Terminal Host (ADR 0007, 0008, JRST-838).
//!
//! With background running allowed the Host is a Login Item that outlives the
//! app, so quitting only detaches: Host Terminals keep running and a Busy one
//! is no reason to ask. When it is declined (or the Host is a child of the app)
//! the Host stops with the app, so a Busy Terminal gets the same confirmation
//! as before the Host existed. Every Terminal runs on the Host, so the Busy
//! facts come from its roster only.

use crate::terminal::panel::QuitPlan;

/// What happens to Host Terminals when the app quits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// The Host keeps running (registered Login Item): quitting detaches.
    Outlives,
    /// The Host ends with the app (an app-owned child).
    Stops,
}

/// The Host's fate from the startup choice and whether this process spawned it.
pub fn fate(startup: super::login_item::Startup, owns_host: bool) -> Fate {
    if startup == super::login_item::Startup::Register && !owns_host {
        Fate::Outlives
    } else {
        Fate::Stops
    }
}

/// [`fate`] for this process.
pub fn fate_now(answer: super::login_item::Answer) -> Fate {
    fate(super::login_item::startup_now(answer), super::owns_host())
}

/// Whether quitting (or restarting to update) must ask about a Busy Terminal:
/// only when the Host ends with the app. `host_busy` counts Host Terminals
/// only while the link is up (a stale roster is not evidence of a running
/// program).
pub fn asks(host_busy: bool, fate: Fate) -> bool {
    host_busy && fate == Fate::Stops
}

/// What a quit request does.
pub fn plan(host_busy: bool, fate: Fate, confirmed: bool, shutting_down: bool) -> QuitPlan {
    crate::terminal::panel::quit_plan(asks(host_busy, fate), confirmed, shutting_down)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_client::login_item::Startup;
    use Fate::*;
    use QuitPlan::*;

    #[test]
    fn only_a_registered_host_we_did_not_start_outlives_the_app() {
        assert_eq!(fate(Startup::Register, false), Outlives);
        assert_eq!(fate(Startup::Register, true), Stops);
        assert_eq!(fate(Startup::SpawnChild, false), Stops);
        assert_eq!(fate(Startup::Ask, false), Stops);
        assert_eq!(fate(Startup::Ask, true), Stops);
    }

    #[test]
    fn the_quit_decision_table() {
        // (host_busy, fate, confirmed, shutting_down) -> plan
        let table = [
            (false, Outlives, false, false, Shutdown),
            (false, Stops, false, false, Shutdown),
            // Allowed: a Busy Host Terminal never asks.
            (true, Outlives, false, false, Shutdown),
            // Declined: it asks, cancelling keeps the app open (no Shutdown until confirmed).
            (true, Stops, false, false, Ask),
            (true, Stops, true, false, Shutdown),
            // A quit already under way.
            (true, Stops, true, true, Ignore),
            (false, Outlives, false, true, Ignore),
        ];
        for (hb, f, c, s, want) in table {
            assert_eq!(plan(hb, f, c, s), want, "host {hb} {f:?} confirmed {c} shutting {s}");
        }
    }

    #[test]
    fn only_a_host_that_stops_with_the_app_asks_about_a_busy_terminal() {
        assert!(asks(true, Stops));
        assert!(!asks(true, Outlives));
        assert!(!asks(false, Stops));
    }
}
