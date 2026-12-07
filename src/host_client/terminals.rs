//! JRST-826: New, Close and Rename Terminals through the Host. Every decision
//! here is plain so it is unit-tested without a connection: whether a call
//! goes to the Host, how its answer reads, and how the Host's roster is
//! reconciled with the app's strip (a Terminal another client created
//! appears, one it closed goes, a rename follows).
use std::collections::HashSet;

use jait_proto::control::{Call, CreateResult, ErrorCode, Outcome, Response, RosterEntry, TerminalState};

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
    /// The Tab it is in (its id as text).
    pub tab: &'a str,
    /// A move or reorder of it is still unanswered: the roster may be behind.
    pub arranging: bool,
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
    /// JRST-827: strip records the Host holds in another Tab: (key, Tab id).
    pub retab: Vec<(String, String)>,
    /// JRST-827: Tabs whose strip order differs from the Host's: (Tab id,
    /// keys in the Host's order).
    pub order: Vec<(String, Vec<String>)>,
}

impl Plan<'_> {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.adopt.is_empty()
            && self.remove.is_empty()
            && self.rename.is_empty()
            && self.retab.is_empty()
            && self.order.is_empty()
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
    arrangement(&mut plan, local, host);
    plan
}

/// JRST-827: Tab moves and order. A record with an unanswered move or
/// reorder is left alone, and so is its Tab's order, so the roster catching
/// up cannot undo what was just done here.
fn arrangement(plan: &mut Plan, local: &[LocalRecord], host: &[RosterEntry]) {
    let host_of = |key: &str| host.iter().find(|e| e.terminal_id == key);
    // Each local record's Tab once the moves are applied, in strip order.
    let mut placed: Vec<(&str, &str, bool)> = Vec::new();
    for l in local {
        let mut tab = l.tab;
        if !l.arranging {
            if let Some(t) = host_of(l.key).and_then(|e| e.tab_id.as_deref()).filter(|t| *t != l.tab) {
                plan.retab.push((l.key.to_string(), t.to_string()));
                tab = t;
            }
        }
        placed.push((l.key, tab, l.arranging));
    }
    let mut tabs: Vec<&str> = Vec::new();
    for (_, tab, _) in &placed {
        if !tabs.contains(tab) {
            tabs.push(tab);
        }
    }
    for tab in tabs {
        let here: Vec<(&str, bool)> = placed.iter().filter(|p| p.1 == tab).map(|p| (p.0, p.2)).collect();
        if here.len() < 2 || here.iter().any(|(_, arranging)| *arranging) {
            continue;
        }
        let current: Vec<&str> = here.iter().map(|h| h.0).collect();
        let mut wanted = current.clone();
        // Stable: records the Host has no place for go last, in strip order.
        wanted.sort_by_key(|k| host_of(k).map_or(u32::MAX, |e| e.position));
        if wanted != current {
            plan.order.push((tab.to_string(), wanted.into_iter().map(String::from).collect()));
        }
    }
}

/// JRST-827: the Host call for a strip change of a Terminal's place.
pub fn arrange_call(key: &str, change: Arrange) -> Call {
    match change {
        Arrange::MoveToTab(tab) => Call::MoveToTab { terminal_id: key.to_string(), tab_id: tab },
        Arrange::Reorder(index) => Call::Reorder { terminal_id: key.to_string(), index },
    }
}

/// JRST-829: the start label the Host stores (`team/project`, `team`,
/// `/project`, None with neither). Mirrors `jait_host::calls::start_label`.
pub fn start_label(team: Option<&str>, project: Option<&str>) -> Option<String> {
    match (team, project) {
        (None, None) => None,
        (Some(t), None) => Some(t.to_string()),
        (None, Some(p)) => Some(format!("/{p}")),
        (Some(t), Some(p)) => Some(format!("{t}/{p}")),
    }
}

/// JRST-829: folder following. Terminals started on (`team`, `project`) whose
/// folder was `old` take `new`.
pub fn retarget_call(team: &str, project: Option<&str>, old: Option<String>, new: Option<String>) -> Call {
    Call::Retarget { start: start_label(Some(team), project), old_cwd: old, new_cwd: new }
}

/// JRST-870: a Tab's Host Terminal that is running and must be stopped when
/// the Tab closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopTarget {
    pub key: String,
    pub name: String,
    pub busy: bool,
}

/// The Tab's records (`(key, name, tab)`, as `record_names` gives them) that
/// are Open in the Host. Stopped ones need no call. Order follows `records`.
pub fn stop_targets(records: &[(String, String, String)], tab: &str, entries: &[RosterEntry]) -> Vec<StopTarget> {
    records
        .iter()
        .filter(|(_, _, t)| t == tab)
        .filter_map(|(key, name, _)| {
            let e = entries.iter().find(|e| &e.terminal_id == key)?;
            (e.state != TerminalState::Stopped).then(|| StopTarget { key: key.clone(), name: name.clone(), busy: e.busy })
        })
        .collect()
}

