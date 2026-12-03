//! The rules for the set of open Tabs: identity, open or focus, close and
//! neighbour choice, and the Home page fallback when the last Tab closes.
//! Pure: no Iced types, no database. Callers pass in the facts a rule needs
//! (the Home page's key). See ADR 0001 for how `App` parks the state of the
//! Tabs that aren't active, and ADR 0004 for why a Tab has its own id.

/// A Tab's identity (ADR 0004). Stable for the life of the Tab: it survives
/// relaunch, reopening a closed Tab, and the Tab moving to another page.
/// Parked state, panel state and stored rows are all looked up by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(uuid::Uuid);

impl TabId {
    /// A fresh id, for a Tab that is being opened.
    pub fn new() -> Self {
        TabId(uuid::Uuid::new_v4())
    }

    /// Read a stored id back; `None` if the text isn't one.
    pub fn parse(text: &str) -> Option<Self> {
        uuid::Uuid::parse_str(text).ok().map(TabId)
    }
}

impl Default for TabId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.as_hyphenated())
    }
}

/// An open Tab: its stable id and the page it is on. The page is data and can
/// change (`TabSet::set_key`); the id never does. Any number of Tabs can be
/// on the same page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    pub key: TabKey,
}

/// What a Tab is on: a team, a project, or a cross-team page. It is the Tab's
/// current page, not its identity (that is `TabId`), so several Tabs can be
/// on the same one. Team and project ids are local ids.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TabKey {
    Team(String),
    Project(String),
    MyIssues,
    Inbox,
    /// A Dashboard, by local id.
    Dashboard(String),
}

impl TabKey {
    /// A cross-team page (My Issues, Inbox, a Dashboard). Issues opened from
    /// one stay in that Tab; a team or project Tab only shows its own team.
    pub fn is_cross_team(&self) -> bool {
        matches!(self, TabKey::MyIssues | TabKey::Inbox | TabKey::Dashboard(_))
    }
}

/// Where an issue opens from the active Tab. `tab_team` is the team a team or
/// project Tab shows. `None` means the issue opens in the active Tab: it is
/// from the Tab's own team, or the Tab is cross-team (My Issues, Inbox, a
/// Dashboard) and loads the issue's team for the detail. `Some` is the team
/// Tab to focus or open, so team and project Tabs only ever show their own team.
pub fn issue_open_target(
    active: &TabKey,
    tab_team: Option<&str>,
    issue_team: &str,
) -> Option<TabKey> {
    match active {
        TabKey::Team(_) | TabKey::Project(_) => match tab_team {
            Some(team) if team != issue_team => Some(TabKey::Team(issue_team.to_string())),
            _ => None,
        },
        TabKey::MyIssues | TabKey::Inbox | TabKey::Dashboard(_) => None,
    }
}

/// The page a relaunched Tab returns to. Only a team-level page or the Tab's
/// open Saved view comes back; anything else is the Tab's root. Scroll
/// position, View search, Modified view changes, comment drafts, focus and
/// selection are never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    /// The Tab's root: a team's Board, a project, or a cross-team page.
    Root,
    Board,
    Projects,
    Roadmap,
    Recurring,
    /// A Saved view, by local id.
    SavedView(String),
    /// A project's page, by local id: a Tab that went to a project (ADR 0004).
    Project(String),
}

impl Page {
    /// The stored text; `None` for the root.
    pub fn encode(&self) -> Option<String> {
        match self {
            Page::Root => None,
            Page::Board => Some("board".into()),
            Page::Projects => Some("projects".into()),
            Page::Roadmap => Some("roadmap".into()),
            Page::Recurring => Some("recurring".into()),
            Page::SavedView(id) => Some(format!("view:{id}")),
            Page::Project(id) => Some(format!("project:{id}")),
        }
    }

    /// Read stored text back; anything unknown is the root.
    pub fn decode(text: Option<&str>) -> Page {
        match text {
            Some("board") => Page::Board,
            Some("projects") => Page::Projects,
            Some("roadmap") => Page::Roadmap,
            Some("recurring") => Page::Recurring,
            Some(t) => {
                let id_after = |prefix: &str| t.strip_prefix(prefix).filter(|id| !id.is_empty());
                if let Some(id) = id_after("project:") {
                    Page::Project(id.to_string())
                } else {
                    id_after("view:").map_or(Page::Root, |id| Page::SavedView(id.to_string()))
                }
            }
            None => Page::Root,
        }
    }
}

/// The open Tabs in display order, and which one is active. There is always
/// at least one Tab and the active index always points at one. Tabs are
/// identified by `TabId`; several can be on the same page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSet {
    tabs: Vec<Tab>,
    active: usize,
    /// Team ids in the order their Tabs were last active, most recent last.
    /// May name teams whose Tab has since closed; readers skip those.
    recent_teams: Vec<String>,
}

