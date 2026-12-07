//! Each Tab's Terminals (`Scope::tab`): names and order, with no engine. A name is the user's, never the program's title (JRST-399).
//! JRST-413 stores one record per entry: Tab, name, working directory.
//!
//! The roster reports each change to the strip (`take_changes`) and the app
//! stores them (`db::terminal_records::apply`), so the roster itself knows
//! nothing of the database.
use std::path::{Path, PathBuf};

#[cfg(test)]
use super::Scope;
use super::TerminalId;
use crate::db::terminal_records::{Change, Stored};
use crate::tabs::TabId;

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The stored record's id: stable across launches and restarts, unlike `id`.
    pub key: String,
    pub id: TerminalId,
    /// The Tab it belongs to.
    pub tab: TabId,
    /// The team the Tab was on when it started. Kept when the Tab moves on.
    pub team: String,
    /// The project the Tab was on when it started, if any. Kept likewise.
    pub project: Option<String>,
    pub name: String,
    /// The directory the shell was started in; Restart reuses it.
    pub cwd: Option<PathBuf>,
    /// Whether `id` is a real shell's. False for a restored record that has
    /// not started: it is in the strip but has no engine.
    pub shell: bool,
}

#[derive(Debug)]
pub struct Roster {
    records: Vec<Record>,
    changes: Vec<Change>,
    /// Placeholder ids handed to restored records, counting down from the top
    /// of the id space; the engine counts up from 1, so they never meet.
    next_placeholder: u64,
}

impl Default for Roster {
    fn default() -> Self {
        Roster { records: Vec::new(), changes: Vec::new(), next_placeholder: u64::MAX }
    }
}

/// The first name no name in `taken` uses. With the team's identifier: "JRST",
/// then "JRST 2", "JRST 3"…; without one: "Terminal 1", "Terminal 2"…
pub fn default_name(label: Option<&str>, taken: &[&str]) -> String {
    let candidate = |n: usize| match label {
        Some(l) if n == 1 => l.to_string(),
        Some(l) => format!("{l} {n}"),
        None => format!("Terminal {n}"),
    };
    let n = (1..).find(|&n| !taken.contains(&candidate(n).as_str())).unwrap_or(1);
    candidate(n)
}

impl Roster {
    /// Add a Terminal to the Tab of `scope`; returns the default name it got.
#[cfg(test)]
    pub fn add(&mut self, id: TerminalId, scope: &Scope, cwd: Option<PathBuf>) -> String {
        self.add_labeled(id, scope, cwd, None)
    }

    /// `add`, naming the Terminal after `label` (the team's identifier) when given.
#[cfg(test)]
    pub fn add_labeled(
        &mut self,
        id: TerminalId,
        scope: &Scope,
        cwd: Option<PathBuf>,
        label: Option<&str>,
    ) -> String {
        let name = {
            let taken: Vec<&str> = self.of_tab(scope.tab).map(|r| r.name.as_str()).collect();
            default_name(label, &taken)
        };
        let key = uuid::Uuid::new_v4().to_string();
        self.changes.push(Change::Added(Stored {
            key: key.clone(),
            tab_id: scope.tab,
            team_id: scope.team.clone(),
            project_id: scope.project.clone(),
            name: name.clone(),
            cwd: cwd.clone(),
        }));
        self.records.push(Record {
            key,
            id,
            tab: scope.tab,
            team: scope.team.clone(),
            project: scope.project.clone(),
            name: name.clone(),
            cwd,
            shell: true,
        });
        name
    }

    /// Put stored records back in the strip without a shell. Each gets a
    /// placeholder id until `replace_id` gives it its shell's; nothing is
    /// reported as a change, since it is already stored.
    pub fn restore(&mut self, stored: Vec<Stored>) {
        for s in stored {
            let id = TerminalId(self.next_placeholder);
            self.next_placeholder -= 1;
            self.records.push(Record {
                key: s.key,
                id,
                tab: s.tab_id,
                team: s.team_id,
                project: s.project_id,
                name: s.name,
                cwd: s.cwd,
                shell: false,
            });
        }
    }