/// The `Call::Stop` for closing a Tab. The person has already agreed to stop
/// anything Busy (the confirm modal), so `confirm` is set.
pub fn stop_call(key: &str) -> Call {
    Call::Stop { terminal_id: key.to_string(), confirm: true }
}

/// A change of a Terminal's place, as the strip reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrange {
    MoveToTab(String),
    Reorder(u32),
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
            need: None,
            position: 0,
        }
    }

    #[test]
    fn stop_targets_are_the_tabs_open_host_terminals() {
        let records: Vec<(String, String, String)> = [("a", "A", "t1"), ("b", "B", "t1"), ("c", "C", "t2"), ("d", "D", "t1"), ("e", "E", "t1")]
            .iter()
            .map(|(k, n, t)| (k.to_string(), n.to_string(), t.to_string()))
            .collect();
        let mut a = entry("a", "A", Some("t1"));
        a.state = TerminalState::Idle;
        let mut b = entry("b", "B", Some("t1"));
        b.state = TerminalState::Working;
        b.busy = true;
        let mut c = entry("c", "C", Some("t2"));
        c.state = TerminalState::Idle;
        let d = entry("d", "D", Some("t1")); // Stopped: nothing to stop
        // "e" is not in the Host at all (a local Terminal).
        let got = stop_targets(&records, "t1", &[a, b, c, d]);
        assert_eq!(
            got,
            vec![
                StopTarget { key: "a".into(), name: "A".into(), busy: false },
                StopTarget { key: "b".into(), name: "B".into(), busy: true },
            ]
        );
        assert_eq!(stop_call("a"), Call::Stop { terminal_id: "a".into(), confirm: true });
    }

    #[test]
    fn retarget_call_uses_the_hosts_start_label() {
        assert_eq!(
            retarget_call("t", Some("p"), None, Some("/w".into())),
            Call::Retarget { start: Some("t/p".into()), old_cwd: None, new_cwd: Some("/w".into()) }
        );
        assert_eq!(start_label(Some("t"), None).as_deref(), Some("t"));
        assert_eq!(start_label(None, Some("p")).as_deref(), Some("/p"));
        assert_eq!(start_label(None, None), None);
    }

    fn rec<'a>(key: &'a str, name: &'a str) -> LocalRecord<'a> {
        LocalRecord { key, name, tab: "t", arranging: false }
    }

    fn at<'a>(key: &'a str, tab: &'a str, arranging: bool) -> LocalRecord<'a> {
        LocalRecord { key, name: key, tab, arranging }
    }

    fn placed(id: &str, tab: &str, position: u32) -> RosterEntry {
        RosterEntry { position, ..entry(id, id, Some(tab)) }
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

    #[test]
    fn a_move_elsewhere_retabs_the_record() {
        let host = [placed("a", "t2", 0), placed("b", "t1", 1)];
        let p = plan(&[at("a", "t1", false), at("b", "t1", false)], &host, &HashSet::new(), |_| true);
        assert_eq!(p.retab, vec![("a".to_string(), "t2".to_string())]);
        assert!(p.order.is_empty(), "b alone in t1");
    }

    #[test]
    fn the_strip_follows_the_hosts_positions() {
        let host = [placed("a", "t", 2), placed("b", "t", 0), placed("c", "t", 1)];
        let local = [at("a", "t", false), at("b", "t", false), at("c", "t", false)];
        let p = plan(&local, &host, &HashSet::new(), |_| true);
        assert_eq!(p.order, vec![("t".to_string(), vec!["b".to_string(), "c".to_string(), "a".to_string()])]);
        let in_order = [at("b", "t", false), at("c", "t", false), at("a", "t", false)];
        assert!(plan(&in_order, &host, &HashSet::new(), |_| true).is_empty());
    }

    #[test]
    fn a_record_the_host_has_no_place_for_goes_last() {
        let host = [placed("a", "t", 0)];
        let p = plan(&[at("x", "t", false), at("a", "t", false)], &host, &HashSet::new(), |_| true);
        assert_eq!(p.order, vec![("t".to_string(), vec!["a".to_string(), "x".to_string()])]);
    }

    #[test]
    fn an_unanswered_move_or_reorder_is_not_undone_by_the_roster() {
        let host = [placed("a", "t2", 0), placed("b", "t1", 5), placed("c", "t1", 0)];
        let local = [at("a", "t1", true), at("b", "t1", true), at("c", "t1", false)];
        let p = plan(&local, &host, &HashSet::new(), |_| true);
        assert!(p.retab.is_empty());
        assert!(p.order.is_empty());
    }

    #[test]
    fn strip_changes_become_host_calls() {
        assert_eq!(
            arrange_call("k", Arrange::MoveToTab("t".into())),
            Call::MoveToTab { terminal_id: "k".into(), tab_id: "t".into() }
        );
        assert_eq!(arrange_call("k", Arrange::Reorder(3)), Call::Reorder { terminal_id: "k".into(), index: 3 });
    }
}