impl TabSet {
    /// A set with one Tab, which is active.
    pub fn new(first: TabKey) -> Self {
        let mut set = Self {
            tabs: vec![Tab { id: TabId::new(), key: first }],
            active: 0,
            recent_teams: Vec::new(),
        };
        set.note_active();
        set
    }

    /// Record the active Tab as the most recently active team Tab, if it is one.
    fn note_active(&mut self) {
        if let TabKey::Team(id) = &self.tabs[self.active].key {
            let id = id.clone();
            self.recent_teams.retain(|t| *t != id);
            self.recent_teams.push(id);
        }
    }

    /// The team whose Tab was most recently active among the open Tabs.
    pub fn recent_team(&self) -> Option<&str> {
        self.recent_teams
            .iter()
            .rev()
            .find(|id| self.tabs.iter().any(|t| matches!(&t.key, TabKey::Team(k) if k == *id)))
            .map(String::as_str)
    }

    /// The team a new issue defaults to from a cross-team Tab: the most
    /// recently active team Tab's team, else `first_team` (the first team).
    pub fn new_issue_team<'a>(&'a self, first_team: Option<&'a str>) -> Option<&'a str> {
        self.recent_team().or(first_team)
    }

    /// Rebuild a set from stored Tabs. Tabs on the same page are all kept;
    /// only a repeated id is dropped (first wins). An empty list becomes the
    /// Home page's Tab, and an out-of-range or dropped active index is clamped
    /// to a valid Tab. `active` is an index into `tabs` as given.
    pub fn from_tabs(tabs: Vec<Tab>, active: usize, home: &TabKey) -> Self {
        let active_id = tabs.get(active).map(|t| t.id);
        let mut kept: Vec<Tab> = Vec::with_capacity(tabs.len());
        for tab in tabs {
            if !kept.iter().any(|t| t.id == tab.id) {
                kept.push(tab);
            }
        }
        if kept.is_empty() {
            return Self::new(home.clone());
        }
        let active = active_id
            .and_then(|id| kept.iter().position(|t| t.id == id))
            .unwrap_or(0);
        // Without history, the first team Tab stands in for the last active one.
        let first_team = kept.iter().find_map(|t| match &t.key {
            TabKey::Team(id) => Some(id.clone()),
            _ => None,
        });
        let mut set = Self { tabs: kept, active, recent_teams: first_team.into_iter().collect() };
        set.note_active();
        set
    }

    /// Like `from_tabs`, giving each key a fresh id.
    #[allow(dead_code)] // the Tab API JRST-560 and JRST-561 build on
    pub fn from_keys(keys: Vec<TabKey>, active: usize, home: &TabKey) -> Self {
        let tabs = keys.into_iter().map(|key| Tab { id: TabId::new(), key }).collect();
        Self::from_tabs(tabs, active, home)
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// Every Tab's page, in bar order.
    #[allow(dead_code)] // the Tab API JRST-560 and JRST-561 build on
    pub fn keys(&self) -> Vec<TabKey> {
        self.tabs.iter().map(|t| t.key.clone()).collect()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn active_id(&self) -> TabId {
        self.tabs[self.active].id
    }

    /// The active Tab's page.
    pub fn active_key(&self) -> &TabKey {
        &self.tabs[self.active].key
    }

    /// The Tab with this id, if it is open.
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    /// Where the Tab with this id sits in the bar.
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// The page the Tab with this id is on.
    #[allow(dead_code)] // JRST-563 and later
    pub fn key_of(&self, id: TabId) -> Option<&TabKey> {
        self.get(id).map(|t| &t.key)
    }

    /// The first Tab on `key`, if any. With duplicates allowed there can be
    /// several; this is the one `open` would focus.
    #[allow(dead_code)] // the Tab API JRST-560 and JRST-561 build on
    pub fn find(&self, key: &TabKey) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.key == *key)
    }

