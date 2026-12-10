//! The one-time import of the app's `terminal_records` into the Host
//! (JRST-818, ADR 0007). Plain decision logic; the app does the I/O.
//!
//! Flow: once the link is up and the roster is loaded, and the import is not
//! yet confirmed or tried on this connection, the app reads its records and
//! asks [`decide`]. `Send` -> `Call::Import`. The Host's answer goes through
//! [`outcome`]; only `Confirmed` is written down (`db::host_import`). A failed
//! or refused import changes nothing locally and is tried again on the next
//! connect (the "tried" flag lives per connection in `HostState`).

use std::collections::HashSet;

use jait_proto::control::{ImportResult, ImportTerminal, Response};

use crate::db::terminal_records::Stored;

/// Cheap first check, before the records are read: is an import worth
/// considering right now?
pub fn wanted(up: bool, roster_loaded: bool, confirmed: bool, tried_this_connection: bool) -> bool {
    up && roster_loaded && !confirmed && !tried_this_connection
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Nothing to do (no records).
    Skip,
    /// The Host already holds other Terminals, so it would refuse; the app's
    /// own records stay behind. Worth telling the user (JRST-818).
    HostHoldsOthers,
    /// The Host already holds every record (a confirmation was lost): record
    /// it as confirmed without sending.
    Confirm,
    /// Send this `Call::Import`.
    Send(Vec<ImportTerminal>),
}

/// `host_keys`: the Terminal ids in the Host's roster. The Host accepts an
/// import only while it holds no records, so a non-empty roster is never sent to.
pub fn decide(local: &[Stored], host_keys: &[&str]) -> Action {
    if local.is_empty() {
        return Action::Skip;
    }
    if host_keys.is_empty() {
        return Action::Send(payload(local));
    }
    let held: HashSet<&str> = host_keys.iter().copied().collect();
    if local.iter().all(|s| held.contains(s.key.as_str())) {
        Action::Confirm
    } else {
        Action::HostHoldsOthers
    }
}

/// The records as the Host takes them: keys kept, app order, team and project
/// carried across (the Host builds the start label from them).
pub fn payload(local: &[Stored]) -> Vec<ImportTerminal> {
    local
        .iter()
        .map(|s| ImportTerminal {
            key: s.key.clone(),
            name: s.name.clone(),
            tab_id: s.tab_id.to_string(),
            cwd: s.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            team_id: Some(s.team_id.clone()).filter(|t| !t.is_empty()),
            project_id: s.project_id.clone().filter(|p| !p.is_empty()),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The Host stored `imported` records; write the confirmation down.
    Confirmed { imported: usize },
    /// Refused or failed; leave everything as it was, try next connect.
    NotImported(String),
}

pub fn outcome(response: &Response) -> Outcome {
    match &response.outcome {
        jait_proto::control::Outcome::Ok(_) => match response.result_as::<ImportResult>() {
            Some(r) => Outcome::Confirmed { imported: r.imported },
            None => Outcome::NotImported("unreadable import result".into()),
        },
        jait_proto::control::Outcome::Err(e) => Outcome::NotImported(e.message.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::TabId;
    use jait_proto::control::ErrorCode;
    use std::path::PathBuf;

    fn rec(key: &str, team: &str, project: Option<&str>, cwd: Option<&str>) -> Stored {
        Stored {
            key: key.into(),
            tab_id: TabId::parse(&format!("{:032x}", 7)).unwrap(),
            team_id: team.into(),
            project_id: project.map(Into::into),
            name: format!("n-{key}"),
            cwd: cwd.map(PathBuf::from),
        }
    }

    #[test]
    fn wanted_only_when_up_loaded_unconfirmed_and_untried() {
        assert!(wanted(true, true, false, false));
        assert!(!wanted(false, true, false, false));
        assert!(!wanted(true, false, false, false));
        assert!(!wanted(true, true, true, false));
        assert!(!wanted(true, true, false, true));
    }

    #[test]
    fn empty_host_gets_every_record_in_order() {
        let local = [rec("a", "t1", Some("p1"), Some("/x")), rec("b", "t1", None, None)];
        let Action::Send(p) = decide(&local, &[]) else { panic!("expected Send") };
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].key.as_str(), p[1].key.as_str()), ("a", "b"));
        assert_eq!(p[0].name, "n-a");
        assert_eq!(p[0].tab_id, local[0].tab_id.to_string());
        assert_eq!(p[0].cwd.as_deref(), Some("/x"));
        assert_eq!(p[0].team_id.as_deref(), Some("t1"));
        assert_eq!(p[0].project_id.as_deref(), Some("p1"));
        assert_eq!(p[1].cwd, None);
        assert_eq!(p[1].project_id, None);
    }

    #[test]
    fn blank_team_is_not_sent() {
        let p = payload(&[rec("a", "", None, None)]);
        assert_eq!(p[0].team_id, None);
    }

    #[test]
    fn nothing_local_skips() {
        assert_eq!(decide(&[], &[]), Action::Skip);
        assert_eq!(decide(&[], &["x"]), Action::Skip);
    }

    #[test]
    fn a_host_with_other_terminals_is_never_sent_to() {
        assert_eq!(decide(&[rec("a", "t", None, None)], &["z"]), Action::HostHoldsOthers);
    }

    #[test]
    fn a_host_that_already_holds_every_record_confirms_without_sending() {
        let local = [rec("a", "t", None, None), rec("b", "t", None, None)];
        assert_eq!(decide(&local, &["b", "a", "extra"]), Action::Confirm);
    }

    #[test]
    fn ok_confirms_and_errors_do_not() {
        assert_eq!(outcome(&Response::ok(1, &ImportResult { imported: 3 })), Outcome::Confirmed { imported: 3 });
        assert_eq!(
            outcome(&Response::err(1, ErrorCode::Refused, "Host already has records")),
            Outcome::NotImported("Host already has records".into())
        );
        assert!(matches!(outcome(&Response::ok(1, &"junk")), Outcome::NotImported(_)));
    }
}