    /// JRST-826: a Terminal the Host has and the strip lacks (another client
    /// made it, or this one asked the Host to). No shell here, and nothing is
    /// reported as a change: the Host stores it. Returns its placeholder id.
    pub fn adopt(&mut self, key: String, tab: TabId, team: String, project: Option<String>, name: String) -> TerminalId {
        let id = TerminalId(self.next_placeholder);
        self.next_placeholder -= 1;
        self.records.push(Record { key, id, tab, team, project, name, cwd: None, shell: false });
        id
    }

    /// JRST-826: the team and project a record started on, once known.
    pub fn set_start(&mut self, key: &str, team: &str, project: Option<&str>) {
        if let Some(r) = self.records.iter_mut().find(|r| r.key == key) {
            r.team = team.to_string();
            r.project = project.map(String::from);
        }
    }

    /// The record with this id if it has no shell yet (restored and never
    /// shown): the one a pane starting it needs.
#[cfg(test)]
    pub fn unstarted(&self, id: TerminalId) -> Option<&Record> {
        self.get(id).filter(|r| !r.shell)
    }

    pub fn remove(&mut self, id: TerminalId) {
        if let Some(r) = self.get(id) {
            self.changes.push(Change::Removed { key: r.key.clone() });
        }
        self.records.retain(|r| r.id != id);
    }

    /// The Terminal's shell ended with its Tab but its record stays: it is
    /// unstarted again, under a new placeholder id. Returns that id.
    pub fn stop(&mut self, id: TerminalId) -> Option<TerminalId> {
        let new = TerminalId(self.next_placeholder);
        let r = self.records.iter_mut().find(|r| r.id == id)?;
        self.next_placeholder -= 1;
        r.id = new;
        r.shell = false;
        Some(new)
    }

    /// Delete every record of a Tab for good.
#[cfg(test)]
    pub fn forget_tab(&mut self, tab: TabId) {
        for id in self.ids_of_tab(tab) {
            self.remove(id);
        }
    }

    /// The changes since the last call, in order, for the app to store.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Every record, in strip order.
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn get(&self, id: TerminalId) -> Option<&Record> {
        self.records.iter().find(|r| r.id == id)
    }

    /// The record key of the Terminal with this id.
    pub fn key_of(&self, id: TerminalId) -> Option<String> {
        self.get(id).map(|r| r.key.clone())
    }

    /// The Terminal's current id, from its record key.
    pub fn id_of_key(&self, key: &str) -> Option<TerminalId> {
        self.records.iter().find(|r| r.key == key).map(|r| r.id)
    }

    /// Every Terminal started on the team, in any Tab.
    pub fn of_team<'a>(&'a self, team: &'a str) -> impl Iterator<Item = &'a Record> {
        self.records.iter().filter(move |r| r.team == team)
    }

    /// The Terminals of one Tab, in the order they were added.
    pub fn of_tab(&self, tab: TabId) -> impl Iterator<Item = &Record> {
        self.records.iter().filter(move |r| r.tab == tab)
    }

    #[cfg(test)]
    pub fn ids_of_team(&self, team: &str) -> Vec<TerminalId> {
        self.of_team(team).map(|r| r.id).collect()
    }

    pub fn ids_of_tab(&self, tab: TabId) -> Vec<TerminalId> {
        self.of_tab(tab).map(|r| r.id).collect()
    }

    /// Rename; an empty (or blank) name is refused and the old one kept.
    /// Returns whether the name changed.
    pub fn rename(&mut self, id: TerminalId, name: &str) -> bool {
        let name = name.trim();
        match self.records.iter_mut().find(|r| r.id == id) {
            Some(r) if !name.is_empty() && r.name != name => {
                r.name = name.to_string();
                self.changes.push(Change::Renamed { key: r.key.clone(), name: r.name.clone() });
                true
            }
            _ => false,
        }
    }

    /// Where Terminals on `team` were started: the team's own (`None`) and
    /// each project of it, in any Tab.
    pub fn starts_of_team(&self, team: &str) -> Vec<Option<String>> {
        let mut starts: Vec<Option<String>> = Vec::new();
        for r in self.of_team(team) {
            if !starts.contains(&r.project) {
                starts.push(r.project.clone());
            }
        }
        starts
    }

