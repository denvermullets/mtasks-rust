//! Parked per-Tab state and the pure switching rules (ADR 0001). `App` keeps
//! the active Tab's state in its own fields; every other Tab's state sits here
//! until that Tab is focused again. No Iced types and no database.
//!
//! To add a per-Tab field: add it to [`ParkedTab`], then fill it in
//! `App::stash_active_tab` and apply it in `App::restore_tab`
//! (`src/app/tab_update.rs`). Those two functions are the only places.

use std::collections::{HashMap, HashSet};

use crate::app::View;
use crate::db::attachments::Attachment;
use crate::db::panel_states::StoredPanel;
use crate::saved_view::OpenView;
use crate::scroll::ScrollKey;
use crate::tabs::{Page, Tab, TabId, TabKey, TabSet};
use crate::terminal::Scope;

/// The comment or reply being typed on an issue or project detail, and its
/// staged files. Parked with the Tab; closing the Tab discards it, and it isn't
/// restored on relaunch (the spec's "comment draft" rule).
#[derive(Debug, Clone, PartialEq)]
pub struct CommentDraft {
    /// The detail page the draft belongs to.
    pub owner: View,
    pub comment: String,
    pub reply_to: Option<String>,
    pub reply: String,
    /// Ids the comment and the open reply will be inserted with; they own the
    /// staged files and pasted images.
    pub comment_id: String,
    pub reply_id: String,
    pub files: Vec<Attachment>,
    /// `[image N]` token maps of `comment` and `reply` (JRST-615); the texts
    /// are parked in token form.
    pub comment_tokens: crate::image_tokens::ImageTokens,
    pub reply_tokens: crate::image_tokens::ImageTokens,
}

impl CommentDraft {
    /// Whether there's anything worth parking.
    pub fn has_content(&self) -> bool {
        !self.comment.is_empty()
            || !self.reply.is_empty()
            || self.reply_to.is_some()
            || !self.files.is_empty()
    }

    /// The ids whose unsent staged files go when the draft is discarded.
    pub fn owner_ids(&self) -> [String; 2] {
        [self.comment_id.clone(), self.reply_id.clone()]
    }
}

/// The page an open issue was opened from, which Back returns to. One level
/// per Tab, no history: issue A to issue B keeps the page, not A. A team
/// Tab's issue has no origin (Back is the breadcrumb, as before).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DetailFrom {
    pub my_issues: bool,
    pub inbox: bool,
    /// The Dashboard's local id.
    pub dashboard: Option<String>,
    /// The team-level page (Board, Roadmap, a project, ...) a team Tab's issue
    /// was opened from. Never an issue page.
    pub page: Option<View>,
    /// The team `page` belongs to. Navigation stays in the Tab, so an issue
    /// from another team moves the Tab onto that team; Back goes home first.
    pub page_team: Option<String>,
}

/// Where Back from a dependency map goes when the map was opened from a
/// board card (JRST-452) rather than from an issue detail. It lasts for the
/// map session: refocusing the map onto another issue keeps it, and closing
/// the map (or opening a new one) ends it.
#[derive(Debug, Clone, PartialEq)]
pub struct MapReturn {
    /// The board view the map was opened from.
    pub back: View,
}

/// The per-view map state a Tab keeps while parked, so it can't leak into
/// another Tab: the return slot and the Hierarchy outline's collapse state.
/// `project_map` is rebuilt by every reload, so it isn't parked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MapState {
    pub map_return: Option<MapReturn>,
    pub flipped: HashSet<String>,
}

impl MapState {
    /// What survives restoring a Tab on `view`: nothing unless it is an issue
    /// dependency map (state parked for a view that no longer shows is stale).
    pub fn for_view(self, view: &View) -> Self {
        if matches!(view, View::DependencyMap { .. }) {
            self
        } else {
            Self::default()
        }
    }
}

/// Where Back from an open issue goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Back {
    MyIssues,
    Inbox,
    Dashboard(String),
    /// The page a team Tab's issue was opened from, and the team that page
    /// belongs to (`None` when it wasn't recorded: stay on the current team).
    Page(View, Option<String>),
}

/// The one level of Back for an open issue in the Tab `key`, or `None` when
/// the Tab has none to give (a team Tab that never recorded a page). It reads only the
/// origin, not which issue is open, so issue A to issue B then Back returns
/// to the page, not to A.
pub fn back_target(key: &TabKey, from: &DetailFrom) -> Option<Back> {
    if from.my_issues {
        Some(Back::MyIssues)
    } else if from.inbox {
        Some(Back::Inbox)
    } else if let Some(id) = &from.dashboard {
        Some(Back::Dashboard(id.clone()))
    } else if matches!(key, TabKey::Team(_)) {
        from.page
            .clone()
            .filter(|v| !matches!(v, View::IssueDetail(_)))
            .map(|view| Back::Page(view, from.page_team.clone()))
    } else {
        None
    }
}

/// Everything remembered about one parked Tab.
#[derive(Debug, Clone, PartialEq)]
pub struct ParkedTab {
    pub view: View,
    pub selected_team_id: Option<String>,
    pub comment_draft: Option<CommentDraft>,
    /// Last reported (offset, viewport) per scrollable, see `scroll_keys`.
    pub scroll_state: HashMap<ScrollKey, (f32, f32)>,
    /// View search text and the view it was typed in.
    pub search_query: String,
    pub search_view: View,
    pub focused_lane: usize,
    pub focused_issue: usize,
    pub collapsed_sections: HashSet<String>,
    /// The Saved view open in this Tab with any unsaved changes (a Modified
    /// view). Switching Tabs keeps it; leaving the view inside the Tab drops
    /// it as before.
    pub open_view: Option<OpenView>,
    /// Where Back from the open issue returns to.
    pub detail_from: DetailFrom,
    /// The Tab's Terminal panel, panes by Terminal record key: ids change when
    /// a Terminal restarts, keys don't. `None` for a cross-team Tab, which has
    /// no panel, and for one never shown (the default, hidden panel).
    pub panel: Option<StoredPanel>,
    /// Map return slot and outline collapse state (see [`MapState`]).
    pub map: MapState,
}

impl ParkedTab {
    /// Park `view` and the selected team. The caller maps the view through
    /// [`parked_view`] first. An open issue parks as itself and is rebuilt
    /// from the local database on return (its edits commit when leaving).
    pub fn new(view: View, selected_team_id: Option<String>) -> Self {
        Self {
            view,
            selected_team_id,
            comment_draft: None,
            scroll_state: HashMap::new(),
            search_query: String::new(),
            search_view: View::Board,
            focused_lane: 0,
            focused_issue: 0,
            collapsed_sections: HashSet::new(),
            open_view: None,
            detail_from: DetailFrom::default(),
            panel: None,
            map: MapState::default(),
        }
    }

    /// Park a comment draft with the Tab. Its detail page parks too (`live_view`
    /// is the view the draft was typed on), so the draft has somewhere to
    /// return to. An empty draft isn't parked.
    pub fn with_comment_draft(mut self, live_view: View, draft: Option<CommentDraft>) -> Self {
        if let Some(draft) = draft.filter(|d| d.has_content() && d.owner == live_view) {
            self.view = live_view;
            self.comment_draft = Some(draft);
        }
        self
    }
}