    /// Point the Tab with this id at another page. The id, position and
    /// everything stored under the id stay. Returns whether the page changed.
    #[allow(dead_code)] // the Tab API JRST-560 and JRST-561 build on
    pub fn set_key(&mut self, id: TabId, key: TabKey) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        if self.tabs[index].key == key {
            return false;
        }
        self.tabs[index].key = key;
        if index == self.active {
            self.note_active();
        }
        true
    }

    /// Focus the Tab at `index`. Out of range does nothing; returns whether
    /// the active Tab changed.
    pub fn focus(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() || index == self.active {
            return false;
        }
        self.active = index;
        self.note_active();
        true
    }

    /// Focus the Tab with this id. An id that isn't open does nothing;
    /// returns whether the active Tab changed.
    #[allow(dead_code)] // the Tab API JRST-560 and JRST-561 build on
    pub fn focus_id(&mut self, id: TabId) -> bool {
        self.index_of(id).is_some_and(|i| self.focus(i))
    }

    /// The position `delta` Tabs from the active one, wrapping at either end
    /// (Cmd+Option+Left/Right).
    pub fn offset_index(&self, delta: isize) -> usize {
        let len = self.tabs.len() as isize;
        (self.active as isize + delta).rem_euclid(len) as usize
    }

    /// Move the Tab at `from` to position `to`, shifting the Tabs between.
    /// The active Tab stays the same Tab, wherever it ends up. Out of range
    /// or `from == to` does nothing; returns whether the order changed.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if self.active == from {
            to
        } else if from < self.active && self.active <= to {
            self.active - 1
        } else if to <= self.active && self.active < from {
            self.active + 1
        } else {
            self.active
        };
        true
    }

    /// Open `key`, or focus the first Tab already on it. A new Tab goes at the
    /// end and becomes active. Returns the index of the focused Tab. This is
    /// how navigation opens Tabs until it stays in the active Tab (JRST-560);
    /// use `open_new` to get a Tab regardless of what is open.
    pub fn open(&mut self, key: TabKey) -> usize {
        match self.tabs.iter().position(|t| t.key == key) {
            Some(index) => self.active = index,
            None => {
                self.tabs.push(Tab { id: TabId::new(), key });
                self.active = self.tabs.len() - 1;
            }
        }
        self.note_active();
        self.active
    }

    /// Open a new Tab on `key` at the end and focus it, even if other Tabs
    /// are already on that page. Returns the new Tab's id.
    #[allow(dead_code)] // the Tab API JRST-560 and JRST-561 build on
    pub fn open_new(&mut self, key: TabKey) -> TabId {
        let tab = Tab { id: TabId::new(), key };
        let id = tab.id;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.note_active();
        id
    }

    /// Open a new Tab on `key` right after the active Tab and focus it, even if
    /// other Tabs are already on that page (Cmd+T). Returns the new Tab's id.
    pub fn open_new_after_active(&mut self, key: TabKey) -> TabId {
        let tab = Tab { id: TabId::new(), key };
        let id = tab.id;
        let at = self.active + 1;
        self.tabs.insert(at, tab);
        self.active = at;
        self.note_active();
        id
    }

    /// Bring back a closed Tab, with its id, at `index` (clamped to the end)
    /// and focus it. A Tab with that id already open is only focused. Returns
    /// the index of the focused Tab.
    pub fn reopen(&mut self, tab: Tab, index: usize) -> usize {
        match self.index_of(tab.id) {
            Some(i) => self.active = i,
            None => {
                let at = index.min(self.tabs.len());
                self.tabs.insert(at, tab);
                self.active = at;
            }
        }
        self.note_active();
        self.active
    }

    /// Close the Tab at `index`. Out of range does nothing. Closing the active
    /// Tab focuses its right neighbour, or the left one if it was last;
    /// closing another Tab keeps the active Tab focused. Closing the only Tab
    /// leaves a single new Tab (a fresh id) on `home`. Returns whether the
    /// active Tab is now a different one from before (so the caller must stash
    /// and restore).
    pub fn close(&mut self, index: usize, home: &TabKey) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        if self.tabs.len() == 1 {
            self.tabs[0] = Tab { id: TabId::new(), key: home.clone() };
            self.note_active();
            return true;
        }
        self.tabs.remove(index);
        if index == self.active {
            self.active = index.min(self.tabs.len() - 1);
            self.note_active();
            true
        } else {
            if index < self.active {
                self.active -= 1;
            }
            false
        }
    }

    /// The set a launch starts with. `stored` is what the last run left
    /// (`None` on a first run); Tabs whose subject is gone (`exists` false)
    /// don't come back. `home` is the Home page's Tab when it resolves: it is
    /// focused, opened if absent. With no resolvable Home page the stored
    /// set's last active Tab stays focused. `fallback` stands in when nothing
    /// is left to show, and for `home` on a first run.
    pub fn for_launch(
        stored: Option<TabSet>,
        home: Option<TabKey>,
        fallback: &TabKey,
        exists: impl Fn(&TabKey) -> bool,
    ) -> Self {
        let landing = home.clone().unwrap_or_else(|| fallback.clone());
        let mut set = stored.unwrap_or_else(|| Self::new(landing.clone()));
        set.prune(exists, &landing);
        if let Some(home) = home {
            set.open(home);
        }
        set
    }

    /// Send every Tab on a team that a pull removed to the Home page (ADR
    /// 0004): the Tab stays open with its id, position and Terminals, only its
    /// page changes. `exists` is as for `prune`. Returns the Tabs moved, in
    /// bar order. Run before `prune`, which closes what is left.
    pub fn send_removed_teams_home(&mut self, exists: impl Fn(&TabKey) -> bool, home: &TabKey) -> Vec<TabId> {
        let gone: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| matches!(t.key, TabKey::Team(_)) && !exists(&t.key))
            .map(|t| t.id)
            .collect();
        for id in &gone {
            self.set_key(*id, home.clone());
        }
        gone
    }

    /// Close every Tab whose subject a pull removed. `exists` says whether a
    /// Tab's team, project or Dashboard is still in the local mirror: an
    /// archived team still exists, so it keeps its Tab. Closing follows
    /// `close`: a neighbour takes over from the active Tab, and the Home
    /// page's Tab replaces the last one.
    pub fn prune(&mut self, exists: impl Fn(&TabKey) -> bool, home: &TabKey) -> Pruned {
        let before = self.active_id();
        let gone: Vec<Tab> = self
            .tabs
            .iter()
            .filter(|t| !exists(&t.key))
            .cloned()
            .collect();
        for tab in &gone {
            if let Some(index) = self.index_of(tab.id) {
                self.close(index, home);
            }
        }
        Pruned { active_changed: !gone.is_empty() && self.active_id() != before, closed: gone }
    }
}