    /// The folder for Terminals started on (`team`, `project`) changed from
    /// `old` to `new`: every record started there with `old` starts its next
    /// shell (Restart, or the next launch) in `new`, whichever Tab it is in. A
    /// live shell of an Open Terminal does not move.
    pub fn retarget(&mut self, team: &str, project: Option<&str>, old: Option<&Path>, new: Option<&Path>) {
        for r in self.records.iter_mut() {
            if r.team == team && r.project.as_deref() == project && r.cwd.as_deref() == old {
                r.cwd = new.map(Path::to_path_buf);
                self.changes.push(Change::Moved { key: r.key.clone(), cwd: r.cwd.clone() });
            }
        }
    }

    /// Hand a Terminal to another Tab: it keeps its shell, name, folder and
    /// start context. Returns whether it moved (false for an unknown id or
    /// the Tab it is already in).
    pub fn reassign(&mut self, id: TerminalId, tab: TabId) -> bool {
        match self.records.iter_mut().find(|r| r.id == id && r.tab != tab) {
            Some(r) => {
                r.tab = tab;
                self.changes.push(Change::Retabbed { key: r.key.clone(), tab_id: tab });
                true
            }
            None => false,
        }
    }

    /// JRST-827: put `id` at `index` among its Tab's records (clamped).
    /// Returns whether the order changed. Reports nothing: with the Host up
    /// the Host stores the order.
#[cfg(test)]
    pub fn move_to_index(&mut self, id: TerminalId, index: usize) -> bool {
        let Some(tab) = self.get(id).map(|r| r.tab) else { return false };
        let mut keys: Vec<String> = self.of_tab(tab).map(|r| r.key.clone()).collect();
        let from = keys.iter().position(|k| self.key_of(id).as_deref() == Some(k)).unwrap_or(0);
        let key = keys.remove(from);
        keys.insert(index.min(keys.len()), key);
        self.set_tab_order(tab, &keys)
    }

    /// JRST-827: lay out the records of `tab` in the order of `keys` (records
    /// not listed keep their relative order, after the listed ones), in the
    /// slots that Tab's records already occupy. Returns whether it changed.
    pub fn set_tab_order(&mut self, tab: TabId, keys: &[String]) -> bool {
        let slots: Vec<usize> =
            self.records.iter().enumerate().filter(|(_, r)| r.tab == tab).map(|(i, _)| i).collect();
        let mut taken: Vec<Record> = slots.iter().map(|&i| self.records[i].clone()).collect();
        let rank = |r: &Record| keys.iter().position(|k| *k == r.key).unwrap_or(usize::MAX);
        taken.sort_by_key(rank);
        let changed = slots.iter().zip(&taken).any(|(&i, r)| self.records[i].key != r.key);
        for (&i, r) in slots.iter().zip(taken) {
            self.records[i] = r;
        }
        changed
    }

    /// JRST-827: the Host moved this Terminal to `tab`. Reports nothing (the
    /// Host stores it). Returns whether it moved.
    pub fn retab_from_host(&mut self, key: &str, tab: TabId) -> bool {
        match self.records.iter_mut().find(|r| r.key == key && r.tab != tab) {
            Some(r) => {
                r.tab = tab;
                true
            }
            None => false,
        }
    }