/// The panel Tab `tab` shows (ADR 0004): its own Terminals, on every page of
/// the Tab. `key` says where the Tab is now, which only decides what a new
/// Terminal started there gets (`Scope::team`, `Scope::project`). A Tab on a
/// cross-team page (My Issues, Inbox,
/// a Dashboard) has the same panel, with no team (`Scope::NO_TEAM`): its new
/// Terminals start in the home folder and are named "Terminal N".
pub fn panel_scope(tab: TabId, key: &TabKey) -> Option<Scope> {
    match key {
        TabKey::Team(id) => Some(Scope::new(tab, id.as_str(), None)),
        TabKey::MyIssues | TabKey::Inbox | TabKey::Dashboard(_) | TabKey::Settings | TabKey::Shortcuts => {
            Some(Scope::new(tab, Scope::NO_TEAM, None))
        }
        // The Session archive has no Terminal panel.
        TabKey::SessionArchive => None,
    }
}

/// The panel of every open team or project Tab, for storing. The active Tab's
/// is `live`; a parked Tab's is in `parked`; a Tab restored at launch and not
/// focused yet keeps the one it was stored with (`restored`). A cross-team Tab
/// has none.
pub fn panel_rows(
    set: &TabSet,
    live: &StoredPanel,
    parked: &Parked,
    restored: &HashMap<TabId, StoredPanel>,
) -> Vec<(Option<TabId>, StoredPanel)> {
    set.tabs()
        .iter()
        .enumerate()
        .filter_map(|(i, tab)| {
            let panel = if i == set.active_index() {
                Some(live.clone())
            } else {
                parked
                    .get(tab.id)
                    .and_then(|p| p.panel.clone())
                    .or_else(|| restored.get(&tab.id).cloned())
            };
            panel.map(|p| (Some(tab.id), p))
        })
        .collect()
}

/// The panels a launch gives back to its Tabs. `rows` is what was stored:
/// each Tab's own, and the one implicit panel saved before Tabs had their
/// own. A row for a Tab that isn't open is dropped. The implicit panel moves
/// onto `active` when that Tab has no panel of its own.
pub fn launch_panels(
    rows: Vec<(Option<TabId>, StoredPanel)>,
    open: &[Tab],
    active: &Tab,
) -> HashMap<TabId, StoredPanel> {
    let mut out = HashMap::new();
    let mut implicit = None;
    for (tab, panel) in rows {
        match tab {
            Some(id) if open.iter().any(|t| t.id == id) => {
                out.entry(id).or_insert(panel);
            }
            None => implicit = implicit.or(Some(panel)),
            Some(_) => {}
        }
    }
    if let Some(panel) = implicit {
        if open.iter().any(|t| t.id == active.id) {
            out.entry(active.id).or_insert(panel);
        }
    }
    out
}

/// The `scroll_state` keys of the scrollables `view` shows. Widgets keep
/// their scroll offset across Tabs when the tree shape matches, so a switch
/// must scroll every one of them explicitly, to the parked offset or to 0.
/// `list_mode` is the board's List/Board display; `lanes` the column count.
pub fn scroll_keys(view: &View, list_mode: bool, lanes: usize) -> Vec<ScrollKey> {
    match view {
        View::Board | View::MyIssues if list_mode => vec![ScrollKey::IssueList],
        View::Board | View::MyIssues => std::iter::once(ScrollKey::Board)
            .chain((0..lanes).map(ScrollKey::Lane))
            .collect(),
        View::Dashboard(_) => vec![ScrollKey::Dashboard],
        View::Inbox => vec![ScrollKey::Inbox],
        // One short page, and only one Settings Tab: not tracked.
        View::Settings | View::SessionArchive | View::Shortcuts => vec![],
        View::ProjectList => vec![ScrollKey::Projects],
        View::Roadmap => vec![ScrollKey::Roadmap],
        View::RecurringIssues => vec![ScrollKey::RecurringIssues],
        View::IssueDetail(_) => vec![ScrollKey::IssueDetail],
        View::ProjectDetail(_) => vec![ScrollKey::ProjectDetail],
        View::DependencyMap { .. } => vec![ScrollKey::DependencyMap],
        // The canvas scrolls itself and isn't tracked.
        View::ProjectDependencyMap { .. } => vec![],
    }
}

/// The offset to scroll each key to: the parked one, or the top.
pub fn restore_offsets(
    keys: &[ScrollKey],
    state: &HashMap<ScrollKey, (f32, f32)>,
) -> Vec<(ScrollKey, f32)> {
    keys.iter()
        .map(|k| (*k, state.get(k).map_or(0.0, |(offset, _)| *offset)))
        .collect()
}

#[derive(Debug, Default)]
pub struct Parked(HashMap<TabId, ParkedTab>);

impl Parked {
    pub fn save(&mut self, id: TabId, tab: ParkedTab) {
        self.0.insert(id, tab);
    }

    /// Take a Tab's parked state out: it becomes the live state. `None` on a
    /// Tab's first focus.
    pub fn take(&mut self, id: TabId) -> Option<ParkedTab> {
        self.0.remove(&id)
    }

    /// A parked Tab's state, without taking it.
    pub fn get(&self, id: TabId) -> Option<&ParkedTab> {
        self.0.get(&id)
    }

    /// Forget a closed Tab's state. Returns it so the caller can discard what
    /// it owned, such as a comment draft's staged files.
    pub fn forget(&mut self, id: TabId) -> Option<ParkedTab> {
        self.0.remove(&id)
    }
}

/// The outcome of asking the set to change focus. On `Moved` the caller
/// stashes the live state under `from.id` and restores `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Switch {
    Stay,
    Moved { from: Tab, to: Tab },
}

/// Focus the first Tab on `to`, opening one if none is (test helper: navigation no longer
/// does this, it stays in the active Tab, see `follow_key`).
#[cfg(test)]
pub fn focus_key(set: &mut TabSet, to: TabKey) -> Switch {
    let from = set.active().clone();
    if from.key == to {
        return Switch::Stay;
    }
    set.open(to);
    Switch::Moved { from, to: set.active().clone() }
}

/// Focus the team's Tab, opening it if needed.
#[cfg(test)]
pub fn focus_team(set: &mut TabSet, team_id: &str) -> Switch {
    focus_key(set, TabKey::Team(team_id.to_string()))
}

/// The view a Tab parks under `key`. An open issue parks as itself in any
/// Tab (a cross-team Tab keeps it as the Tab's page, ADR 0001). A team Tab
/// parks whatever page it is on, a project's included; a cross-team Tab has
/// one page of its own and parks that.
pub fn parked_view(key: &TabKey, view: View) -> View {
    match (key, view) {
        (_, view) if view.issue_id().is_some() => view,
        (TabKey::Team(_), other) => other,
        (key, _) => root_view(key),
    }
}

/// The key the active Tab should have after navigation, or `None` when it
/// already has it (ADR 0004: navigation stays in the Tab, and the Tab follows
/// where it went). A cross-team page is its own key. An issue (or its map)
/// opened from a cross-team page leaves the Tab where it is (`cross_origin`:
/// the detail remembers a My Issues / Inbox / Dashboard origin). Anything
/// else is a page of the selected team.
pub fn follow_key(
    active: &TabKey,
    view: &View,
    cross_origin: bool,
    selected_team: Option<&str>,
) -> Option<TabKey> {
    let wanted = match cross_team_key(view) {
        Some(key) => key,
        None if active.is_cross_team() && cross_origin => return None,
        None => TabKey::Team(selected_team?.to_string()),
    };
    (wanted != *active).then_some(wanted)
}