/// What `TabSet::prune` closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pruned {
    /// The Tabs that closed, in bar order.
    pub closed: Vec<Tab>,
    /// The active Tab is now a different one: the caller restores it.
    pub active_changed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(id: &str) -> TabKey {
        TabKey::Team(id.into())
    }

    fn home() -> TabKey {
        team("home")
    }

    #[test]
    fn offset_index_wraps_around_the_bar() {
        let mut set = TabSet::new(team("a"));
        set.open(team("b"));
        set.open(team("c"));
        set.focus(0);
        assert_eq!(set.offset_index(1), 1);
        assert_eq!(set.offset_index(-1), 2);
        set.focus(2);
        assert_eq!(set.offset_index(1), 0);
        let single = TabSet::new(team("a"));
        assert_eq!(single.offset_index(1), 0);
        assert_eq!(single.offset_index(-1), 0);
    }

    #[test]
    fn reopen_puts_a_closed_tab_back_where_it_was_and_focuses_it() {
        let mut set = TabSet::new(team("a"));
        set.open(team("b"));
        set.open(team("c"));
        let closed = set.tabs()[1].clone();
        set.close(1, &home());
        assert_eq!(set.reopen(closed.clone(), 1), 1);
        assert_eq!(set.keys(), &[team("a"), team("b"), team("c")]);
        assert_eq!(set.active_key(), &team("b"));
        // The Tab comes back with the id it had.
        assert_eq!(set.active_id(), closed.id);
        // Past the end goes last; an open Tab is only focused.
        let d = Tab { id: TabId::new(), key: team("d") };
        assert_eq!(set.reopen(d, 9), 3);
        let a = set.tabs()[0].clone();
        assert_eq!(set.reopen(a, 2), 0);
        assert_eq!(set.keys().len(), 4);
    }

    #[test]
    fn two_tabs_can_be_on_the_same_page_with_different_ids() {
        for key in [team("a"), project("p"), TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            let mut tabs = TabSet::new(key.clone());
            let first = tabs.active_id();
            let second = tabs.open_new(key.clone());
            assert_ne!(first, second);
            assert_eq!(tabs.keys(), [key.clone(), key.clone()]);
            assert_eq!(tabs.active_id(), second);
            // Focusing by id picks the exact Tab, not the first on the page.
            assert!(tabs.focus_id(first));
            assert_eq!(tabs.active_id(), first);
            assert_eq!(tabs.index_of(second), Some(1));
        }
    }

    #[test]
    fn open_still_focuses_the_first_tab_on_a_page() {
        let mut tabs = TabSet::new(team("a"));
        let second = tabs.open_new(team("a"));
        tabs.open_new(team("b"));
        assert_eq!(tabs.open(team("a")), 0);
        assert_ne!(tabs.active_id(), second);
        assert_eq!(tabs.keys().len(), 3);
    }

    #[test]
    fn closing_one_of_two_tabs_on_the_same_page_leaves_the_other() {
        let mut tabs = TabSet::new(team("a"));
        let second = tabs.open_new(team("a"));
        let first = tabs.tabs()[0].id;
        tabs.close(1, &home());
        assert_eq!(tabs.keys(), [team("a")]);
        assert_eq!(tabs.active_id(), first);
        assert!(tabs.get(second).is_none());
    }

    #[test]
    fn a_tab_keeps_its_id_when_its_page_changes() {
        let mut tabs = TabSet::new(team("a"));
        let id = tabs.active_id();
        assert!(tabs.set_key(id, project("p")));
        assert!(!tabs.set_key(id, project("p")));
        assert_eq!(tabs.active_id(), id);
        assert_eq!(tabs.key_of(id), Some(&project("p")));
        assert!(!tabs.set_key(TabId::new(), team("z")));
    }

    #[test]
    fn closing_the_last_tab_gives_the_home_tab_a_new_id() {
        let mut tabs = TabSet::new(TabKey::Inbox);
        let old = tabs.active_id();
        tabs.close(0, &home());
        assert_ne!(tabs.active_id(), old);
        assert!(tabs.get(old).is_none());
    }

    #[test]
    fn tab_ids_round_trip_through_text() {
        let id = TabId::new();
        assert_eq!(TabId::parse(&id.to_string()), Some(id));
        assert_eq!(TabId::parse("not an id"), None);
    }

    #[test]
    fn pages_round_trip_including_a_project() {
        for page in [Page::Board, Page::Projects, Page::Roadmap, Page::Recurring, Page::SavedView("v".into()), Page::Project("p".into())] {
            assert_eq!(Page::decode(page.encode().as_deref()), page);
        }
        assert_eq!(Page::decode(Some("project:")), Page::Root);
    }

    #[test]
    fn an_issue_from_the_tabs_own_team_opens_in_the_tab() {
        let project = TabKey::Project("p".into());
        assert_eq!(issue_open_target(&team("a"), Some("a"), "a"), None);
        assert_eq!(issue_open_target(&project, Some("a"), "a"), None);
    }

    #[test]
    fn another_teams_issue_goes_to_that_teams_tab() {
        let project = TabKey::Project("p".into());
        assert_eq!(issue_open_target(&team("a"), Some("a"), "b"), Some(team("b")));
        assert_eq!(issue_open_target(&project, Some("a"), "b"), Some(team("b")));
    }

    #[test]
    fn an_issue_from_a_cross_team_tab_stays_in_it() {
        for key in [TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            assert_eq!(issue_open_target(&key, None, "b"), None);
            assert_eq!(issue_open_target(&key, Some("a"), "b"), None);
        }
    }

    fn set(keys: &[TabKey], active: usize) -> TabSet {
        TabSet::from_keys(keys.to_vec(), active, &home())
    }

    #[test]
    fn moving_a_tab_keeps_the_active_tab_the_same_tab() {
        let keys = [team("a"), team("b"), team("c"), team("d")];
        for active in 0..4 {
            for from in 0..4 {
                for to in 0..4 {
                    let mut tabs = set(&keys, active);
                    let before = tabs.active_key().clone();
                    let changed = tabs.move_tab(from, to);
                    assert_eq!(changed, from != to);
                    assert_eq!(tabs.active_key(), &before, "{active} {from}->{to}");
                    assert_eq!(tabs.keys().len(), 4);
                }
            }
        }
    }

    #[test]
    fn moving_a_tab_reorders_and_out_of_range_does_nothing() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 0);
        assert!(tabs.move_tab(0, 2));
        assert_eq!(tabs.keys(), [team("b"), team("c"), team("a")]);
        assert_eq!(tabs.active_index(), 2);
        assert!(!tabs.move_tab(5, 0));
        assert!(!tabs.move_tab(0, 3));
        assert_eq!(tabs.keys(), [team("b"), team("c"), team("a")]);
    }

    #[test]
    fn opening_a_new_tab_appends_and_focuses_it() {
        let mut tabs = TabSet::new(team("a"));
        assert_eq!(tabs.open(TabKey::Project("p".into())), 1);
        assert_eq!(tabs.keys(), [team("a"), TabKey::Project("p".into())]);
        assert_eq!(tabs.active_key(), &TabKey::Project("p".into()));
    }

    #[test]
    fn opening_an_open_team_project_or_page_focuses_it_instead_of_adding() {
        for key in [team("a"), TabKey::Project("p".into()), TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            let mut tabs = set(&[key.clone(), team("z")], 1);
            assert_eq!(tabs.open(key.clone()), 0);
            assert_eq!(tabs.keys().len(), 2);
            assert_eq!(tabs.active_key(), &key);
        }
    }

    #[test]
    fn same_id_of_a_different_kind_is_a_different_tab() {
        let mut tabs = TabSet::new(team("x"));
        tabs.open(TabKey::Project("x".into()));
        tabs.open(TabKey::Dashboard("x".into()));
        assert_eq!(tabs.keys().len(), 3);
    }

    #[test]
    fn closing_the_active_tab_focuses_the_right_neighbour() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 1);
        assert!(tabs.close(1, &home()));
        assert_eq!(tabs.keys(), [team("a"), team("c")]);
        assert_eq!(tabs.active_key(), &team("c"));
    }

    #[test]
    fn closing_the_active_last_tab_focuses_the_left_neighbour() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 2);
        assert!(tabs.close(2, &home()));
        assert_eq!(tabs.active_key(), &team("b"));
    }

    #[test]
    fn closing_a_tab_before_the_active_one_keeps_the_active_tab() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 2);
        assert!(!tabs.close(0, &home()));
        assert_eq!(tabs.keys(), [team("b"), team("c")]);
        assert_eq!(tabs.active_key(), &team("c"));
    }

    #[test]
    fn closing_a_tab_after_the_active_one_keeps_the_active_tab() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 0);
        assert!(!tabs.close(2, &home()));
        assert_eq!(tabs.active_key(), &team("a"));
    }

    #[test]
    fn closing_the_last_tab_leaves_a_home_page_tab() {
        let mut tabs = TabSet::new(TabKey::MyIssues);
        assert!(tabs.close(0, &home()));
        assert_eq!(tabs.keys(), [home()]);
        assert_eq!(tabs.active_key(), &home());
    }

    #[test]
    fn closing_out_of_range_changes_nothing() {
        let mut tabs = set(&[team("a"), team("b")], 1);
        assert!(!tabs.close(5, &home()));
        assert_eq!(tabs.keys().len(), 2);
        assert_eq!(tabs.active_index(), 1);
    }

    #[test]
    fn focus_reports_whether_the_active_tab_changed() {
        let mut tabs = set(&[team("a"), team("b")], 0);
        assert!(tabs.focus(1));
        assert!(!tabs.focus(1));
        assert!(!tabs.focus(9));
        assert_eq!(tabs.active_key(), &team("b"));
    }

    #[test]
    fn from_keys_keeps_duplicates_and_follows_the_active_tab() {
        let tabs = set(&[team("a"), team("b"), team("a"), team("c")], 3);
        assert_eq!(tabs.keys(), [team("a"), team("b"), team("a"), team("c")]);
        assert_eq!(tabs.active_key(), &team("c"));
        let ids: std::collections::HashSet<_> = tabs.tabs().iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn from_tabs_drops_only_a_repeated_id() {
        let a = Tab { id: TabId::new(), key: team("a") };
        let b = Tab { id: TabId::new(), key: team("a") };
        let tabs = TabSet::from_tabs(vec![a.clone(), b.clone(), a.clone()], 1, &home());
        assert_eq!(tabs.tabs(), [a, b.clone()]);
        assert_eq!(tabs.active_id(), b.id);
    }

    #[test]
    fn from_parts_falls_back_to_the_first_tab_or_home() {
        let tabs = set(&[team("a"), team("b")], 7);
        assert_eq!(tabs.active_index(), 0);
        let tabs = set(&[], 0);
        assert_eq!(tabs.keys(), [home()]);
    }

    fn project(id: &str) -> TabKey {
        TabKey::Project(id.into())
    }

    #[test]
    fn a_project_never_gets_two_tabs_and_two_projects_can_be_open() {
        let mut tabs = TabSet::new(team("a"));
        tabs.open(project("p"));
        tabs.open(project("q"));
        tabs.open(project("p"));
        assert_eq!(tabs.keys(), [team("a"), project("p"), project("q")]);
        assert_eq!(tabs.active_key(), &project("p"));
    }

    #[test]
    fn a_project_tab_and_its_teams_tab_coexist_and_focus_independently() {
        // The project's id never equals its team's key, whatever the ids are.
        let mut tabs = TabSet::new(team("same"));
        tabs.open(project("same"));
        assert_eq!(tabs.keys().len(), 2);
        assert!(tabs.focus(0));
        assert_eq!(tabs.active_key(), &team("same"));
        assert!(tabs.focus(1));
        assert_eq!(tabs.active_key(), &project("same"));
    }

    #[test]
    fn only_my_issues_inbox_and_dashboards_are_cross_team() {
        assert!(TabKey::MyIssues.is_cross_team());
        assert!(TabKey::Inbox.is_cross_team());
        assert!(TabKey::Dashboard("d".into()).is_cross_team());
        assert!(!team("a").is_cross_team());
        assert!(!project("p").is_cross_team());
    }

    #[test]
    fn two_dashboards_can_be_open_but_each_only_once() {
        let mut tabs = TabSet::new(TabKey::Dashboard("d1".into()));
        tabs.open(TabKey::Dashboard("d2".into()));
        tabs.open(TabKey::Dashboard("d1".into()));
        assert_eq!(tabs.keys().len(), 2);
    }

    #[test]
    fn new_issues_from_a_cross_team_tab_use_the_most_recent_team_tab() {
        let mut tabs = TabSet::new(team("a"));
        tabs.open(team("b"));
        tabs.open(TabKey::MyIssues);
        assert_eq!(tabs.new_issue_team(Some("first")), Some("b"));
        tabs.focus(0);
        tabs.open(TabKey::MyIssues);
        assert_eq!(tabs.new_issue_team(Some("first")), Some("a"));
    }

    #[test]
    fn project_tabs_do_not_count_as_the_recent_team_tab() {
        let mut tabs = TabSet::new(team("a"));
        tabs.open(project("p"));
        tabs.open(TabKey::Inbox);
        assert_eq!(tabs.new_issue_team(Some("first")), Some("a"));
    }

    #[test]
    fn open_new_after_active_inserts_next_to_the_active_tab_and_focuses_it() {
        let mut tabs = TabSet::from_keys(vec![team("a"), team("b"), team("c")], 0, &team("a"));
        let id = tabs.open_new_after_active(team("a"));
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.active_id(), id);
        assert_eq!(tabs.keys(), vec![team("a"), team("a"), team("b"), team("c")]);
    }

    #[test]
    fn with_no_team_tab_open_new_issues_use_the_first_team() {
        let mut tabs = TabSet::new(TabKey::MyIssues);
        assert_eq!(tabs.new_issue_team(Some("first")), Some("first"));
        assert_eq!(tabs.new_issue_team(None), None);
        tabs.open(team("a"));
        let a = tabs.keys().iter().position(|k| *k == team("a")).unwrap();
        tabs.close(a, &TabKey::MyIssues);
        assert_eq!(tabs.new_issue_team(Some("first")), Some("first"));
    }

    fn exists_except(gone: &[TabKey]) -> impl Fn(&TabKey) -> bool + '_ {
        move |k| !gone.contains(k)
    }

    #[test]
    fn a_removed_team_project_or_dashboard_closes_its_tab() {
        for gone in [team("b"), project("p"), TabKey::Dashboard("d".into())] {
            let mut tabs = set(&[team("a"), gone.clone(), team("c")], 0);
            let pruned = tabs.prune(exists_except(std::slice::from_ref(&gone)), &home());
            assert_eq!(tabs.keys(), [team("a"), team("c")]);
            assert_eq!(pruned.closed.iter().map(|t| t.key.clone()).collect::<Vec<_>>(), [gone]);
            assert!(!pruned.active_changed);
            assert_eq!(tabs.active_key(), &team("a"));
        }
    }

    #[test]
    fn a_removed_parked_tab_closes_while_the_active_one_stays() {
        let mut tabs = set(&[team("a"), project("p"), team("c")], 2);
        let pruned = tabs.prune(exists_except(&[project("p")]), &home());
        assert!(!pruned.active_changed);
        assert_eq!(tabs.active_key(), &team("c"));
    }

    #[test]
    fn removing_the_active_tab_focuses_a_neighbour_and_reports_the_change() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 1);
        let pruned = tabs.prune(exists_except(&[team("b")]), &home());
        assert!(pruned.active_changed);
        assert_eq!(tabs.active_key(), &team("c"));
        let mut tabs = set(&[team("a"), team("b")], 1);
        tabs.prune(exists_except(&[team("b")]), &home());
        assert_eq!(tabs.active_key(), &team("a"));
    }

    #[test]
    fn removing_a_tab_before_the_active_one_keeps_the_active_tab() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 2);
        let pruned = tabs.prune(exists_except(&[team("a")]), &home());
        assert!(!pruned.active_changed);
        assert_eq!(tabs.active_key(), &team("c"));
    }

    #[test]
    fn removing_every_tab_leaves_the_home_page() {
        let mut tabs = set(&[team("a"), project("p")], 0);
        let pruned = tabs.prune(exists_except(&[team("a"), project("p")]), &home());
        assert!(pruned.active_changed);
        assert_eq!(tabs.keys(), [home()]);
        assert_eq!(tabs.active_key(), &home());
    }

    #[test]
    fn an_archived_team_still_exists_so_it_keeps_its_tab() {
        // Archiving doesn't remove the row, so `exists` stays true.
        let mut tabs = set(&[team("a"), team("b")], 1);
        let pruned = tabs.prune(|_| true, &home());
        assert!(pruned.closed.is_empty());
        assert!(!pruned.active_changed);
        assert_eq!(tabs.keys().len(), 2);
    }

    #[test]
    fn a_removed_teams_tab_goes_home_keeping_its_id_place_and_focus() {
        let mut tabs = set(&[team("a"), team("b"), team("c")], 1);
        let ids: Vec<TabId> = tabs.tabs().iter().map(|t| t.id).collect();
        let moved = tabs.send_removed_teams_home(exists_except(&[team("b"), project("p")]), &home());
        assert_eq!(moved, [ids[1]]);
        assert_eq!(tabs.keys(), [team("a"), home(), team("c")]);
        assert_eq!(tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), ids);
        assert_eq!(tabs.active_id(), ids[1]);
    }

    #[test]
    fn only_team_tabs_go_home_when_their_team_is_removed() {
        let mut tabs = set(&[project("p"), TabKey::Dashboard("d".into())], 0);
        assert!(tabs.send_removed_teams_home(|_| false, &home()).is_empty());
        assert_eq!(tabs.keys().len(), 2);
    }

    #[test]
    fn a_stored_tab_of_a_removed_team_does_not_come_back_at_launch() {
        let stored = set(&[team("a"), team("gone")], 1);
        let launched = TabSet::for_launch(Some(stored), None, &home(), exists_except(&[team("gone")]));
        assert_eq!(launched.keys(), &[team("a")]);
    }

    #[test]
    fn my_issues_and_inbox_are_untouched_by_a_prune() {
        let mut tabs = set(&[TabKey::MyIssues, TabKey::Inbox, team("a")], 0);
        tabs.prune(exists_except(&[team("a")]), &home());
        assert_eq!(tabs.keys(), [TabKey::MyIssues, TabKey::Inbox]);
    }

    fn all(_: &TabKey) -> bool {
        true
    }

    #[test]
    fn launch_brings_back_the_stored_tabs_in_order() {
        let stored = set(&[team("a"), TabKey::MyIssues, project("p")], 1);
        let tabs = TabSet::for_launch(Some(stored.clone()), None, &home(), all);
        assert_eq!(tabs.keys(), stored.keys());
    }

    #[test]
    fn launch_focuses_the_home_page_tab() {
        let stored = set(&[team("a"), team("b")], 0);
        let tabs = TabSet::for_launch(Some(stored), Some(team("b")), &home(), all);
        assert_eq!(tabs.keys(), [team("a"), team("b")]);
        assert_eq!(tabs.active_key(), &team("b"));
    }

    #[test]
    fn launch_opens_the_home_page_tab_when_absent() {
        let stored = set(&[team("a")], 0);
        let dash = TabKey::Dashboard("d".into());
        let tabs = TabSet::for_launch(Some(stored), Some(dash.clone()), &home(), all);
        assert_eq!(tabs.keys(), [team("a"), dash.clone()]);
        assert_eq!(tabs.active_key(), &dash);
    }

    #[test]
    fn launch_with_an_unresolvable_home_page_keeps_the_last_active_tab() {
        let stored = set(&[team("a"), TabKey::Inbox, team("b")], 1);
        let tabs = TabSet::for_launch(Some(stored), None, &home(), all);
        assert_eq!(tabs.active_key(), &TabKey::Inbox);
    }

    #[test]
    fn launch_drops_tabs_removed_while_the_app_was_closed() {
        let stored = set(&[team("a"), project("p"), team("b")], 1);
        let tabs = TabSet::for_launch(Some(stored), None, &home(), exists_except(&[project("p")]));
        assert_eq!(tabs.keys(), [team("a"), team("b")]);
        assert_eq!(tabs.active_key(), &team("b"));
    }

    #[test]
    fn launch_with_everything_removed_shows_the_home_page_or_fallback() {
        let stored = set(&[team("a")], 0);
        let gone = [team("a")];
        let tabs = TabSet::for_launch(Some(stored.clone()), Some(team("h")), &home(), exists_except(&gone));
        assert_eq!(tabs.keys(), [team("h")]);
        let tabs = TabSet::for_launch(Some(stored), None, &team("fb"), exists_except(&gone));
        assert_eq!(tabs.keys(), [team("fb")]);
    }

    #[test]
    fn a_first_launch_opens_the_home_page_or_the_fallback() {
        let tabs = TabSet::for_launch(None, Some(TabKey::Dashboard("d".into())), &home(), all);
        assert_eq!(tabs.keys(), [TabKey::Dashboard("d".into())]);
        let tabs = TabSet::for_launch(None, None, &team("fb"), all);
        assert_eq!(tabs.keys(), [team("fb")]);
    }

    #[test]
    fn a_relaunched_set_falls_back_to_its_first_team_tab() {
        let tabs = set(&[TabKey::MyIssues, team("a"), team("b")], 0);
        assert_eq!(tabs.new_issue_team(Some("first")), Some("a"));
    }
}
