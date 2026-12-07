//! Quitting with a Terminal Host (ADR 0007, 0008, JRST-838).
//!
//! With background running allowed the Host is a Login Item that outlives the
//! app, so quitting only detaches: Host Terminals keep running and a Busy one
//! is no reason to ask. When it is declined (or the Host is a child of the app)
//! the Host stops with the app, so a Busy Terminal gets the same confirmation
//! as before the Host existed. Local Terminals always die with the app.

use crate::terminal::panel::QuitPlan;

/// What happens to Host Terminals when the app quits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// The Host keeps running (registered Login Item): quitting detaches.
    Outlives,
    /// The Host ends with the app (app-owned child, or no Host at all).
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

/// What a quit request does. `host_busy` counts Host Terminals only while the
/// link is up (a stale roster is not evidence of a running program).
pub fn plan(local_busy: bool, host_busy: bool, fate: Fate, confirmed: bool, shutting_down: bool) -> QuitPlan {
    let host_asks = host_busy && fate == Fate::Stops;
    crate::terminal::panel::quit_plan(local_busy || host_asks, confirmed, shutting_down)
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
        assert_eq!(fate(Startup::Off, false), Stops);
    }

    #[test]
    fn the_quit_decision_table() {
        // (local_busy, host_busy, fate, confirmed, shutting_down) -> plan
        let table = [
            (false, false, Outlives, false, false, Shutdown),
            (false, false, Stops, false, false, Shutdown),
            // Allowed: a Busy Host Terminal never asks.
            (false, true, Outlives, false, false, Shutdown),
            // Declined: it asks, cancelling keeps the app open (no Shutdown until confirmed).
            (false, true, Stops, false, false, Ask),
            (false, true, Stops, true, false, Shutdown),
            // Local Terminals die with the app either way.
            (true, false, Outlives, false, false, Ask),
            (true, true, Outlives, false, false, Ask),
            (true, false, Stops, true, false, Shutdown),
            // A quit already under way.
            (true, true, Stops, true, true, Ignore),
            (false, false, Outlives, false, true, Ignore),
        ];
        for (lb, hb, f, c, s, want) in table {
            assert_eq!(plan(lb, hb, f, c, s), want, "local {lb} host {hb} {f:?} confirmed {c} shutting {s}");
        }
    }
}