/// The view to restore for a parked Tab: an issue deleted while the Tab was
/// parked falls back to the Tab's root page (`exists` says whether an issue
/// is still there). The bool is true on that fallback, so the caller drops
/// what belonged to the issue: its Back origin and any comment draft.
pub fn resolve_parked(
    key: &TabKey,
    view: View,
    exists: impl Fn(&str) -> bool,
) -> (View, bool) {
    // `exists` answers for an issue id or a project id (a project map). Only
    // a project's detail is left to the caller, which has its own fallback.
    let gone = match (view.issue_id(), view.project_id()) {
        (Some(id), _) => !exists(id),
        (_, Some(id)) => !exists(id),
        _ => false,
    };
    if gone {
        (root_view(key), true)
    } else {
        (view, false)
    }
}

/// The text a Tab shows in the bar. A team reads "IDENT Name"; a Tab on a
/// project (`project` is the project's name) reads "Name · IDENT" with its
/// team's identifier last, so a team and a project with similar names differ
/// at a glance; a page is its name. Lookups return `(identifier, name)` for a
/// team and the name for a Dashboard; a missing row gives a plain kind word,
/// never an empty label.
pub fn label(
    key: &TabKey,
    project: Option<&str>,
    team: impl Fn(&str) -> Option<(String, String)>,
    dashboard: impl Fn(&str) -> Option<String>,
) -> String {
    match key {
        TabKey::Team(id) => match (team(id), project) {
            (Some((identifier, _)), Some(name)) => format!("{name} \u{b7} {identifier}"),
            (Some((identifier, name)), None) => format!("{identifier} {name}"),
            (None, _) => "Team".to_string(),
        },
        TabKey::MyIssues => "My Issues".to_string(),
        TabKey::Inbox => "Inbox".to_string(),
        TabKey::Settings => "Settings".to_string(),
        TabKey::SessionArchive => "Session archive".to_string(),
        TabKey::Shortcuts => "Shortcuts".to_string(),
        TabKey::Dashboard(id) => dashboard(id).unwrap_or_else(|| "Dashboard".to_string()),
    }
}

/// The Tab a view opens in when it is a cross-team page; `None` for views
/// that stay inside the current team or project Tab.
pub fn cross_team_key(view: &View) -> Option<TabKey> {
    match view {
        View::MyIssues => Some(TabKey::MyIssues),
        View::Inbox => Some(TabKey::Inbox),
        View::Settings => Some(TabKey::Settings),
        View::SessionArchive => Some(TabKey::SessionArchive),
        View::Shortcuts => Some(TabKey::Shortcuts),
        View::Dashboard(id) => Some(TabKey::Dashboard(id.clone())),
        _ => None,
    }
}

/// The view a Tab starts on, and returns to when it has nothing better.
pub fn root_view(key: &TabKey) -> View {
    match key {
        TabKey::Team(_) => View::Board,
        TabKey::MyIssues => View::MyIssues,
        TabKey::Inbox => View::Inbox,
        TabKey::Settings => View::Settings,
        TabKey::SessionArchive => View::SessionArchive,
        TabKey::Shortcuts => View::Shortcuts,
        TabKey::Dashboard(id) => View::Dashboard(id.clone()),
    }
}

/// The page to store for a Tab so a relaunch can return to it: a team-level
/// page, the project the Tab is on, or the Tab's open Saved view on its
/// board. An open issue is the page it was opened from (`from_page`, the
/// Board when it has none), and every page of a cross-team Tab is the root
/// (the page itself).
pub fn stored_page(key: &TabKey, view: &View, open_view: Option<&OpenView>, from_page: Option<&View>) -> Page {
    if !matches!(key, TabKey::Team(_)) {
        return Page::Root;
    }
    let view = match (view, from_page) {
        (View::IssueDetail(_), Some(from)) => from,
        _ => view,
    };
    match view {
        View::ProjectDetail(id) | View::ProjectDependencyMap { project_id: id, .. } => {
            Page::Project(id.clone())
        }
        View::Board => open_view.map_or(Page::Board, |v| Page::SavedView(v.view_id.clone())),
        View::ProjectList => Page::Projects,
        View::Roadmap => Page::Roadmap,
        View::RecurringIssues => Page::Recurring,
        _ => Page::Board,
    }
}

/// The view a relaunched Tab opens on for its stored `page`. A Saved view
/// opens on the board; the caller opens the view itself.
pub fn page_view(key: &TabKey, page: &Page) -> View {
    if !matches!(key, TabKey::Team(_)) {
        return root_view(key);
    }
    match page {
        Page::Projects => View::ProjectList,
        Page::Roadmap => View::Roadmap,
        Page::Recurring => View::RecurringIssues,
        // The caller falls back to the Board if the project is gone.
        Page::Project(id) => View::ProjectDetail(id.clone()),
        Page::Root | Page::Board | Page::SavedView(_) => View::Board,
    }
}

/// Focus the Tab at `index`. Out of range, or already active, stays.
pub fn focus_index(set: &mut TabSet, index: usize) -> Switch {
    let from = set.active().clone();
    if !set.focus(index) {
        return Switch::Stay;
    }
    Switch::Moved { from, to: set.active().clone() }
}

/// The outcome of closing a Tab. `tab` is the Tab that went away (its
/// parked state is to be forgotten, and a comment draft with it); `to` is the
/// Tab to make live when the active Tab was the one closed, or when closing
/// the last Tab opened the Home page. `None` when the active Tab is unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    pub tab: Tab,
    pub to: Option<Tab>,
}

