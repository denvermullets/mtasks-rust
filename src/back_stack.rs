//! A back stack per Tab (JRST-894): the places a Tab has been, so ⌘← can
//! walk back through them like a browser. Pure: no Iced types and no
//! database. `App::update` records a move; `App::navigate_back` pops and
//! reopens.
//!
//! This is a different thing from the header's Back crumb on an open issue
//! (`tab_state::back_target`), which stays one level: up to the page the
//! issue was opened from.

use std::collections::HashMap;

use crate::app::View;
use crate::tab_state::DetailFrom;
use crate::tabs::TabId;

/// The most places one Tab remembers; the oldest fall off.
pub const MAX_DEPTH: usize = 50;

/// One place a Tab was on: enough to open it again.
#[derive(Debug, Clone, PartialEq)]
pub struct Location {
    pub view: View,
    /// The selected team (the issue's or project's team on a detail page).
    pub team: Option<String>,
    /// The Saved view open on the board, by id.
    pub saved_view: Option<String>,
    /// Where an open issue came from, so its own Back crumb still works.
    pub from: DetailFrom,
}

impl Location {
    /// Whether two locations are the same place to the user. A map's tab,
    /// depth or filter is a setting on the page, not a move; a cross-team
    /// page doesn't depend on the selected team; a Saved view only counts
    /// on the board.
    pub fn same_place(&self, other: &Location) -> bool {
        if place(&self.view) != place(&other.view) {
            return false;
        }
        if matches!(self.view, View::Board) && self.saved_view != other.saved_view {
            return false;
        }
        cross_team(&self.view) || self.team == other.team
    }
}

