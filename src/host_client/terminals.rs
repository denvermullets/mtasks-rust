//! JRST-826: New, Close and Rename Terminals through the Host. Every decision
//! here is plain so it is unit-tested without a connection: whether a call
//! goes to the Host, how its answer reads, and how the Host's roster is
//! reconciled with the app's strip (a Terminal another client created
//! appears, one it closed goes, a rename follows).
use std::collections::HashSet;

use jait_proto::control::{CreateResult, ErrorCode, Outcome, Response, RosterEntry};

/// Where a Terminal call goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The app's own engine, as before (Host off, or not up).
    Local,
    /// A call to the Host.
    Host,
}

/// A new Terminal: the Host's when the link is up.
pub fn route_create(host_up: bool) -> Route {
    if host_up {
        Route::Host
    } else {
        Route::Local
    }
}

/// Close or rename of an existing Terminal: the Host's when the link is up and
/// the Host knows it (a record not imported yet is still the app's).
pub fn route_existing(host_up: bool, in_host_roster: bool) -> Route {
    if host_up && in_host_roster {
        Route::Host
    } else {
        Route::Local
    }
}

/// The Host's answer to `Call::Create`: the new Terminal's id.
pub fn created(response: &Response) -> Result<String, String> {
    match &response.outcome {
        Outcome::Ok(_) => response
            .result_as::<CreateResult>()
            .map(|r| r.terminal_id)
            .ok_or_else(|| "the Host's answer was not understood".to_string()),
        Outcome::Err(e) => Err(e.message.clone()),
    }
}

/// The Host's answer to `Call::Close`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseAnswer {
    Closed,
    /// A program is running: ask the user, then close with `confirm`.
    NeedsConfirm,
    Failed(String),
}

pub fn close_answer(response: &Response) -> CloseAnswer {
    match &response.outcome {
        Outcome::Ok(_) => CloseAnswer::Closed,
        // Already gone: the strip should drop it all the same.
        Outcome::Err(e) if e.code == ErrorCode::NotFound => CloseAnswer::Closed,
        Outcome::Err(e) if e.code == ErrorCode::NeedsConfirm => CloseAnswer::NeedsConfirm,
        Outcome::Err(e) => CloseAnswer::Failed(e.message.clone()),
    }
}

/// A strip record, as far as reconciling cares.
#[derive(Debug, Clone, Copy)]
pub struct LocalRecord<'a> {
    pub key: &'a str,
    pub name: &'a str,
}

/// What to change in the strip to match the Host's roster.
#[derive(Debug, Default, PartialEq)]
pub struct Plan<'a> {
    /// Host Terminals the strip lacks, in a Tab that is open here.
    pub adopt: Vec<&'a RosterEntry>,
    /// Strip records the Host used to have and no longer does (keys).
    pub remove: Vec<String>,
    /// Strip records whose name differs: (key, the Host's name).
    pub rename: Vec<(String, String)>,
}

impl Plan<'_> {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.adopt.is_empty() && self.remove.is_empty() && self.rename.is_empty()
    }
}

/// Compare the strip with the Host's roster. `seen` is every key the roster
/// has ever shown on this run: only a record the Host once had can have been
/// closed by someone else (a record not imported yet is merely unknown).
pub fn plan<'a>(
    local: &[LocalRecord],
    host: &'a [RosterEntry],
    seen: &HashSet<String>,
    tab_open: impl Fn(&str) -> bool,
) -> Plan<'a> {
    let mut plan = Plan::default();
    for entry in host {
        match local.iter().find(|l| l.key == entry.terminal_id) {
            None => {
                if entry.tab_id.as_deref().is_some_and(&tab_open) {
                    plan.adopt.push(entry);
                }
            }
            Some(l) if l.name != entry.name && !entry.name.trim().is_empty() => {
                plan.rename.push((entry.terminal_id.clone(), entry.name.clone()));
            }
            Some(_) => {}
        }
    }
    for l in local {
        if seen.contains(l.key) && !host.iter().any(|e| e.terminal_id == l.key) {
            plan.remove.push(l.key.to_string());
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_proto::control::TerminalState;

    fn entry(id: &str, name: &str, tab: Option<&str>) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: name.into(),
            tab_id: tab.map(String::from),
            state: TerminalState::Stopped,
            busy: false,
            input_holder: None,
            ended: None,
            position: 0,
        }
    }

    fn rec<'a>(key: &'a str, name: &'a str) -> LocalRecord<'a> {
        LocalRecord { key, name }
    }

    #[test]
    fn create_goes_to_the_host_only_when_up() {
        assert_eq!(route_create(true), Route::Host);
        assert_eq!(route_create(false), Route::Local);
    }

    #[test]
    fn existing_terminals_need_the_host_to_know_them() {
        assert_eq!(route_existing(true, true), Route::Host);
        assert_eq!(route_existing(true, false), Route::Local);
        assert_eq!(route_existing(false, true), Route::Local);
    }

    #[test]
    fn create_answer_reads_the_id() {
        let ok = Response::ok(1, &CreateResult { terminal_id: "t".into() });
        assert_eq!(created(&ok), Ok("t".to_string()));
        let err = Response::err(1, ErrorCode::NotFound, "no such tab");
        assert_eq!(created(&err), Err("no such tab".to_string()));
    }

    #[test]
    fn close_answers() {
        assert_eq!(close_answer(&Response::ok(1, &jait_proto::control::Done {})), CloseAnswer::Closed);
        assert_eq!(close_answer(&Response::err(1, ErrorCode::NeedsConfirm, "busy")), CloseAnswer::NeedsConfirm);
        assert_eq!(close_answer(&Response::err(1, ErrorCode::NotFound, "x")), CloseAnswer::Closed);
        assert_eq!(close_answer(&Response::err(1, ErrorCode::Internal, "boom")), CloseAnswer::Failed("boom".into()));
    }

    #[test]
    fn another_clients_terminal_is_adopted_in_an_open_tab_only() {
        let host = [entry("a", "A", Some("t1")), entry("b", "B", Some("gone")), entry("c", "C", None)];
        let p = plan(&[], &host, &HashSet::new(), |t| t == "t1");
        assert_eq!(p.adopt.len(), 1);
        assert_eq!(p.adopt[0].terminal_id, "a");
    }

    #[test]
    fn a_record_the_host_dropped_goes_but_an_unknown_one_stays() {
        let seen: HashSet<String> = ["old".to_string()].into();
        let p = plan(&[rec("old", "x"), rec("fresh", "y")], &[], &seen, |_| true);
        assert_eq!(p.remove, vec!["old".to_string()]);
    }

    #[test]
    fn a_rename_elsewhere_follows() {
        let host = [entry("a", "New", Some("t"))];
        let p = plan(&[rec("a", "Old")], &host, &HashSet::new(), |_| true);
        assert_eq!(p.rename, vec![("a".to_string(), "New".to_string())]);
        let same = plan(&[rec("a", "New")], &host, &HashSet::new(), |_| true);
        assert!(same.is_empty());
    }
}