/// Close the Tab at `index`. Out of range does nothing (`None`). The last Tab
/// is replaced by the Home page's Tab, so there's always one open.
pub fn close_index(set: &mut TabSet, index: usize, home: &TabKey) -> Option<Closed> {
    let closed = set.tabs().get(index)?.clone();
    let changed = set.close(index, home);
    let to = changed.then(|| set.active().clone());
    Some(Closed { tab: closed, to })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(id: &str) -> TabKey {
        TabKey::Team(id.into())
    }

    /// A stable id per page, so a test can park and take by what it names.
    fn tid(key: &TabKey) -> TabId {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{key:?}").hash(&mut h);
        TabId::parse(&uuid::Uuid::from_u128(h.finish() as u128).to_string()).unwrap()
    }

    fn tab(key: TabKey) -> Tab {
        Tab { id: tid(&key), key }
    }

    #[test]
    fn focusing_the_active_team_stays() {
        let mut set = TabSet::new(team("a"));
        assert_eq!(focus_team(&mut set, "a"), Switch::Stay);
        assert_eq!(set.keys().len(), 1);
    }

    #[test]
    fn focusing_a_team_opens_or_focuses_its_first_tab() {
        let mut set = TabSet::new(team("a"));
        let Switch::Moved { from, to } = focus_team(&mut set, "b") else { panic!() };
        assert_eq!((from.key, to.key), (team("a"), team("b")));
        focus_team(&mut set, "a");
        focus_team(&mut set, "b");
        assert_eq!(set.keys(), &[team("a"), team("b")]);
        assert_eq!(set.active_key(), &team("b"));
    }

    #[test]
    fn two_tabs_on_the_same_team_park_and_restore_separately_by_id() {
        let mut set = TabSet::new(team("a"));
        let first = set.active_id();
        let second = set.open_new(team("a"));
        let mut parked = Parked::default();
        parked.save(first, ParkedTab::new(View::Roadmap, Some("a".into())));
        parked.save(second, ParkedTab::new(View::ProjectList, Some("a".into())));
        assert_eq!(parked.get(first).unwrap().view, View::Roadmap);
        assert_eq!(parked.take(second).unwrap().view, View::ProjectList);
        assert!(parked.take(second).is_none());
        assert_eq!(parked.take(first).unwrap().view, View::Roadmap);
    }

    #[test]
    fn two_tabs_on_the_same_team_keep_their_own_panels_across_store_and_launch() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let mut set = TabSet::new(team("a"));
        let first = set.active_id();
        let second = set.open_new(team("a"));
        set.focus_id(first);
        let mut parked = Parked::default();
        let mut p = ParkedTab::new(View::Board, Some("a".into()));
        p.panel = Some(stored("columns", "k2"));
        parked.save(second, p);
        let rows = panel_rows(&set, &stored("grid", "k1"), &parked, &HashMap::new());
        assert_eq!(rows.len(), 2);
        crate::db::panel_states::save(&conn, &rows).unwrap();
        let loaded = crate::db::panel_states::load(&conn).unwrap();
        let got = launch_panels(loaded, set.tabs(), set.active());
        assert_eq!(got[&first], stored("grid", "k1"));
        assert_eq!(got[&second], stored("columns", "k2"));
    }

    #[test]
    fn focus_index_moves_or_stays() {
        let mut set = TabSet::new(team("a"));
        focus_team(&mut set, "b");
        let Switch::Moved { from, to } = focus_index(&mut set, 0) else { panic!() };
        assert_eq!((from.key, to.key), (team("b"), team("a")));
        assert_eq!(focus_index(&mut set, 0), Switch::Stay);
        assert_eq!(focus_index(&mut set, 9), Switch::Stay);
    }

    #[test]
    fn parked_tabs_stay_separate_and_come_back_once() {
        let mut parked = Parked::default();
        parked.save(tid(&team("a")), ParkedTab::new(View::Roadmap, Some("a".into())));
        parked.save(tid(&team("b")), ParkedTab::new(View::ProjectList, Some("b".into())));
        let a = parked.take(tid(&team("a"))).unwrap();
        assert_eq!(a.view, View::Roadmap);
        assert_eq!(a.selected_team_id.as_deref(), Some("a"));
        assert!(parked.take(tid(&team("a"))).is_none());
        assert_eq!(parked.take(tid(&team("b"))).unwrap().view, View::ProjectList);
    }

    /// A panel showing `key` in the first Pane of a `shape` tree.
    fn stored(shape: &str, key: &str) -> StoredPanel {
        let tree = crate::terminal::pane_tree::fixtures::shape_json(shape, [Some(key), None, None, None]);
        StoredPanel { visible: true, tree: Some(tree), ..StoredPanel::default() }
    }

    #[test]
    fn panel_state_parks_per_tab_and_a_shared_terminal_keeps_its_key() {
        let mut parked = Parked::default();
        // Two team Tabs, different layouts; the project Tab shares "k" with its team's.
        let mut a = ParkedTab::new(View::Board, Some("a".into()));
        a.panel = Some(stored("grid", "k"));
        let mut proj = ParkedTab::new(View::ProjectDetail("p".into()), Some("a".into()));
        proj.panel = Some(stored("single", "k"));
        let mut b = ParkedTab::new(View::Board, Some("b".into()));
        b.panel = Some(StoredPanel { height: Some(400.0), ..stored("columns", "kb") });
        parked.save(tid(&team("a")), a);
        parked.save(tid(&team("p")), proj);
        parked.save(tid(&team("b")), b);
        let a = parked.take(tid(&team("a"))).unwrap().panel.unwrap();
        let proj = parked.take(tid(&team("p"))).unwrap().panel.unwrap();
        let b = parked.take(tid(&team("b"))).unwrap().panel.unwrap();
        assert_eq!((&a.tree, &proj.tree), (&stored("grid", "k").tree, &stored("single", "k").tree));
        assert_eq!(b.tree, stored("columns", "kb").tree);
        assert_eq!((a.height, b.height), (None, Some(400.0)));
    }

    #[test]
    fn closing_a_parked_tab_returns_its_panel_state_and_nothing_else_is_stopped() {
        // `forget` only hands back the Tab's own state; Terminals aren't in it.
        let mut parked = Parked::default();
        let mut a = ParkedTab::new(View::Board, Some("a".into()));
        a.panel = Some(stored("columns", "k"));
        parked.save(tid(&team("a")), a);
        let forgotten = parked.forget(tid(&team("a"))).unwrap();
        assert_eq!(forgotten.panel.unwrap().tree, stored("columns", "k").tree);
        assert!(parked.take(tid(&team("a"))).is_none());
    }

    #[test]
    fn the_session_archive_tab_is_cross_team_with_no_panel() {
        assert!(TabKey::SessionArchive.is_cross_team());
        assert_eq!(panel_scope(Scope::tab_n(3), &TabKey::SessionArchive), None);
        assert_eq!(cross_team_key(&View::SessionArchive), Some(TabKey::SessionArchive));
        assert_eq!(root_view(&TabKey::SessionArchive), View::SessionArchive);
    }

    #[test]
    fn the_shortcuts_tab_is_cross_team() {
        assert!(TabKey::Shortcuts.is_cross_team());
        assert_eq!(cross_team_key(&View::Shortcuts), Some(TabKey::Shortcuts));
        assert_eq!(root_view(&TabKey::Shortcuts), View::Shortcuts);
    }

    #[test]
    fn cross_team_pages_show_the_tabs_panel_with_no_team() {
        let tab = Scope::tab_n(3);
        assert_eq!(panel_scope(tab, &team("a")), Some(Scope::new(tab, "a", None)));
        for key in [TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            assert_eq!(panel_scope(tab, &key), Some(Scope::new(tab, Scope::NO_TEAM, None)));
        }
    }

    #[test]
    fn the_panel_belongs_to_the_tab_not_the_page() {
        let (one, two) = (Scope::tab_n(1), Scope::tab_n(2));
        assert_ne!(panel_scope(one, &team("a")), panel_scope(two, &team("a")));
        assert_eq!(panel_scope(one, &team("a")).unwrap().tab, one);
    }

    #[test]
    fn two_tabs_with_different_layouts_survive_store_and_launch() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let project = team("p");
        let mut set = TabSet::new(team("a"));
        set.open(project.clone());
        set.open(TabKey::Inbox);
        set.open(team("never-focused"));
        set.focus(0);
        // Team a is live; the project Tab is parked; the last was restored
        // at an earlier launch and never focused since.
        let mut parked = Parked::default();
        let mut p = ParkedTab::new(View::ProjectDetail("p".into()), Some("a".into()));
        p.panel = Some(stored("columns", "k2"));
        parked.save(set.tabs()[1].id, p);
        let mut restored = HashMap::new();
        restored.insert(set.tabs()[3].id, stored("single", "k3"));
        let rows = panel_rows(&set, &stored("grid", "k1"), &parked, &restored);
        assert_eq!(rows.len(), 3, "the Inbox Tab has no panel");

        crate::db::panel_states::save(&conn, &rows).unwrap();
        let loaded = crate::db::panel_states::load(&conn).unwrap();
        let got = launch_panels(loaded, set.tabs(), set.active());
        assert_eq!(got[&set.tabs()[0].id], stored("grid", "k1"));
        assert_eq!(got[&set.tabs()[1].id], stored("columns", "k2"));
        assert_eq!(got[&set.tabs()[3].id], stored("single", "k3"));
    }

    #[test]
    fn launch_gives_each_open_team_or_project_tab_its_own_panel() {
        let open = [tab(team("a")), tab(team("p")), tab(TabKey::MyIssues)];
        let rows = vec![
            (Some(tid(&team("a"))), stored("grid", "k1")),
            (Some(tid(&team("p"))), stored("columns", "k2")),
            (Some(tid(&team("gone"))), stored("single", "k3")),
            (Some(tid(&TabKey::MyIssues)), stored("single", "k4")),
        ];
        let got = launch_panels(rows, &open, &open[0]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[&tid(&TabKey::MyIssues)], stored("single", "k4"));
        assert_eq!(got[&tid(&team("a"))], stored("grid", "k1"));
        assert_eq!(got[&tid(&team("p"))], stored("columns", "k2"));
    }

    #[test]
    fn the_implicit_panel_moves_onto_the_active_tab_unless_it_has_its_own() {
        let open = [tab(team("a")), tab(team("b"))];
        let b = tid(&team("b"));
        let implicit = vec![(None, stored("grid", "k"))];
        let got = launch_panels(implicit.clone(), &open, &open[1]);
        assert_eq!(got.keys().collect::<Vec<_>>(), vec![&b]);
        let mut rows = implicit.clone();
        rows.push((Some(b), stored("columns", "kb")));
        assert_eq!(launch_panels(rows, &open, &open[1])[&b], stored("columns", "kb"));
        // A cross-team Tab takes it like any other; one that isn't open drops it.
        let inbox = tab(TabKey::MyIssues);
        assert_eq!(launch_panels(implicit.clone(), &[inbox.clone()], &inbox).len(), 1);
        assert!(launch_panels(implicit, &open, &tab(team("z"))).is_empty());
    }

    #[test]
    fn an_open_issue_parks_as_itself_in_every_tab() {
        let detail = View::IssueDetail("i".into());
        let project = team("p");
        assert_eq!(parked_view(&team("a"), detail.clone()), detail);
        assert_eq!(parked_view(&project, detail.clone()), detail);
        assert_eq!(parked_view(&TabKey::MyIssues, detail.clone()), detail);
        assert_eq!(parked_view(&TabKey::Inbox, detail.clone()), detail);
        assert_eq!(parked_view(&TabKey::Dashboard("d".into()), detail.clone()), detail);
    }

    #[test]
    fn a_deleted_parked_issue_falls_back_to_the_tabs_root() {
        let gone = View::IssueDetail("i".into());
        let none = |_: &str| false;
        let all = |_: &str| true;
        assert_eq!(resolve_parked(&team("a"), gone.clone(), none), (View::Board, true));
        // A project deleted while its Tab was parked: the Tab goes to its root.
        let project = View::ProjectDetail("p".into());
        assert_eq!(resolve_parked(&team("a"), project.clone(), none), (View::Board, true));
        assert_eq!(resolve_parked(&team("a"), project.clone(), all), (project, false));
        assert_eq!(resolve_parked(&TabKey::MyIssues, gone.clone(), none), (View::MyIssues, true));
        assert_eq!(resolve_parked(&TabKey::Inbox, gone.clone(), none), (View::Inbox, true));
        assert_eq!(
            resolve_parked(&TabKey::Dashboard("d".into()), gone.clone(), none),
            (View::Dashboard("d".into()), true)
        );
        // Still there, or not an issue: unchanged.
        assert_eq!(resolve_parked(&team("a"), gone.clone(), all), (gone, false));
        assert_eq!(resolve_parked(&team("a"), View::Roadmap, none), (View::Roadmap, false));
    }

    #[test]
    fn back_origin_is_parked_per_tab() {
        let mut parked = Parked::default();
        let from = DetailFrom { inbox: true, ..DetailFrom::default() };
        parked.save(
            tid(&TabKey::Inbox),
            ParkedTab { detail_from: from.clone(), ..ParkedTab::new(View::IssueDetail("i".into()), None) },
        );
        parked.save(tid(&TabKey::MyIssues), ParkedTab::new(View::MyIssues, None));
        assert_eq!(parked.take(tid(&TabKey::MyIssues)).unwrap().detail_from, DetailFrom::default());
        assert_eq!(parked.take(tid(&TabKey::Inbox)).unwrap().detail_from, from);
    }

    #[test]
    fn back_goes_to_the_page_the_issue_came_from() {
        let none = DetailFrom::default();
        let dash = DetailFrom { dashboard: Some("d".into()), ..none.clone() };
        let mine = DetailFrom { my_issues: true, ..none.clone() };
        let inbox = DetailFrom { inbox: true, ..none.clone() };
        assert_eq!(back_target(&TabKey::MyIssues, &mine), Some(Back::MyIssues));
        assert_eq!(back_target(&TabKey::Inbox, &inbox), Some(Back::Inbox));
        assert_eq!(
            back_target(&TabKey::Dashboard("d".into()), &dash),
            Some(Back::Dashboard("d".into()))
        );

        assert_eq!(back_target(&team("a"), &none), None);
        let from_roadmap = DetailFrom { page: Some(View::Roadmap), ..none };
        assert_eq!(back_target(&team("a"), &from_roadmap), Some(Back::Page(View::Roadmap, None)));
    }

    #[test]
    fn a_team_tab_goes_back_to_the_page_not_to_issue_a() {
        // The origin is a page, never an issue: opening B from A keeps it.
        let from = DetailFrom { page: Some(View::Board), ..DetailFrom::default() };
        assert_eq!(back_target(&team("a"), &from), Some(Back::Page(View::Board, None)));
        let bad = DetailFrom { page: Some(View::IssueDetail("a".into())), ..DetailFrom::default() };
        assert_eq!(back_target(&team("a"), &bad), None);
    }

    #[test]
    fn issue_a_to_issue_b_keeps_back_on_the_page() {
        // The origin doesn't name an issue, so opening B from A changes nothing.
        let from = DetailFrom { inbox: true, ..DetailFrom::default() };
        let on_a = back_target(&TabKey::Inbox, &from);
        let on_b = back_target(&TabKey::Inbox, &from.clone());
        assert_eq!(on_a, on_b);
        assert_eq!(on_b, Some(Back::Inbox));
    }

    #[test]
    fn back_survives_a_stash_and_restore() {
        let mut parked = Parked::default();
        let from = DetailFrom { my_issues: true, ..DetailFrom::default() };
        parked.save(
            tid(&TabKey::MyIssues),
            ParkedTab { detail_from: from, ..ParkedTab::new(View::IssueDetail("i".into()), None) },
        );
        let back = parked.take(tid(&TabKey::MyIssues)).unwrap();
        assert_eq!(back_target(&TabKey::MyIssues, &back.detail_from), Some(Back::MyIssues));
    }

    #[test]
    fn detail_views_report_their_scroll() {
        assert_eq!(
            scroll_keys(&View::IssueDetail("i".into()), false, 0),
            vec![ScrollKey::IssueDetail]
        );
        assert_eq!(
            scroll_keys(&View::ProjectDetail("p".into()), false, 0),
            vec![ScrollKey::ProjectDetail]
        );
    }

    #[test]
    fn other_views_park_as_their_tabs_page() {
        let project = team("p");
        assert_eq!(parked_view(&team("a"), View::ProjectDetail("p".into())), View::ProjectDetail("p".into()));
        // Team-level pages and a project Tab's own page park as they are.
        assert_eq!(parked_view(&team("a"), View::RecurringIssues), View::RecurringIssues);
        assert_eq!(
            parked_view(&project, View::ProjectDetail("p".into())),
            View::ProjectDetail("p".into())
        );
    }

    #[test]
    fn a_cross_team_tab_parks_as_its_page_even_when_the_live_view_moved_to_a_team() {
        // Opening an issue from My Issues switches the live view to that
        // issue's team; the Tab still parks as My Issues.
        assert_eq!(parked_view(&TabKey::MyIssues, View::Board), View::MyIssues);
        assert_eq!(
            parked_view(&TabKey::Dashboard("d".into()), View::Board),
            View::Dashboard("d".into())
        );
    }

    #[test]
    fn cross_team_views_open_their_own_tab_and_team_views_do_not() {
        assert_eq!(cross_team_key(&View::MyIssues), Some(TabKey::MyIssues));
        assert_eq!(cross_team_key(&View::Inbox), Some(TabKey::Inbox));
        assert_eq!(
            cross_team_key(&View::Dashboard("d".into())),
            Some(TabKey::Dashboard("d".into()))
        );
        for view in [View::Board, View::ProjectList, View::Roadmap, View::RecurringIssues] {
            assert_eq!(cross_team_key(&view), None);
        }
    }

    fn label_on(project: &str, key: &TabKey) -> String {
        label(
            key,
            Some(project),
            |id| (id == "t").then(|| ("JAIT".to_string(), "Desktop".to_string())),
            |id| (id == "d").then(|| "Weekly".to_string()),
        )
    }

    fn label_of(key: &TabKey) -> String {
        label(
            key,
            None,
            |id| (id == "t").then(|| ("JAIT".to_string(), "Desktop".to_string())),
            |id| (id == "d").then(|| "Weekly".to_string()),
        )
    }

    #[test]
    fn labels_say_what_each_tab_is() {
        assert_eq!(label_of(&team("t")), "JAIT Desktop");
        assert_eq!(label_on("Desktop", &team("t")), "Desktop \u{b7} JAIT");
        assert_eq!(label_of(&TabKey::MyIssues), "My Issues");
        assert_eq!(label_of(&TabKey::Inbox), "Inbox");
        assert_eq!(label_of(&TabKey::Dashboard("d".into())), "Weekly");
    }

    #[test]
    fn a_team_and_a_project_with_similar_names_get_different_labels() {
        assert_ne!(label_of(&team("t")), label_on("Desktop", &team("t")));
    }

    #[test]
    fn a_missing_row_still_gets_a_label() {
        assert_eq!(label_of(&team("gone")), "Team");
        assert_eq!(label_on("Desktop", &team("gone")), "Team");
        assert_eq!(label_of(&TabKey::Dashboard("gone".into())), "Dashboard");
    }

    #[test]
    fn focus_key_opens_each_kind_once_and_reports_the_move() {
        let mut set = TabSet::new(team("a"));
        for key in [team("p"), TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            let from = set.active().clone();
            let Switch::Moved { from: got_from, to } = focus_key(&mut set, key.clone()) else { panic!() };
            assert_eq!((got_from, to.key), (from, key.clone()));
            assert_eq!(focus_key(&mut set, key), Switch::Stay);
        }
        assert_eq!(set.keys().len(), 5);
        let Switch::Moved { from, to } = focus_key(&mut set, TabKey::MyIssues) else { panic!() };
        assert_eq!((from.key, to.key), (TabKey::Dashboard("d".into()), TabKey::MyIssues));
        assert_eq!(set.keys().len(), 5);
    }

    #[test]
    fn scroll_keys_cover_every_view_a_tab_can_show() {
        let board = scroll_keys(&View::Board, false, 3);
        assert_eq!(
            board,
            vec![ScrollKey::Board, ScrollKey::Lane(0), ScrollKey::Lane(1), ScrollKey::Lane(2)]
        );
        assert_eq!(scroll_keys(&View::Board, true, 3), vec![ScrollKey::IssueList]);
        assert_eq!(scroll_keys(&View::MyIssues, true, 3), vec![ScrollKey::IssueList]);
        assert_eq!(scroll_keys(&View::ProjectList, false, 3), vec![ScrollKey::Projects]);
        assert_eq!(scroll_keys(&View::Roadmap, false, 3), vec![ScrollKey::Roadmap]);
        assert_eq!(
            scroll_keys(&View::RecurringIssues, false, 3),
            vec![ScrollKey::RecurringIssues]
        );
        assert_eq!(scroll_keys(&View::Inbox, false, 3), vec![ScrollKey::Inbox]);
        assert_eq!(
            scroll_keys(&View::Dashboard("d".into()), false, 3),
            vec![ScrollKey::Dashboard]
        );
    }

    #[test]
    fn restore_offsets_use_the_parked_offset_or_the_top() {
        let mut state = HashMap::new();
        state.insert(ScrollKey::Lane(1), (120.0, 500.0));
        assert_eq!(
            restore_offsets(&[ScrollKey::Lane(0), ScrollKey::Lane(1)], &state),
            vec![(ScrollKey::Lane(0), 0.0), (ScrollKey::Lane(1), 120.0)]
        );
    }

    #[test]
    fn scroll_state_stays_separate_between_tabs() {
        let mut parked = Parked::default();
        let mut a = ParkedTab::new(View::Board, Some("a".into()));
        a.scroll_state.insert(ScrollKey::Lane(0), (300.0, 500.0));
        parked.save(tid(&team("a")), a);
        parked.save(tid(&team("b")), ParkedTab::new(View::Board, Some("b".into())));
        assert!(parked.take(tid(&team("b"))).unwrap().scroll_state.is_empty());
        assert_eq!(parked.take(tid(&team("a"))).unwrap().scroll_state[&ScrollKey::Lane(0)], (300.0, 500.0));
    }

    #[test]
    fn view_search_stays_with_its_tab() {
        let mut parked = Parked::default();
        let mut a = ParkedTab::new(View::Board, Some("a".into()));
        a.search_query = "login".into();
        parked.save(tid(&team("a")), a);
        parked.save(tid(&team("b")), ParkedTab::new(View::Board, Some("b".into())));
        assert_eq!(parked.take(tid(&team("b"))).unwrap().search_query, "");
        let a = parked.take(tid(&team("a"))).unwrap();
        assert_eq!((a.search_query.as_str(), a.search_view), ("login", View::Board));
    }

    #[test]
    fn focus_and_collapsed_sections_stay_with_their_tab() {
        let mut parked = Parked::default();
        let mut a = ParkedTab::new(View::Board, Some("a".into()));
        a.focused_lane = 2;
        a.focused_issue = 5;
        a.collapsed_sections.insert("Done".into());
        parked.save(tid(&team("a")), a);
        parked.save(tid(&team("b")), ParkedTab::new(View::Board, Some("b".into())));
        let b = parked.take(tid(&team("b"))).unwrap();
        assert_eq!((b.focused_lane, b.focused_issue), (0, 0));
        assert!(b.collapsed_sections.is_empty());
        let a = parked.take(tid(&team("a"))).unwrap();
        assert_eq!((a.focused_lane, a.focused_issue), (2, 5));
        assert!(a.collapsed_sections.contains("Done"));
    }

    #[test]
    fn a_modified_view_parks_with_its_tab() {
        use crate::saved_view::{BoardState, OpenView, RawQuery};
        let modified = BoardState { search: "changed".into(), ..Default::default() };
        let open = OpenView {
            view_id: "v".into(),
            team_id: "a".into(),
            name: "Mine".into(),
            state: modified,
            raw: RawQuery::new(),
            baseline: BoardState::default(),
        };
        let mut parked = Parked::default();
        let mut a = ParkedTab::new(View::Board, Some("a".into()));
        a.open_view = Some(open.clone());
        parked.save(tid(&team("a")), a);
        parked.save(tid(&team("b")), ParkedTab::new(View::Board, Some("b".into())));
        assert!(parked.take(tid(&team("b"))).unwrap().open_view.is_none());
        assert_eq!(parked.take(tid(&team("a"))).unwrap().open_view, Some(open));
    }

    #[test]
    fn closing_a_background_tab_keeps_the_active_one() {
        let mut set = TabSet::new(team("a"));
        focus_team(&mut set, "b");
        focus_team(&mut set, "c");
        let out = close_index(&mut set, 0, &team("a")).unwrap();
        assert_eq!((out.tab.key, out.to), (team("a"), None));
        assert_eq!(set.keys(), &[team("b"), team("c")]);
        assert_eq!(set.active_key(), &team("c"));
    }

    #[test]
    fn closing_the_active_tab_focuses_a_neighbour() {
        let mut set = TabSet::new(team("a"));
        focus_team(&mut set, "b");
        focus_team(&mut set, "c");
        focus_index(&mut set, 1);
        let out = close_index(&mut set, 1, &team("a")).unwrap();
        assert_eq!((out.tab.key, out.to.map(|t| t.key)), (team("b"), Some(team("c"))));
        let out = close_index(&mut set, 1, &team("a")).unwrap();
        assert_eq!(out.to.map(|t| t.key), Some(team("a")));
    }

    #[test]
    fn closing_the_last_tab_opens_home() {
        let mut set = TabSet::new(team("a"));
        let out = close_index(&mut set, 0, &team("h")).unwrap();
        assert_eq!((out.tab.key, out.to.map(|t| t.key)), (team("a"), Some(team("h"))));
        assert_eq!(set.keys(), &[team("h")]);
    }

    #[test]
    fn closing_out_of_range_does_nothing() {
        let mut set = TabSet::new(team("a"));
        assert_eq!(close_index(&mut set, 3, &team("h")), None);
        assert_eq!(set.keys(), &[team("a")]);
    }

    #[test]
    fn a_team_row_click_returns_to_the_page_the_tab_was_left_on() {
        let mut set = TabSet::new(team("a"));
        let mut parked = Parked::default();
        // Leave team a on Roadmap for team b, as a sidebar row click does.
        let Switch::Moved { from, to } = focus_team(&mut set, "b") else { panic!() };
        parked.save(from.id, ParkedTab::new(View::Roadmap, Some("a".into())));
        assert!(parked.take(to.id).is_none()); // b opens fresh, on its Board
        // Click a's row again: a's Tab is focused, not duplicated.
        let Switch::Moved { from, to } = focus_team(&mut set, "a") else { panic!() };
        parked.save(from.id, ParkedTab::new(View::Board, Some("b".into())));
        assert_eq!(parked.take(to.id).unwrap().view, View::Roadmap);
        assert_eq!(set.keys().len(), 2);
    }

    #[test]
    fn a_sub_row_of_the_current_team_adds_no_tab() {
        let mut set = TabSet::new(team("a"));
        assert_eq!(focus_team(&mut set, "a"), Switch::Stay);
        assert_eq!(set.keys().len(), 1);
        // A sub-row of another team switches to (or opens) that team's Tab.
        let Switch::Moved { from, to } = focus_team(&mut set, "b") else { panic!() };
        assert_eq!((from.key, to.key), (team("a"), team("b")));
    }

    fn draft(owner: View, comment: &str) -> CommentDraft {
        CommentDraft {
            owner,
            comment: comment.into(),
            reply_to: None,
            reply: String::new(),
            comment_id: "c".into(),
            reply_id: "r".into(),
            files: Vec::new(),
            comment_tokens: Default::default(),
            reply_tokens: Default::default(),
        }
    }

    #[test]
    fn a_comment_draft_parks_with_its_detail_page() {
        let view = View::IssueDetail("i".into());
        let tab = ParkedTab::new(view.clone(), Some("a".into()))
            .with_comment_draft(view.clone(), Some(draft(view.clone(), "half a thought")));
        assert_eq!(tab.view, view);
        assert_eq!(tab.comment_draft.unwrap().comment, "half a thought");
    }

    #[test]
    fn a_draft_beats_parked_view_for_every_tab_kind() {
        let detail = View::IssueDetail("i".into());
        for key in [team("a"), team("p"), TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            let tab = ParkedTab::new(parked_view(&key, detail.clone()), None)
                .with_comment_draft(detail.clone(), Some(draft(detail.clone(), "x")));
            assert_eq!(tab.view, detail);
            assert!(tab.comment_draft.is_some());
        }
    }

    #[test]
    fn an_empty_draft_is_not_parked() {
        let view = View::IssueDetail("i".into());
        let tab = ParkedTab::new(parked_view(&team("a"), view.clone()), None)
            .with_comment_draft(view.clone(), Some(draft(view.clone(), "")));
        // The issue still parks as itself, with nothing to restore into it.
        assert_eq!(tab.view, view);
        assert!(tab.comment_draft.is_none());
    }

    #[test]
    fn staged_files_alone_or_an_open_reply_make_a_draft() {
        let view = View::ProjectDetail("p".into());
        let mut d = draft(view.clone(), "");
        d.reply_to = Some("x".into());
        assert!(d.has_content());
        let mut d = draft(view, "");
        d.reply = "re".into();
        assert!(d.has_content());
    }

    #[test]
    fn a_draft_for_another_page_is_not_parked() {
        let tab = ParkedTab::new(View::Board, None).with_comment_draft(
            View::Board,
            Some(draft(View::IssueDetail("i".into()), "x")),
        );
        assert!(tab.comment_draft.is_none());
    }

    #[test]
    fn drafts_stay_in_their_own_tab_and_closing_hands_back_its_ids() {
        let view = View::IssueDetail("i".into());
        let mut parked = Parked::default();
        parked.save(
            tid(&team("a")),
            ParkedTab::new(view.clone(), None).with_comment_draft(view.clone(), Some(draft(view, "x"))),
        );
        parked.save(tid(&team("b")), ParkedTab::new(View::Board, None));
        assert!(parked.take(tid(&team("b"))).unwrap().comment_draft.is_none());
        let gone = parked.forget(tid(&team("a"))).unwrap().comment_draft.unwrap();
        assert_eq!(gone.owner_ids(), ["c".to_string(), "r".to_string()]);
        assert!(parked.take(tid(&team("a"))).is_none());
    }

    fn saved_view(id: &str) -> crate::saved_view::OpenView {
        use crate::saved_view::{BoardState, OpenView, RawQuery};
        OpenView {
            view_id: id.into(),
            team_id: "a".into(),
            name: "Mine".into(),
            state: BoardState::default(),
            raw: RawQuery::new(),
            baseline: BoardState::default(),
        }
    }

    #[test]
    fn each_team_level_page_is_stored_and_comes_back() {
        for (view, page) in [
            (View::Board, Page::Board),
            (View::ProjectList, Page::Projects),
            (View::Roadmap, Page::Roadmap),
            (View::RecurringIssues, Page::Recurring),
        ] {
            assert_eq!(stored_page(&team("a"), &view, None, None), page);
            assert_eq!(page_view(&team("a"), &page), view);
        }
    }

    #[test]
    fn an_open_saved_view_is_stored_and_comes_back_on_the_board() {
        let open = saved_view("v1");
        let page = stored_page(&team("a"), &View::Board, Some(&open), None);
        assert_eq!(page, Page::SavedView("v1".into()));
        assert_eq!(page_view(&team("a"), &page), View::Board);
    }

    #[test]
    fn a_project_page_is_stored_and_an_open_issue_reopens_as_the_board() {
        for view in [View::ProjectDetail("p".into()), project_map(false)] {
            let page = stored_page(&team("a"), &view, None, None);
            assert_eq!(page, Page::Project("p".into()));
            assert_eq!(page_view(&team("a"), &page), View::ProjectDetail("p".into()));
        }
        assert_eq!(stored_page(&team("a"), &View::IssueDetail("i".into()), None, None), Page::Board);
        let open = saved_view("v1");
        assert_eq!(
            stored_page(&team("a"), &View::IssueDetail("i".into()), Some(&open), None),
            Page::Board
        );
        // An issue opened from a project page relaunches on the project.
        let from = View::ProjectDetail("p".into());
        assert_eq!(
            stored_page(&team("a"), &View::IssueDetail("i".into()), None, Some(&from)),
            Page::Project("p".into())
        );
    }

    #[test]
    fn cross_team_tabs_always_return_to_their_root() {
        for key in [TabKey::MyIssues, TabKey::Inbox, TabKey::Dashboard("d".into())] {
            assert_eq!(stored_page(&key, &View::Board, None, None), Page::Root);
            assert_eq!(page_view(&key, &Page::Board), root_view(&key));
        }
    }

    #[test]
    fn navigation_moves_the_active_tab_to_the_page_it_reached() {
        let project = View::ProjectDetail("p".into());
        assert_eq!(follow_key(&team("a"), &View::Board, false, Some("a")), None);
        assert_eq!(follow_key(&team("a"), &project, false, Some("b")), Some(team("b")));
        assert_eq!(follow_key(&team("a"), &View::IssueDetail("i".into()), false, Some("c")), Some(team("c")));
        // A cross-team page is its own key, from any Tab.
        assert_eq!(follow_key(&team("a"), &View::Inbox, false, Some("a")), Some(TabKey::Inbox));
        assert_eq!(
            follow_key(&TabKey::Inbox, &View::Dashboard("d".into()), true, Some("a")),
            Some(TabKey::Dashboard("d".into()))
        );
        // An issue opened from a cross-team page leaves the Tab on it.
        assert_eq!(follow_key(&TabKey::MyIssues, &View::IssueDetail("i".into()), true, Some("b")), None);
        // Leaving it for a team page moves the Tab onto the team.
        assert_eq!(follow_key(&TabKey::MyIssues, &View::Board, false, Some("b")), Some(team("b")));
        assert_eq!(follow_key(&team("a"), &View::Board, false, None), None);
    }

    #[test]
    fn walking_board_to_another_teams_project_to_a_third_teams_issue_keeps_one_tab() {
        let mut set = TabSet::new(team("a"));
        let id = set.active_id();
        let steps = [
            (View::ProjectDetail("p".into()), "b"),
            (View::IssueDetail("i".into()), "c"),
            (View::Board, "a"),
        ];
        for (view, selected) in steps {
            if let Some(key) = follow_key(set.active_key(), &view, false, Some(selected)) {
                assert!(set.set_key(id, key));
            }
            assert_eq!(set.tabs().len(), 1);
            assert_eq!(set.active_id(), id);
            assert_eq!(set.active_key(), &team(selected));
        }
    }

    #[test]
    fn back_remembers_the_team_of_the_page_it_returns_to() {
        let from = DetailFrom {
            page: Some(View::ProjectDetail("p".into())),
            page_team: Some("a".into()),
            ..DetailFrom::default()
        };
        assert_eq!(
            back_target(&team("c"), &from),
            Some(Back::Page(View::ProjectDetail("p".into()), Some("a".into())))
        );
    }

    #[test]
    fn a_team_tab_stored_as_the_root_opens_on_the_board() {
        assert_eq!(page_view(&team("a"), &Page::Root), View::Board);
    }

    #[test]
    fn pages_survive_their_stored_text_and_unknown_text_is_the_root() {
        for page in [
            Page::Root,
            Page::Board,
            Page::Projects,
            Page::Roadmap,
            Page::Recurring,
            Page::SavedView("v:1".into()),
        ] {
            assert_eq!(Page::decode(page.encode().as_deref()), page);
        }
        assert_eq!(Page::decode(Some("hologram")), Page::Root);
        assert_eq!(Page::decode(Some("view:")), Page::Root);
    }

    fn map(tab: crate::app::DependencyMapTab, depth: u8) -> View {
        View::DependencyMap { issue_id: "i".into(), tab, depth }
    }

    #[test]
    fn a_dependency_map_parks_as_itself_in_every_tab_kind() {
        use crate::app::DependencyMapTab::Hierarchy;
        let view = map(Hierarchy, 5);
        for key in [
            team("a"),
            team("p"),
            TabKey::MyIssues,
            TabKey::Inbox,
            TabKey::Dashboard("d".into()),
        ] {
            assert_eq!(parked_view(&key, view.clone()), view);
        }
    }

    #[test]
    fn a_dependency_map_keeps_its_tab_and_depth_across_a_park() {
        use crate::app::DependencyMapTab::Hierarchy;
        let mut parked = Parked::default();
        let view = map(Hierarchy, 5);
        parked.save(tid(&team("a")), ParkedTab::new(parked_view(&team("a"), view.clone()), None));
        assert_eq!(parked.take(tid(&team("a"))).unwrap().view, view);
    }

    #[test]
    fn map_state_parks_per_tab_and_is_dropped_off_a_map_view() {
        let state = MapState {
            map_return: Some(MapReturn { back: View::Board }),
            flipped: ["n".to_string()].into(),
        };
        let mut parked = Parked::default();
        parked.save(
            tid(&team("a")),
            ParkedTab { map: state.clone(), ..ParkedTab::new(View::dependency_map("i"), None) },
        );
        parked.save(tid(&team("b")), ParkedTab::new(View::Board, None));
        // Tab b never saw tab a's return slot.
        assert_eq!(parked.take(tid(&team("b"))).unwrap().map, MapState::default());
        let back = parked.take(tid(&team("a"))).unwrap().map;
        assert_eq!(back, state);
        // Still on the map: kept. On anything else: cleared.
        assert_eq!(back.clone().for_view(&View::dependency_map("i")), state);
        assert_eq!(back.for_view(&View::Board), MapState::default());
    }

    fn project_map(active_only: bool) -> View {
        View::ProjectDependencyMap { project_id: "p".into(), active_only }
    }

    #[test]
    fn a_project_page_parks_as_itself_in_a_team_tab() {
        assert_eq!(parked_view(&team("a"), project_map(false)), project_map(false));
        let page = View::ProjectDetail("p".into());
        assert_eq!(parked_view(&team("a"), page.clone()), page);
        assert_eq!(parked_view(&TabKey::MyIssues, project_map(true)), View::MyIssues);
    }

    #[test]
    fn a_project_map_keeps_its_scope_across_a_park() {
        let project = team("p");
        let mut parked = Parked::default();
        parked.save(tid(&project.clone()), ParkedTab::new(parked_view(&project, project_map(false)), None));
        assert_eq!(parked.take(tid(&project)).unwrap().view, project_map(false));
    }

    #[test]
    fn a_project_map_of_a_gone_project_falls_back_to_the_tab_root() {
        let project = team("a");
        assert_eq!(resolve_parked(&project, project_map(true), |_| true), (project_map(true), false));
        assert_eq!(resolve_parked(&project, project_map(true), |_| false), (View::Board, true));
    }

    #[test]
    fn a_project_map_tracks_no_scroll() {
        assert!(scroll_keys(&project_map(true), false, 4).is_empty());
    }

    #[test]
    fn a_dependency_map_has_its_own_scroll_key() {
        use crate::app::DependencyMapTab::Dependencies;
        assert_eq!(
            scroll_keys(&map(Dependencies, 3), false, 4),
            vec![ScrollKey::DependencyMap]
        );
    }

    #[test]
    fn a_dependency_map_of_a_gone_issue_falls_back_to_the_tab_root() {
        use crate::app::DependencyMapTab::Dependencies;
        let view = map(Dependencies, 3);
        assert_eq!(resolve_parked(&team("a"), view.clone(), |_| true), (view.clone(), false));
        assert_eq!(resolve_parked(&team("a"), view.clone(), |_| false), (View::Board, true));
    }
}