/// The part of a view that makes it a different place.
#[derive(PartialEq)]
enum Place<'a> {
    View(&'a View),
    IssueMap(&'a str),
    ProjectMap(&'a str),
}

fn place(view: &View) -> Place<'_> {
    match view {
        View::DependencyMap { issue_id, .. } => Place::IssueMap(issue_id),
        View::ProjectDependencyMap { project_id, .. } => Place::ProjectMap(project_id),
        other => Place::View(other),
    }
}

fn cross_team(view: &View) -> bool {
    matches!(view, View::MyIssues | View::Inbox | View::Dashboard(_))
}

/// Every open Tab's back stack, most recent last.
#[derive(Debug, Default)]
pub struct BackStack {
    stacks: HashMap<TabId, Vec<Location>>,
}

impl BackStack {
    /// `tab` went from `before` to `after`: remember `before`, unless it is
    /// the same place (or already the top of the stack).
    pub fn record(&mut self, tab: TabId, before: Location, after: &Location) {
        if before.same_place(after) {
            return;
        }
        let stack = self.stacks.entry(tab).or_default();
        if stack.last().is_some_and(|top| top.same_place(&before)) {
            return;
        }
        stack.push(before);
        if stack.len() > MAX_DEPTH {
            stack.remove(0);
        }
    }

    /// The last place `tab` was on that isn't `here`, taken off the stack.
    pub fn pop(&mut self, tab: TabId, here: &Location) -> Option<Location> {
        let stack = self.stacks.get_mut(&tab)?;
        while let Some(loc) = stack.pop() {
            if !loc.same_place(here) {
                return Some(loc);
            }
        }
        None
    }

    /// Whether `tab` has anywhere to go back to.
    #[cfg(test)]
    pub fn can_go_back(&self, tab: TabId) -> bool {
        self.stacks.get(&tab).is_some_and(|s| !s.is_empty())
    }

    /// Drop the stacks of Tabs that are no longer open.
    pub fn retain(&mut self, open: impl Fn(TabId) -> bool) {
        self.stacks.retain(|id, _| open(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::DependencyMapTab;

    fn tab() -> TabId {
        TabId::new()
    }

    fn at(view: View, team: &str) -> Location {
        Location { view, team: Some(team.into()), saved_view: None, from: DetailFrom::default() }
    }

    fn issue(id: &str) -> Location {
        at(View::IssueDetail(id.into()), "a")
    }

    #[test]
    fn walks_back_through_every_place_in_order() {
        let (mut h, t) = (BackStack::default(), tab());
        let board = at(View::Board, "a");
        let project = at(View::ProjectDetail("p".into()), "a");
        h.record(t, board.clone(), &project);
        h.record(t, project.clone(), &issue("1"));
        h.record(t, issue("1"), &issue("2"));
        assert_eq!(h.pop(t, &issue("2")), Some(issue("1")));
        assert_eq!(h.pop(t, &issue("1")), Some(project.clone()));
        assert_eq!(h.pop(t, &project), Some(board));
        assert_eq!(h.pop(t, &at(View::Board, "a")), None);
    }

    #[test]
    fn staying_in_place_records_nothing() {
        let (mut h, t) = (BackStack::default(), tab());
        h.record(t, issue("1"), &issue("1"));
        assert!(!h.can_go_back(t));
    }

    #[test]
    fn map_settings_are_not_moves() {
        let (mut h, t) = (BackStack::default(), tab());
        let map = |tab, depth| {
            at(View::DependencyMap { issue_id: "1".into(), tab, depth }, "a")
        };
        h.record(t, map(DependencyMapTab::Dependencies, 3), &map(DependencyMapTab::Hierarchy, 5));
        assert!(!h.can_go_back(t));
        let pmap = |active_only| at(View::ProjectDependencyMap { project_id: "p".into(), active_only }, "a");
        h.record(t, pmap(true), &pmap(false));
        assert!(!h.can_go_back(t));
    }

    #[test]
    fn the_same_page_on_another_team_is_a_move() {
        let (mut h, t) = (BackStack::default(), tab());
        h.record(t, at(View::Board, "a"), &at(View::Board, "b"));
        assert_eq!(h.pop(t, &at(View::Board, "b")), Some(at(View::Board, "a")));
    }

    #[test]
    fn cross_team_pages_ignore_the_selected_team() {
        let (mut h, t) = (BackStack::default(), tab());
        h.record(t, at(View::MyIssues, "a"), &at(View::MyIssues, "b"));
        assert!(!h.can_go_back(t));
    }

    #[test]
    fn opening_a_saved_view_is_a_move() {
        let (mut h, t) = (BackStack::default(), tab());
        let board = at(View::Board, "a");
        let saved = Location { saved_view: Some("v".into()), ..board.clone() };
        h.record(t, board.clone(), &saved);
        assert_eq!(h.pop(t, &saved), Some(board));
    }

    #[test]
    fn going_back_skips_entries_for_where_you_already_are() {
        let (mut h, t) = (BackStack::default(), tab());
        h.record(t, issue("1"), &issue("2"));
        h.record(t, issue("2"), &issue("1"));
        // Stack: [1, 2]. On 1, Back goes to 2, then skips the 1 left below it.
        assert_eq!(h.pop(t, &issue("1")), Some(issue("2")));
        assert_eq!(h.pop(t, &issue("2")), Some(issue("1")));
        assert!(!h.can_go_back(t));
    }

    #[test]
    fn a_repeated_top_is_not_stacked_twice() {
        let (mut h, t) = (BackStack::default(), tab());
        h.record(t, issue("1"), &issue("2"));
        h.record(t, issue("1"), &issue("3"));
        assert_eq!(h.pop(t, &issue("3")), Some(issue("1")));
        assert!(!h.can_go_back(t));
    }

    #[test]
    fn each_tab_has_its_own_stack() {
        let (mut h, a, b) = (BackStack::default(), tab(), tab());
        h.record(a, issue("1"), &issue("2"));
        assert!(h.can_go_back(a));
        assert!(!h.can_go_back(b));
        assert_eq!(h.pop(b, &issue("2")), None);
    }

    #[test]
    fn the_stack_is_capped() {
        let (mut h, t) = (BackStack::default(), tab());
        for n in 0..MAX_DEPTH + 10 {
            h.record(t, issue(&n.to_string()), &issue(&(n + 1).to_string()));
        }
        let mut here = issue(&(MAX_DEPTH + 10).to_string());
        let mut count = 0;
        while let Some(loc) = h.pop(t, &here) {
            here = loc;
            count += 1;
        }
        assert_eq!(count, MAX_DEPTH);
        assert_eq!(here, issue("10"));
    }

    #[test]
    fn closed_tabs_are_forgotten() {
        let (mut h, a, b) = (BackStack::default(), tab(), tab());
        h.record(a, issue("1"), &issue("2"));
        h.record(b, issue("1"), &issue("2"));
        h.retain(|id| id == a);
        assert!(h.can_go_back(a));
        assert!(!h.can_go_back(b));
    }
}
