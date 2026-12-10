//! The crash-loop rule (ADR 0008, JRST-846): three Host crashes within five
//! minutes show one "Terminals keep failing" error and stop reconnecting until
//! the user clicks Retry. Plain: `HostState` keeps the timestamps, this only
//! judges them, so it is table-tested with no clock and no timer.

use std::time::{Duration, Instant};

/// How far back a crash still counts.
pub const WINDOW: Duration = Duration::from_secs(5 * 60);
/// This many crashes inside [`WINDOW`] is a loop.
pub const LIMIT: usize = 3;

/// What the panel says once the rule trips.
pub const MESSAGE: &str = "Terminals keep failing";
/// The line under it.
pub const DETAIL: &str = "The Terminal Host stopped three times in five minutes. Retry to reconnect.";

/// Whether `crashes` (any order) hold [`LIMIT`] or more inside the last
/// [`WINDOW`] ending at `now`. A crash exactly `WINDOW` old still counts;
/// one in the future (clock oddity) counts as now.
pub fn is_loop(crashes: &[Instant], now: Instant) -> bool {
    crashes.iter().filter(|t| now.saturating_duration_since(**t) <= WINDOW).count() >= LIMIT
}

/// Drop crashes too old to matter, so the list stays tiny.
pub fn prune(crashes: &mut Vec<Instant>, now: Instant) {
    crashes.retain(|t| now.saturating_duration_since(*t) <= WINDOW);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn rule_table() {
        let base = Instant::now();
        // (crash offsets in seconds from base, now offset, expected)
        let cases: &[(&[u64], u64, bool)] = &[
            (&[], 0, false),
            (&[0], 0, false),
            (&[0, 10], 10, false),
            (&[0, 10, 20], 20, true),
            (&[0, 100, 200], 200, true),
            (&[0, 150, 300], 300, true),
            // Three, but the first is a second past the window.
            (&[0, 150, 301], 301, false),
            (&[0, 200, 400], 400, false),
            // Spread out: never three inside any five minutes.
            (&[0, 400, 800, 1200], 1200, false),
            // Three old crashes then time passes.
            (&[0, 10, 20], 400, false),
            // Four, only the last three inside.
            (&[0, 400, 500, 600], 600, true),
            // Order does not matter.
            (&[20, 0, 10], 20, true),
        ];
        for (crashes, now, want) in cases {
            let list: Vec<Instant> = crashes.iter().map(|s| base + secs(*s)).collect();
            assert_eq!(is_loop(&list, base + secs(*now)), *want, "{crashes:?} at {now}");
        }
    }

    #[test]
    fn prune_keeps_only_the_window() {
        let base = Instant::now();
        let mut list = vec![base, base + secs(100), base + secs(400)];
        prune(&mut list, base + secs(400));
        assert_eq!(list, vec![base + secs(100), base + secs(400)]);
    }
}
