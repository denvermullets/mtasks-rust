//! "Terminals need a restart to update" (ADR 0008, JRST-843): the app and the
//! running Host are more than one protocol major apart. The Host decides
//! (`hello::negotiate`); this module only classifies the refusal it sent back
//! and words the screen. Plain, so it is table-tested.

use jait_proto::control::RosterEntry;
use jait_proto::hello::{negotiate, Negotiated, ProtocolVersion};

/// The panel's title for this state.
pub const TITLE: &str = "Terminals need a restart to update";

/// How `app` sits against `host` in the N / N-1 window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compat {
    /// The Host serves this app.
    Within,
    /// The Host is older than the app: restarting the Host upgrades it.
    HostTooOld,
    /// The app is more than one major behind the Host: only updating the app helps.
    AppTooOld,
}

/// The decision: uses the same rule the Host applies, so the two cannot drift.
pub fn classify(app: ProtocolVersion, host: ProtocolVersion) -> Compat {
    match negotiate(host, &[], app, &[]) {
        Negotiated::Serve { .. } => Compat::Within,
        Negotiated::Refuse { .. } if app.major > host.major => Compat::HostTooOld,
        Negotiated::Refuse { .. } => Compat::AppTooOld,
    }
}

impl Compat {
    /// Whether a Host restart is the fix (and so the button is offered).
    pub fn can_restart(self) -> bool {
        self == Compat::HostTooOld
    }
}

/// Names of the Busy Terminals in `entries`, in order (unnamed ones by id).
pub fn busy_names(entries: &[RosterEntry]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.busy)
        .map(|e| if e.name.trim().is_empty() { e.terminal_id.clone() } else { e.name.clone() })
        .collect()
}

/// The text under the title: what is wrong, and which Terminals a restart ends.
pub fn explain(compat: Compat, app: ProtocolVersion, host: ProtocolVersion, busy: &[String]) -> String {
    let mut s = match compat {
        Compat::HostTooOld => format!(
            "The Terminal Host (protocol {host}) is older than this app (protocol {app}). Restarting it updates it and closes your Terminals."
        ),
        Compat::AppTooOld => format!(
            "The Terminal Host (protocol {host}) is newer than this app (protocol {app}). Update the app to use your Terminals."
        ),
        Compat::Within => format!("The Terminal Host (protocol {host}) refused this app (protocol {app})."),
    };
    if compat.can_restart() && !busy.is_empty() {
        s.push_str("\nBusy right now: ");
        s.push_str(&busy.join(", "));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::{RosterEntry, TerminalState};

    fn v(major: u32, minor: u32) -> ProtocolVersion {
        ProtocolVersion { major, minor }
    }

    fn entry(id: &str, name: &str, busy: bool) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: name.into(),
            tab_id: None,
            state: TerminalState::Idle,
            busy,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    #[test]
    fn window_table() {
        use Compat::*;
        let cases = [
            (v(1, 0), v(1, 0), Within),
            (v(1, 9), v(1, 0), Within),
            (v(1, 0), v(2, 0), Within), // app N-1
            (v(2, 0), v(1, 5), HostTooOld),
            (v(5, 0), v(2, 0), HostTooOld),
            (v(1, 0), v(3, 0), AppTooOld),
            (v(2, 0), v(4, 1), AppTooOld),
        ];
        for (app, host, want) in cases {
            assert_eq!(classify(app, host), want, "app {app} host {host}");
        }
    }

    #[test]
    fn only_an_old_host_can_be_restarted() {
        assert!(Compat::HostTooOld.can_restart());
        assert!(!Compat::AppTooOld.can_restart());
        assert!(!Compat::Within.can_restart());
    }

    #[test]
    fn busy_names_lists_only_busy_ones() {
        let r = [entry("a", "build", true), entry("b", "idle", false), entry("c", " ", true)];
        assert_eq!(busy_names(&r), vec!["build".to_string(), "c".to_string()]);
    }

    #[test]
    fn explanation_lists_busy_terminals_only_when_a_restart_is_offered() {
        let busy = vec!["build".to_string(), "server".to_string()];
        let t = explain(Compat::HostTooOld, v(2, 0), v(1, 0), &busy);
        assert!(t.contains("build, server") && t.contains("1.0") && t.contains("2.0"), "{t}");
        assert!(!explain(Compat::HostTooOld, v(2, 0), v(1, 0), &[]).contains("Busy"));
        let t = explain(Compat::AppTooOld, v(1, 0), v(3, 0), &busy);
        assert!(!t.contains("build") && t.contains("Update the app"), "{t}");
    }
}