    /// A restarted shell has a new id but keeps its name, place and directory.
#[cfg(test)]
    pub fn replace_id(&mut self, old: TerminalId, new: TerminalId) {
        if let Some(r) = self.records.iter_mut().find(|r| r.id == old) {
            r.id = new;
            r.shell = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> TerminalId {
        TerminalId(n)
    }

    #[test]
    fn retargeting_moves_only_the_records_that_followed_the_old_folder() {
        let mut r = Roster::default();
        let a = Scope::team("a");
        r.add(id(1), &a, None);
        r.add(id(2), &a, Some("/elsewhere".into()));
        r.add(id(3), &Scope::project("a", "p"), None);
        r.take_changes();
        r.retarget("a", None, None, Some(Path::new("/work")));
        assert_eq!(r.get(id(1)).unwrap().cwd, Some("/work".into()));
        assert_eq!(r.get(id(2)).unwrap().cwd, Some("/elsewhere".into()));
        assert_eq!(r.get(id(3)).unwrap().cwd, None, "a project's folder is its own");
        let key = r.key_of(id(1)).unwrap();
        assert_eq!(r.take_changes(), vec![Change::Moved { key, cwd: Some("/work".into()) }]);
    }

    #[test]
    fn names_count_up_per_tab() {
        let mut r = Roster::default();
        assert_eq!(r.add(id(1), &Scope::team("a"), None), "Terminal 1");
        assert_eq!(r.add(id(2), &Scope::team("a"), None), "Terminal 2");
        assert_eq!(r.add(id(3), &Scope::new(Scope::tab_n(2), "b", None), None), "Terminal 1");
    }

    #[test]
    fn names_start_with_the_team_identifier() {
        let mut r = Roster::default();
        let a = Scope::team("a");
        assert_eq!(r.add_labeled(id(1), &a, None, Some("JRST")), "JRST");
        assert_eq!(r.add_labeled(id(2), &a, None, Some("JRST")), "JRST 2");
        r.remove(id(1));
        assert_eq!(r.add_labeled(id(3), &a, None, Some("JRST")), "JRST");
        assert_eq!(r.add_labeled(id(4), &a, None, Some("JRST")), "JRST 3");
    }

    #[test]
    fn a_freed_number_is_reused_lowest_first() {
        let mut r = Roster::default();
        for n in 1..=3 {
            r.add(id(n), &Scope::team("a"), None);
        }
        r.remove(id(1));
        r.remove(id(2));
        assert_eq!(r.add(id(4), &Scope::team("a"), None), "Terminal 1");
        assert_eq!(r.add(id(5), &Scope::team("a"), None), "Terminal 2");
        assert_eq!(r.add(id(6), &Scope::team("a"), None), "Terminal 4");
    }

    #[test]
    fn a_renamed_terminal_frees_its_number_and_keeps_the_new_name() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), None);
        assert!(r.rename(id(1), "  claude "));
        assert_eq!(r.get(id(1)).unwrap().name, "claude");
        assert_eq!(r.add(id(2), &Scope::team("a"), None), "Terminal 1");
    }

    #[test]
    fn an_empty_name_is_refused() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), None);
        assert!(!r.rename(id(1), "   "));
        assert_eq!(r.get(id(1)).unwrap().name, "Terminal 1");
    }

    #[test]
    fn a_restarted_terminal_keeps_name_place_and_directory() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), Some("/tmp".into()));
        r.add(id(2), &Scope::team("a"), None);
        r.rename(id(1), "api");
        r.replace_id(id(1), id(9));
        assert_eq!(r.ids_of_team("a"), vec![id(9), id(2)]);
        let rec = r.get(id(9)).unwrap();
        assert_eq!((rec.name.as_str(), rec.cwd.clone()), ("api", Some("/tmp".into())));
    }

    #[test]
    fn adding_renaming_and_removing_are_reported_once_in_order() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), Some("/tmp".into()));
        r.rename(id(1), "api");
        r.rename(id(1), "api"); // no change, nothing reported
        r.remove(id(1));
        let key = match &r.take_changes()[..] {
            [Change::Added(s), Change::Renamed { key: k1, name }, Change::Removed { key: k2 }] => {
                assert_eq!((s.team_id.as_str(), s.name.as_str(), s.cwd.clone()), ("a", "Terminal 1", Some("/tmp".into())));
                assert_eq!(name, "api");
                assert_eq!((k1, k2), (&s.key, &s.key));
                s.key.clone()
            }
            other => panic!("unexpected changes {other:?}"),
        };
        assert!(!key.is_empty());
        assert!(r.take_changes().is_empty());
    }

    #[test]
    fn a_stopped_terminal_keeps_its_record_unstarted() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), Some("/tmp".into()));
        r.rename(id(1), "api");
        r.take_changes();
        let new = r.stop(id(1)).unwrap();
        assert!(r.get(id(1)).is_none());
        let rec = r.unstarted(new).unwrap();
        assert_eq!((rec.name.as_str(), rec.cwd.clone()), ("api", Some("/tmp".into())));
        assert!(r.take_changes().is_empty(), "nothing is deleted from the store");
        r.forget_tab(Scope::tab_n(1));
        assert!(matches!(&r.take_changes()[..], [Change::Removed { .. }]));
    }

    #[test]
    fn a_restart_keeps_the_stored_record() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), None);
        let key = r.get(id(1)).unwrap().key.clone();
        r.take_changes();
        r.replace_id(id(1), id(2));
        assert_eq!(r.get(id(2)).unwrap().key, key);
        assert!(r.take_changes().is_empty());
    }

    fn stored(key: &str, team: &str, name: &str, cwd: Option<&str>) -> Stored {
        Stored {
            key: key.into(),
            tab_id: Scope::tab_n(1),
            team_id: team.into(),
            project_id: None,
            name: name.into(),
            cwd: cwd.map(Into::into),
        }
    }

    fn in_tab(n: u128, team: &str, project: Option<&str>) -> Scope {
        Scope::new(Scope::tab_n(n), team, project.map(Into::into))
    }

    #[test]
    fn a_tabs_terminals_are_its_own_whatever_team_or_project_they_started_on() {
        let mut r = Roster::default();
        let tab1 = Scope::tab_n(1);
        let tab2 = Scope::tab_n(2);
        assert_eq!(r.add(id(1), &in_tab(1, "a", None), None), "Terminal 1");
        assert_eq!(r.add(id(2), &in_tab(1, "a", Some("p")), None), "Terminal 2");
        assert_eq!(r.add(id(3), &in_tab(1, "b", None), None), "Terminal 3");
        assert_eq!(r.add(id(4), &in_tab(2, "a", None), None), "Terminal 1", "names count up per Tab");
        assert_eq!(r.ids_of_tab(tab1), vec![id(1), id(2), id(3)]);
        assert_eq!(r.ids_of_tab(tab2), vec![id(4)]);
        match &r.take_changes()[1] {
            Change::Added(s) => {
                assert_eq!((s.tab_id, s.team_id.as_str(), s.project_id.as_deref()), (tab1, "a", Some("p")));
            }
            other => panic!("unexpected change {other:?}"),
        }
    }

    #[test]
    fn a_restored_record_goes_back_in_its_tab() {
        let mut r = Roster::default();
        r.restore(vec![
            Stored { tab_id: Scope::tab_n(5), project_id: Some("p".into()), ..stored("k1", "a", "api", None) },
            stored("k2", "a", "other", None),
        ]);
        assert_eq!(r.ids_of_tab(Scope::tab_n(5)).len(), 1);
        assert_eq!(r.of_tab(Scope::tab_n(1)).next().unwrap().name, "other");
    }

    #[test]
    fn a_terminal_keeps_where_it_started_as_the_folder_for_that_place_changes() {
        let mut r = Roster::default();
        r.add(id(1), &in_tab(1, "a", None), None);
        r.add(id(2), &in_tab(2, "a", None), None);
        r.add(id(3), &in_tab(1, "a", Some("p")), None);
        assert_eq!(r.starts_of_team("a"), vec![None, Some("p".to_string())]);
        r.take_changes();
        r.retarget("a", None, None, Some(Path::new("/work")));
        assert_eq!(r.get(id(1)).unwrap().cwd, Some("/work".into()));
        assert_eq!(r.get(id(2)).unwrap().cwd, Some("/work".into()), "whichever Tab it is in");
        assert_eq!(r.get(id(3)).unwrap().cwd, None, "another place is untouched");
    }

    #[test]
    fn reordering_within_a_tab_clamps_and_leaves_other_tabs_alone() {
        let mut r = Roster::default();
        let a = Scope::team("a");
        r.add(id(1), &a, None);
        r.add(id(2), &Scope::new(Scope::tab_n(2), "a", None), None);
        r.add(id(3), &a, None);
        r.add(id(4), &a, None);
        let tab = a.tab;
        let keys = |r: &Roster| r.of_tab(tab).map(|x| x.id.0).collect::<Vec<_>>();
        assert!(r.move_to_index(id(4), 0));
        assert_eq!(keys(&r), vec![4, 1, 3]);
        assert!(r.move_to_index(id(4), 99));
        assert_eq!(keys(&r), vec![1, 3, 4]);
        assert!(!r.move_to_index(id(4), 99), "already last");
        assert!(!r.move_to_index(id(9), 0), "unknown");
        assert_eq!(r.of_tab(Scope::tab_n(2)).count(), 1);
    }

    #[test]
    fn host_order_puts_unlisted_records_last_and_reports_nothing() {
        let mut r = Roster::default();
        let a = Scope::team("a");
        for n in 1..=3 {
            r.add(id(n), &a, None);
        }
        r.take_changes();
        let k = |n| r.key_of(id(n)).unwrap();
        let order = vec![k(3), k(1)];
        assert!(r.set_tab_order(a.tab, &order));
        assert_eq!(r.of_tab(a.tab).map(|x| x.id.0).collect::<Vec<_>>(), vec![3, 1, 2]);
        assert!(!r.set_tab_order(a.tab, &order));
        assert!(r.take_changes().is_empty());
    }

    #[test]
    fn a_host_move_changes_the_tab_without_a_change() {
        let mut r = Roster::default();
        r.add(id(1), &Scope::team("a"), None);
        r.take_changes();
        let key = r.key_of(id(1)).unwrap();
        assert!(r.retab_from_host(&key, Scope::tab_n(2)));
        assert!(!r.retab_from_host(&key, Scope::tab_n(2)));
        assert!(r.take_changes().is_empty());
    }

    #[test]
    fn reassigning_keeps_the_record_and_reports_the_new_tab() {
        let mut r = Roster::default();
        r.add(id(1), &in_tab(1, "a", None), Some("/w".into()));
        r.take_changes();
        assert!(r.reassign(id(1), Scope::tab_n(2)));
        assert!(!r.reassign(id(1), Scope::tab_n(2)), "already there");
        assert!(!r.reassign(id(9), Scope::tab_n(2)), "unknown");
        let rec = r.get(id(1)).unwrap();
        assert_eq!((rec.tab, rec.cwd.clone(), rec.shell), (Scope::tab_n(2), Some("/w".into()), true));
        let key = rec.key.clone();
        assert_eq!(r.take_changes(), vec![Change::Retabbed { key, tab_id: Scope::tab_n(2) }]);
    }

    #[test]
    fn restored_records_are_listed_by_name_with_no_shell_and_nothing_to_store() {
        let mut r = Roster::default();
        r.restore(vec![
            stored("k1", "a", "claude", Some("/work")),
            stored("k2", "a", "Terminal 2", None),
            stored("k3", "b", "Terminal 1", None),
        ]);
        let names: Vec<_> = r.of_team("a").map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["claude", "Terminal 2"]);
        assert!(r.of_team("a").all(|x| !x.shell));
        assert!(r.take_changes().is_empty());
        let ids = r.ids_of_team("a");
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn a_restored_record_waits_to_start_until_given_a_shell_and_keeps_its_key() {
        let mut r = Roster::default();
        r.restore(vec![stored("k1", "a", "claude", Some("/work"))]);
        let placeholder = r.ids_of_team("a")[0];
        let rec = r.unstarted(placeholder).unwrap();
        assert_eq!(rec.cwd, Some("/work".into()));
        r.replace_id(placeholder, id(7));
        assert!(r.unstarted(id(7)).is_none());
        assert_eq!(r.get(id(7)).unwrap().key, "k1");
        assert!(r.take_changes().is_empty());
    }

    #[test]
    fn a_new_terminal_after_a_restore_takes_the_lowest_free_name_and_never_a_restored_id() {
        let mut r = Roster::default();
        r.restore(vec![stored("k1", "a", "Terminal 1", None)]);
        let placeholder = r.ids_of_team("a")[0];
        assert_eq!(r.add(id(1), &Scope::team("a"), None), "Terminal 2");
        assert_ne!(placeholder, id(1));
    }

    #[test]
    fn closing_a_restored_record_removes_its_stored_record() {
        let mut r = Roster::default();
        r.restore(vec![stored("k1", "a", "Terminal 1", None)]);
        r.remove(r.ids_of_team("a")[0]);
        assert_eq!(r.take_changes(), vec![Change::Removed { key: "k1".into() }]);
    }
}
