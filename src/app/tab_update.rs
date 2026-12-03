//! Tab messages and the one place per-Tab state is stashed and restored
//! (ADR 0001). Later Tab tickets extend `stash_active_tab` and `restore_tab`
//! (plus `ParkedTab` in `src/tab_state.rs`) and add `TabMessage` variants.

use iced::Task;

use super::{project_detail, App, Message, View};
use crate::db::queries;
use crate::tab_state::{self, CommentDraft, DetailFrom, ParkedTab, Switch};
use crate::tabs::{Page, Tab, TabId, TabKey, TabSet};

#[derive(Debug, Clone)]
pub enum TabMessage {
    /// Click a Tab in the bar, by position.
    Focus(usize),
    /// Close a Tab from the bar, by position.
    Close(usize),
    /// Cmd+W: close the active Tab.
    CloseActive,
    /// The ask was answered: close this Tab, busy Terminals and all.
    CloseConfirmed(TabId),
    /// Back from a team Tab's issue to the page it was opened from, and the
    /// team that page belongs to.
    BackToPage(View, Option<String>),
    /// The tab bar scrolled sideways to this offset.
    BarScrolled(f32),
    /// The pointer went down on the Tab at this position: a click or a drag.
    DragPress(usize),
    /// The pointer moved (window x) while a Tab is pressed.
    DragMove(f32),
    /// The pointer was released: a click focuses, a drag drops.
    DragEnd,
    /// Cmd+Shift+T or the menu: bring back the most recently closed Tab.
    ReopenClosed,
    /// Cmd+Option+Right (1) / Left (-1): focus the next or previous Tab,
    /// wrapping at either end.
    Cycle(isize),
}

/// How many closed Tabs Cmd+Shift+T can walk back through.
const CLOSED_TABS_KEPT: usize = 20;

/// A closed Tab: where it sat in the bar and the page it was on.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTab {
    /// The Tab as it was, id included: reopening brings back the same Tab.
    pub tab: Tab,
    pub index: usize,
    pub page: Page,
}

/// What "Open in new Tab" opens: the one entry for a new Tab besides Cmd+T
/// (right-click menus, the Cmd+click shortcut and the command palette all
/// end here).
#[derive(Debug, Clone, PartialEq)]
pub enum NewTabTarget {
    /// A team's Board (the sidebar row).
    Team(String),
    /// A page of a team (its Issues, Projects, Roadmap, Recurring issues).
    TeamPage(String, View),
    /// A project's page.
    Project(String),
    /// An issue's page.
    Issue(String),
}

/// A Tab pressed in the bar. `start_x` is the pointer's first position;
/// `index` follows the Tab as it moves; `moved` is set once the pointer has
/// travelled past the threshold.
#[derive(Debug, Clone, PartialEq)]
pub struct TabDrag {
    pub index: usize,
    pub start_x: Option<f32>,
    pub moved: bool,
}

/// Whether a Tab's team or Dashboard is still in the local mirror.
/// An archived team still exists.
fn tab_subject_exists(
    teams: &[crate::db::models::Team],
    dashboards: &[crate::db::dashboards::Dashboard],
    key: &TabKey,
) -> bool {
    match key {
        TabKey::Team(id) => teams.iter().any(|t| t.id == *id),
        TabKey::Dashboard(id) => dashboards.iter().any(|d| d.id == *id),
        TabKey::MyIssues | TabKey::Inbox => true,
    }
}

impl App {
    pub(super) fn update_tab(&mut self, message: TabMessage) -> Task<Message> {
        match message {
            TabMessage::Focus(index) => {
                self.ensure_tab_set();
                if let Some(set) = self.tab_set.as_mut() {
                    let switch = tab_state::focus_index(set, index);
                    return self.apply_switch(switch);
                }
            }
            TabMessage::Close(index) => return self.close_tab(index, false),
            TabMessage::CloseActive => {
                self.ensure_tab_set();
                if let Some(index) = self.tab_set.as_ref().map(|s| s.active_index()) {
                    return self.close_tab(index, false);
                }
            }
            TabMessage::CloseConfirmed(id) => {
                if self.modal == super::Modal::TabCloseConfirm(id) {
                    self.modal = super::Modal::None;
                }
                let index = self.tab_set.as_ref().and_then(|s| s.index_of(id));
                if let Some(index) = index {
                    return self.close_tab(index, true);
                }
            }
            TabMessage::BackToPage(view, team) => return self.back_to_page(view, team),
            TabMessage::BarScrolled(x) => self.tab_bar_offset = x,
            TabMessage::DragPress(index) => {
                self.tab_drag = Some(TabDrag { index, start_x: None, moved: false });
            }
            TabMessage::DragMove(x) => self.drag_tab_to(x),
            TabMessage::DragEnd => {
                if let Some(drag) = self.tab_drag.take() {
                    if !drag.moved {
                        return self.update_tab(TabMessage::Focus(drag.index));
                    }
                }
            }
            TabMessage::ReopenClosed => return self.reopen_closed_tab(),
            TabMessage::Cycle(delta) => {
                self.ensure_tab_set();
                if let Some(index) = self.tab_set.as_ref().map(|s| s.offset_index(delta)) {
                    return self.update_tab(TabMessage::Focus(index));
                }
            }
        }
        Task::none()
    }

    /// Move the pressed Tab under the pointer once it has passed the drag
    /// threshold. Parked state is keyed by Tab, so only the order changes.
    fn drag_tab_to(&mut self, x: f32) {
        use crate::views::tab_bar;
        let left = crate::views::tab_bar::bar_left(self.sidebar_width());
        let Some(drag) = self.tab_drag.as_mut() else {
            return;
        };
        let start = *drag.start_x.get_or_insert(x);
        if !drag.moved && (x - start).abs() < tab_bar::DRAG_THRESHOLD {
            return;
        }
        drag.moved = true;
        let Some(set) = self.tab_set.as_mut() else {
            return;
        };
        let count = set.tabs().len();
        let viewport = tab_bar::tab_viewport(self.window_width, left);
        let w = tab_bar::tab_width(count, viewport);
        let to = tab_bar::drop_index(x, left, self.tab_bar_offset, count, w);
        if set.move_tab(drag.index, to) {
            drag.index = to;
        }
    }

    /// Close the Tab at `index`. Closing the active Tab (or the last Tab,
    /// which becomes the Home page) restores the Tab that takes over;
    /// closing a background Tab only forgets its parked state, comment draft
    /// included (ADR 0001). The Tab's own Terminal strip (a team Tab's team
    /// Terminals, a project Tab's project Terminals) is killed with it; while
    /// one of them is busy, the Tab asks first unless `confirmed`.
    fn close_tab(&mut self, index: usize, confirmed: bool) -> Task<Message> {
        self.ensure_tab_set();
        let home = self.home_tab_key();
        let Some(tab) = self.tab_set.as_ref().and_then(|s| s.tabs().get(index)).cloned() else {
            return Task::none();
        };
        // Terminals are still shared by everyone on the same team or project
        // strip, so another Tab on this page keeps them alive.
        let scope = self.tab_set.as_ref().and_then(|s| {
            let pages = self.tab_pages(s);
            let scope_of = |i: usize| self.tab_terminal_scope(&s.tabs()[i].key, &pages[i]);
            let own = scope_of(index)?;
            let shared = (0..s.tabs().len()).any(|i| i != index && scope_of(i).as_ref() == Some(&own));
            (!shared).then_some(own)
        });
        if !confirmed && scope.as_ref().is_some_and(|s| !self.terminals.busy_names(s).is_empty()) {
            self.modal = super::Modal::TabCloseConfirm(tab.id);
            return Task::none();
        }
        let Some(set) = self.tab_set.as_ref() else {
            return Task::none();
        };
        let from = set.active().clone();
        let page = self.tab_pages(set).get(index).cloned().unwrap_or(Page::Root);
        let Some(set) = self.tab_set.as_mut() else {
            return Task::none();
        };
        let Some(closed) = tab_state::close_index(set, index, &home) else {
            return Task::none();
        };
        self.closed_tabs.retain(|c| c.tab.id != closed.closed.id);
        self.closed_tabs.push(ClosedTab { tab: closed.closed.clone(), index, page });
        if self.closed_tabs.len() > CLOSED_TABS_KEPT {
            self.closed_tabs.remove(0);
        }
        // The closed Tab's comment draft goes with it, staged files included.
        if let Some(draft) = self.parked_tabs.forget(closed.closed.id).and_then(|p| p.comment_draft) {
            self.drop_drafts(&draft.owner_ids());
        }
        if let Some(scope) = scope {
            self.terminals.close_scope(&scope);
        }
        if closed.closed.id == from.id {
            self.discard_live_composers();
        }
        if let Some(to) = closed.to {
            // The closed Tab is gone, so its live state is dropped, not
            // stashed. Edits still commit, as on any switch.
            self.commit_issue_detail();
            self.commit_project_detail();
            self.stash_dashboard_session();
            if closed.closed.id != from.id {
                self.stash_active_tab(from);
            }
            return self.restore_tab(&to);
        }
        Task::none()
    }

    /// Bring back the most recently closed Tab at the position it was closed
    /// from, on the page it was on. Its parked state went with it, so it
    /// opens fresh there. Tabs since opened again, or whose team, project or
    /// Dashboard is gone, are skipped.
    fn reopen_closed_tab(&mut self) -> Task<Message> {
        self.ensure_tab_set();
        while let Some(closed) = self.closed_tabs.pop() {
            let Some(set) = self.tab_set.as_ref() else {
                return Task::none();
            };
            if set.get(closed.tab.id).is_some()
                || !tab_subject_exists(&self.teams, &self.dashboards, &closed.tab.key)
            {
                continue;
            }
            let Some(set) = self.tab_set.as_mut() else {
                return Task::none();
            };
            let from = set.active().clone();
            set.reopen(closed.tab.clone(), closed.index);
            self.restored_pages.insert(closed.tab.id, closed.page);
            return self.apply_switch(Switch::Moved { from, to: closed.tab });
        }
        Task::none()
    }

    /// `tab_terminal_scope` for the open Tab `id`.
    pub(super) fn tab_terminal_scope_of(&self, id: TabId) -> Option<crate::terminal::Scope> {
        let set = self.tab_set.as_ref()?;
        let index = set.index_of(id)?;
        self.tab_terminal_scope(&set.tabs()[index].key, &self.tab_pages(set)[index])
    }

    /// The Terminal strip that belongs to a Tab on `key` and `page`, the one
    /// closing it kills: a team's strip, or the project's while the Tab is on
    /// a project. Cross-team Tabs have none. (JRST-562 gives Tabs their own.)
    pub(super) fn tab_terminal_scope(&self, key: &TabKey, page: &Page) -> Option<crate::terminal::Scope> {
        let project = match page {
            Page::Project(id) => Some(id.as_str()),
            _ => None,
        };
        tab_state::panel_scope(key, project)
    }

    /// Leave the open issue for `view`, the page it was opened from, on
    /// `team` (the Tab may have moved to the issue's team since). One level:
    /// opening issue B from issue A comes back here, not to A.
    fn back_to_page(&mut self, view: View, team: Option<String>) -> Task<Message> {
        self.commit_issue_detail();
        self.issue_detail = None;
        if let Some(team) = team.filter(|t| {
            self.selected_team_id.as_deref() != Some(t.as_str()) && self.teams.iter().any(|x| x.id == *t)
        }) {
            self.selected_team_id = Some(team);
            self.focused_lane = 0;
            self.focused_issue = 0;
            self.reload_data();
        }
        self.switch_view(view);
        self.restore_project_detail();
        self.restore_scroll()
    }

    /// Close the Tabs whose team, project or Dashboard a pull removed. An
    /// archived team still exists, so it keeps its Tab. Run after the mirror
    /// is reloaded. When the active Tab goes, a neighbour (or the Home page)
    /// takes over and its parked state is restored.
    pub(super) fn close_removed_tabs(&mut self) -> Task<Message> {
        let home = self.home_tab_key();
        let Some(set) = self.tab_set.as_mut() else {
            return Task::none();
        };
        let (teams, dashboards, terminals) = (&self.teams, &self.dashboards, &self.terminals);
        let pruned = set.prune(
            |key| tab_subject_exists(teams, dashboards, key),
            // A removed team with Terminals keeps its Tab (JRST-421).
            |key| tab_state::keeps_removed_team(key, |team| terminals.has_terminals(team)),
            &home,
        );
        let active = set.active().clone();
        for tab in &pruned.closed {
            if let Some(draft) = self.parked_tabs.forget(tab.id).and_then(|p| p.comment_draft) {
                self.drop_drafts(&draft.owner_ids());
            }
        }
        let mut task = Task::none();
        if pruned.active_changed {
            // The removed Tab's live state goes with it; edits can't commit to a
            // row that no longer exists.
            self.discard_live_composers();
            task = self.restore_tab(&active);
        }
        self.hold_removed_team_tab();
        task
    }

    /// Whether the active Tab is a team's that is no longer in the local
    /// mirror, kept for its Terminals. It shows a notice and the panel only.
    pub(super) fn removed_team_tab(&self) -> bool {
        matches!(self.active_tab_key(), Some(TabKey::Team(id)) if !self.teams.iter().any(|t| t.id == *id))
    }

    /// A kept removed team's Tab stays on that team: `leave_deleted_teams`
    /// and `reload_data` pick another team when the selected one goes, which
    /// would put that team's data under this Tab.
    fn hold_removed_team_tab(&mut self) {
        let Some(TabKey::Team(id)) = self.active_tab_key().cloned() else {
            return;
        };
        if self.removed_team_tab() {
            self.selected_team_id = Some(id);
            self.view = View::Board;
            self.open_view = None;
            self.issue_detail = None;
            self.reload_data();
        }
    }

    /// The Tab the Home page opens, or `None` when it doesn't resolve.
    fn resolved_home_key(&self) -> Option<TabKey> {
        use crate::db::home_page::{launch_target, LaunchTarget};
        let launch = launch_target(
            self.home_page.as_ref(),
            &self.teams,
            &self.saved_views,
            &self.dashboards,
        );
        match launch {
            LaunchTarget::Team(id) => Some(TabKey::Team(id)),
            LaunchTarget::View { team_id, .. } => Some(TabKey::Team(team_id)),
            LaunchTarget::Dashboard(id) => Some(TabKey::Dashboard(id)),
            LaunchTarget::Default => None,
        }
    }

    /// The Tab shown when nothing else decides: the first team's, else My Issues.
    fn fallback_tab_key(&self) -> TabKey {
        self.teams
            .iter()
            .find(|t| t.archived_at.is_none())
            .or_else(|| self.teams.first())
            .map(|t| t.id.clone())
            .map_or(TabKey::MyIssues, TabKey::Team)
    }

    /// The Tab the Home page opens, falling back to the first team's.
    fn home_tab_key(&self) -> TabKey {
        self.resolved_home_key().unwrap_or_else(|| self.fallback_tab_key())
    }

    /// Write the open Tabs to the local database when they changed since the
    /// last write, so a relaunch can bring them back. Local only: nothing is
    /// queued for Data sync.
    pub(super) fn save_tabs(&mut self) {
        let Some(set) = self.tab_set.clone() else {
            return;
        };
        let pages = self.tab_pages(&set);
        if self.saved_tabs.as_ref().is_some_and(|(s, p)| *s == set && *p == pages) {
            return;
        }
        let conn = self.db();
        if crate::db::open_tabs::save(&conn, &set, &pages).is_ok() {
            self.saved_tabs = Some((set, pages));
            // A Tab may be on another team's project: its label needs the name.
            self.reload_tab_projects(&conn);
        }
    }

    /// The page each Tab would return to on relaunch, in bar order. The
    /// active Tab reads the live view; a parked one its parked view; a Tab
    /// restored but not focused yet keeps the page it was stored with.
    fn tab_pages(&self, set: &TabSet) -> Vec<Page> {
        set.tabs()
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                if i == set.active_index() {
                    tab_state::stored_page(&tab.key, &self.view, self.open_view.as_ref())
                } else if let Some(p) = self.parked_tabs.get(tab.id) {
                    tab_state::stored_page(&tab.key, &p.view, p.open_view.as_ref())
                } else {
                    self.restored_pages.get(&tab.id).cloned().unwrap_or(Page::Root)
                }
            })
            .collect()
    }

    /// Launch: restore the stored Tabs (those whose subject still exists),
    /// focus the Home page's Tab (opening it if absent) and make it live. With
    /// no teams yet there's nothing to show and no set is made. Returns the
    /// task that scrolls the view into place.
    pub(super) fn launch_tabs(&mut self) -> Task<Message> {
        if self.teams.is_empty() {
            return Task::none();
        }
        let conn = self.db();
        let fallback = self.fallback_tab_key();
        let stored = crate::db::open_tabs::load(&conn, &fallback).ok().flatten();
        let (stored_set, pages) = match stored {
            Some(s) => (Some(s.tabs), s.pages),
            None => (None, Default::default()),
        };
        let (teams, dashboards) = (&self.teams, &self.dashboards);
        let set = TabSet::for_launch(stored_set, self.resolved_home_key(), &fallback, |key| {
            tab_subject_exists(teams, dashboards, key)
        });
        let active = set.active().clone();
        let panels = crate::db::panel_states::load(&conn).unwrap_or_default();
        self.restored_panels = tab_state::launch_panels(panels, set.tabs(), &active);
        self.tab_set = Some(set);
        self.restored_pages = pages;
        self.restore_tab(&active)
    }

    /// The set starts with the selected team's Tab once a team exists.
    pub(super) fn ensure_tab_set(&mut self) {
        if self.tab_set.is_none() {
            if let Some(id) = self.selected_team_id.clone() {
                self.tab_set = Some(TabSet::new(TabKey::Team(id)));
            }
        }
    }

    /// Focus (or open) a team's Tab. Not navigation (that stays in the active
    /// Tab): only revealing a Terminal's Tab uses it, until JRST-562 gives
    /// Terminals a Tab. The task scrolls the restored Tab's views into place.
    pub(super) fn focus_team_tab(&mut self, team_id: &str) -> Task<Message> {
        self.ensure_tab_set();
        if let Some(set) = self.tab_set.as_mut() {
            let switch = tab_state::focus_team(set, team_id);
            return self.apply_switch(switch);
        }
        Task::none()
    }

    /// Navigation stays in the active Tab (ADR 0004), and the Tab follows
    /// where it went: after any message, a Tab that ended up on another team
    /// or a cross-team page takes that page as its key (same id, position,
    /// parked state and panel). Nothing opens or focuses another Tab.
    pub(super) fn follow_active_tab(&mut self) {
        let Some(set) = self.tab_set.as_ref() else {
            return;
        };
        let cross_origin = self.detail_from_my_issues
            || self.detail_from_inbox
            || self.detail_from_dashboard.is_some();
        let Some(key) = tab_state::follow_key(
            set.active_key(),
            &self.view,
            cross_origin,
            self.selected_team_id.as_deref(),
        ) else {
            return;
        };
        let id = set.active_id();
        if let Some(set) = self.tab_set.as_mut() {
            set.set_key(id, key);
        }
    }

    /// Open a new Tab on the selected team's Board and make it active: the
    /// explicit entry ("Open in new Tab", Cmd+click). The caller navigates
    /// the new Tab to wherever it was asked to go.
    pub(super) fn open_new_tab(&mut self) -> Task<Message> {
        self.ensure_tab_set();
        let team = self
            .selected_team_id
            .clone()
            .filter(|id| self.teams.iter().any(|t| t.id == *id))
            .or_else(|| super::default_team_id(&self.teams));
        let (Some(team), Some(set)) = (team, self.tab_set.as_mut()) else {
            return Task::none();
        };
        let from = set.active().clone();
        set.open_new(TabKey::Team(team));
        let to = set.active().clone();
        self.apply_switch(Switch::Moved { from, to })
    }

    /// What a click on `message` would open, when Cmd is held: the
    /// "Open in new Tab" target for it. A board card is resolved to its issue
    /// here, in the Tab it was clicked in, since its position means nothing
    /// in the new one.
    pub(super) fn new_tab_target_for_click(&mut self, message: &Message) -> Option<NewTabTarget> {
        match message {
            Message::SelectTeamRow(id) => Some(NewTabTarget::Team(id.clone())),
            Message::OpenProjectDetail(id) => Some(NewTabTarget::Project(id.clone())),
            Message::OpenIssueDetail(id) => Some(NewTabTarget::Issue(id.clone())),
            Message::CardPressed(lane, issue) => {
                self.focused_lane = *lane;
                self.focused_issue = *issue;
                self.clamp_focus();
                self.focused_issue().map(|i| NewTabTarget::Issue(i.id.clone()))
            }
            _ => None,
        }
    }

    /// Open a new Tab, then run `message` in it: where "Open in new Tab"
    /// takes the message that would navigate the active Tab there.
    pub(super) fn run_in_new_tab(&mut self, message: Message) -> Task<Message> {
        let open = self.open_new_tab();
        // The shortcut that asked for a new Tab is spent: the message
        // navigates, it doesn't open another.
        let held = std::mem::take(&mut self.modifiers);
        let go = self.update_inner(message);
        self.modifiers = held;
        Task::batch([open, go])
    }

    /// The team a team page asked for from a cross-team Tab goes to: the one
    /// last selected, else the first. `None` when the page is fine where it
    /// is (a team Tab, or not a team page).
    pub(super) fn team_for_navigation(&self, view: &View) -> Option<String> {
        let team_page = matches!(
            view,
            View::Board | View::ProjectList | View::Roadmap | View::RecurringIssues
        );
        if !team_page || !self.active_tab_key()?.is_cross_team() {
            return None;
        }
        self.selected_team_id
            .clone()
            .filter(|id| self.teams.iter().any(|t| t.id == *id))
            .or_else(|| super::default_team_id(&self.teams))
    }

    /// The team a team Tab shows; `None` on a cross-team Tab.
    pub(super) fn active_tab_team(&self) -> Option<String> {
        match self.active_tab_key()? {
            TabKey::Team(id) => Some(id.clone()),
            _ => None,
        }
    }

    /// The Terminal strip the active Tab shows (ADR 0003): a team Tab's
    /// team's own, or a project's while its page is open there. A cross-team
    /// Tab shows none, whatever page it is on (an issue opened there from
    /// another team included). Before the Tab set exists, the page decides.
    /// JRST-562 replaces this with the Tab's own Terminals.
    pub(super) fn panel_scope(&self) -> Option<crate::terminal::Scope> {
        match self.active_tab_key() {
            Some(key) => {
                let viewed_project = match &self.view {
                    View::ProjectDetail(id) => Some(id.as_str()),
                    _ => None,
                };
                tab_state::panel_scope(key, viewed_project)
            }
            None => crate::terminal::panel_scope(&self.view, self.selected_team_id.as_deref()),
        }
    }

    /// The active Tab's key, once the set exists.
    pub(super) fn active_tab_key(&self) -> Option<&TabKey> {
        self.tab_set.as_ref().map(|set| set.active_key())
    }

    /// The active Tab's id, once the set exists.
    #[allow(dead_code)] // for JRST-560..562
    pub(super) fn active_tab_id(&self) -> Option<TabId> {
        self.tab_set.as_ref().map(|set| set.active_id())
    }

    fn apply_switch(&mut self, switch: Switch) -> Task<Message> {
        let Switch::Moved { from, to } = switch else {
            return Task::none();
        };
        // Edits commit when leaving, as they do when navigating today.
        self.commit_issue_detail();
        self.commit_project_detail();
        self.stash_dashboard_session();
        self.stash_active_tab(from);
        self.restore_tab(&to)
    }

    /// Park the live per-Tab fields under `tab`'s id. Add new per-Tab fields here.
    pub(super) fn stash_active_tab(&mut self, tab: Tab) {
        let draft = self.take_comment_draft();
        let key_is_cross_team = tab.key.is_cross_team();
        let view = tab_state::parked_view(&tab.key, self.view.clone());
        self.parked_tabs.save(
            tab.id,
            ParkedTab {
                scroll_state: self.scroll_state.clone(),
                search_query: self.search_query.clone(),
                search_view: self.search_view.clone(),
                focused_lane: self.focused_lane,
                focused_issue: self.focused_issue,
                collapsed_sections: self.collapsed_sections.clone(),
                open_view: self.open_view.clone(),
                detail_from: DetailFrom {
                    my_issues: self.detail_from_my_issues,
                    inbox: self.detail_from_inbox,
                    dashboard: self.detail_from_dashboard.clone(),
                    page: self.detail_from_page.clone(),
                    page_team: self.detail_from_page_team.clone(),
                },
                // A cross-team Tab has no panel to park.
                panel: (!key_is_cross_team).then(|| self.terminals.stored_panel()),
                map: tab_state::MapState {
                    map_return: self.map_return.take(),
                    flipped: std::mem::take(&mut self.map_flipped),
                },
                ..ParkedTab::new(view, self.selected_team_id.clone())
                    .with_comment_draft(self.view.clone(), draft)
            },
        );
    }

    /// Lift the open detail's comment draft out of the live state, dropping the
    /// detail so its staged files aren't cancelled with it. `None` (and nothing
    /// touched) when there's no draft worth parking.
    fn take_comment_draft(&mut self) -> Option<CommentDraft> {
        let draft = match &self.view {
            View::IssueDetail(id) => self.issue_detail.as_ref().filter(|d| d.issue_id == *id).map(|d| {
                (&d.comment_composer, d.reply_to.clone(), &d.reply_composer, &d.composer_files)
            }),
            View::ProjectDetail(id) => {
                self.project_detail.as_ref().filter(|d| d.project_id == *id).map(|d| {
                    (&d.comment_composer, d.reply_to.clone(), &d.reply_composer, &d.composer_files)
                })
            }
            _ => None,
        }
        .map(|(comment, reply_to, reply, files)| CommentDraft {
            owner: self.view.clone(),
            comment: comment.text().trim_end_matches('\n').to_string(),
            reply_to,
            reply: reply.text().trim_end_matches('\n').to_string(),
            comment_id: files.comment_id.clone(),
            reply_id: files.reply_id.clone(),
            files: files.files.clone(),
        })
        .filter(CommentDraft::has_content)?;
        self.issue_detail = None;
        self.project_detail = None;
        Some(draft)
    }

    /// Cancel the live detail's unsent staged files and drop it: used when its
    /// Tab closes, so nothing is parked.
    fn discard_live_composers(&mut self) {
        let mut ids = Vec::new();
        if let Some(d) = self.issue_detail.take() {
            ids.extend([d.composer_files.comment_id, d.composer_files.reply_id]);
        }
        if let Some(d) = self.project_detail.take() {
            ids.extend([d.composer_files.comment_id, d.composer_files.reply_id]);
        }
        if !ids.is_empty() {
            self.drop_drafts(&ids);
        }
    }

    /// Rebuild the detail page a parked draft was typed on and put the draft
    /// back. When the issue or project is gone the draft is discarded and the
    /// Tab falls back to its root page.
    fn restore_comment_draft(&mut self, draft: CommentDraft, key: &TabKey) {
        use crate::undo_editor::UndoableContent as Content;
        let conn = self.db();
        let files = crate::views::issue_detail::ComposerFiles {
            comment_id: draft.comment_id.clone(),
            files: draft.files.clone(),
            reply_id: draft.reply_id.clone(),
        };
        match draft.owner.clone() {
            View::IssueDetail(id) => if let Ok(Some(issue)) = queries::get_issue(&conn, &id) {
                let mut d = crate::views::issue_detail::IssueDetailState::from_issue(&issue);
                d.comment_composer = Content::with_text(&draft.comment);
                d.reply_to = draft.reply_to;
                d.reply_composer = Content::with_text(&draft.reply);
                d.composer_files = files;
                self.issue_detail = Some(d);
                self.load_detail_dependencies(&conn);
                self.reload_detail_origin(&conn);
                return;
            },
            View::ProjectDetail(id) => if let Ok(Some(project)) = queries::get_project(&conn, &id) {
                let mut d = crate::views::project_detail::ProjectDetailState::from_project(&project);
                d.comment_composer = Content::with_text(&draft.comment);
                d.reply_to = draft.reply_to;
                d.reply_composer = Content::with_text(&draft.reply);
                d.composer_files = files;
                self.project_detail = Some(d);
                self.view = View::ProjectDetail(id);
                self.load_detail_dependencies(&conn);
                return;
            },
            _ => {}
        }
        self.view = tab_state::root_view(key);
        self.drop_drafts(&draft.owner_ids());
    }

    /// Make `tab` live: apply its parked fields (or defaults on first
    /// focus), then reload data from the local database. Per-Tab fields that
    /// aren't parked yet are reset so they can't leak between Tabs. Add new
    /// per-Tab fields here.
    ///
    /// The returned task scrolls every scrollable the restored view shows to
    /// the Tab's offset (see `tab_state::scroll_keys`).
    pub(super) fn restore_tab(&mut self, tab: &Tab) -> Task<Message> {
        let key = &tab.key;
        let parked = self.parked_tabs.take(tab.id);
        // A Tab restored at launch returns to its stored page on first focus.
        let restored = self.restored_pages.remove(&tab.id).filter(|_| parked.is_none());
        // A Tab restored at launch returns to its stored panel on first focus.
        let restored_panel = self.restored_panels.remove(&tab.id);
        let (view, team, scroll_state, search, focus, collapsed, open_view, draft, detail_from, panel, map) = match parked {
            Some(p) => (
                p.view,
                p.selected_team_id,
                p.scroll_state,
                (p.search_query, p.search_view),
                (p.focused_lane, p.focused_issue),
                p.collapsed_sections,
                p.open_view,
                p.comment_draft,
                p.detail_from,
                p.panel,
                p.map,
            ),
            None => (
                restored.as_ref().map_or_else(
                    || tab_state::root_view(key),
                    |page| tab_state::page_view(key, page),
                ),
                match key {
                    TabKey::Team(id) => Some(id.clone()),
                    _ => self.selected_team_id.clone(),
                },
                Default::default(),
                (String::new(), View::Board),
                (0, 0),
                Default::default(),
                None,
                None,
                DetailFrom::default(),
                restored_panel,
                Default::default(),
            ),
        };
        // An issue deleted while the Tab was parked: show the Tab's root page,
        // and drop what belonged to the issue (its Back origin, a draft).
        let (view, gone) = {
            let conn = self.db();
            tab_state::resolve_parked(key, view, |id| {
                matches!(queries::get_issue(&conn, id), Ok(Some(_)))
                    || matches!(queries::get_project(&conn, id), Ok(Some(_)))
            })
        };
        let (detail_from, draft) = if gone {
            if let Some(draft) = &draft {
                self.drop_drafts(&draft.owner_ids());
            }
            (DetailFrom::default(), None)
        } else {
            (detail_from, draft)
        };
        self.scroll_state = scroll_state;
        (self.search_query, self.search_view) = search;
        self.open_view = open_view;
        self.detail_from_my_issues = detail_from.my_issues;
        self.detail_from_inbox = detail_from.inbox;
        self.detail_from_dashboard = detail_from.dashboard;
        self.detail_from_page = detail_from.page;
        self.detail_from_page_team = detail_from.page_team;
        self.issue_detail = None;
        self.project_detail = None;
        self.dashboard_menu = None;
        self.composer_focused = false;
        (self.focused_lane, self.focused_issue) = focus;
        self.collapsed_sections = collapsed;
        self.selected_team_id = team;
        let map = map.for_view(&view);
        self.map_return = map.map_return;
        self.map_flipped = map.flipped;
        // The project map's cards are rebuilt by the reload below.
        self.project_map = None;
        self.view = view;
        // A Tab never shown, or a cross-team one, has the default hidden panel.
        self.terminals.restore_panel(&panel.unwrap_or_default());
        self.reload_data();
        if self.view == View::Inbox {
            self.reload_inbox();
        }
        if self.view == View::RecurringIssues {
            let conn = self.db();
            self.reload_recurring(&conn);
        }
        if let Some(draft) = draft {
            self.restore_comment_draft(draft, key);
        }
        if let View::IssueDetail(id) = self.view.clone() {
            if self.issue_detail.as_ref().is_none_or(|d| d.issue_id != id) {
                self.restore_issue_detail(&id, key);
            }
        }
        // Parked focus may point past rows that went away.
        if matches!(self.view, View::Board | View::MyIssues) {
            self.clamp_focus();
        }
        self.restore_dashboard_session();
        self.restore_project_detail();
        self.focus_sidebar_on_active_team();
        // A Saved view reopens fresh: Modified changes aren't restored. A
        // view deleted meanwhile leaves the Tab on its board.
        let opened = match restored {
            Some(Page::SavedView(id)) => self.update_inner(Message::OpenSavedView(id)),
            _ => Task::none(),
        };
        Task::batch([self.restore_scroll(), opened])
    }

    /// Accordion the sidebar onto the active Tab's team: only that team's
    /// rows stay expanded, and only the group holding it stays open. A
    /// cross-team Tab leaves the sidebar alone.
    fn focus_sidebar_on_active_team(&mut self) {
        let Some(team_id) = self.active_tab_team() else {
            return;
        };
        if self.team_menu_open.as_deref().is_some_and(|id| id != team_id) {
            self.team_menu_open = None;
        }
        self.expanded_teams.clear();
        self.expanded_teams.insert(team_id.clone());

        let remote_id = self.teams.iter().find(|t| t.id == team_id).and_then(|t| t.remote_id);
        let Some(sidebar) = self.sidebar.as_ref() else {
            return;
        };
        // The first group listing the team claims it (as the layout does).
        let home = remote_id.and_then(|rid| {
            sidebar.groups.iter().find(|g| g.team_ids.contains(&rid)).map(|g| g.id.clone())
        });
        let changes: Vec<(String, bool)> = sidebar
            .groups
            .iter()
            .filter_map(|g| {
                let want = home.as_deref() != Some(g.id.as_str());
                (g.collapsed != want).then(|| (g.id.clone(), want))
            })
            .collect();
        if changes.is_empty() {
            return;
        }
        let conn = self.db();
        for (group_id, collapsed) in changes {
            // Same path as a manual toggle: pushed unless the token is read-only.
            if let Err(e) = crate::db::sidebar_layout::toggle_local(
                &conn,
                &group_id,
                collapsed,
                !self.sync_read_only,
            ) {
                eprintln!("[sidebar] collapse failed: {e}");
            }
        }
        self.sidebar = crate::db::sidebar_layout::load(&conn).unwrap_or_default();
    }

    /// A parked Tab's open issue: rebuild its buffers from the local
    /// database (edits were committed when the Tab was left).
    fn restore_issue_detail(&mut self, id: &str, key: &TabKey) {
        let conn = self.db();
        match queries::get_issue(&conn, id) {
            Ok(Some(issue)) => {
                self.issue_detail =
                    Some(crate::views::issue_detail::IssueDetailState::from_issue(&issue));
                self.load_detail_dependencies(&conn);
                self.reload_detail_origin(&conn);
            }
            _ => self.view = tab_state::root_view(key),
        }
    }

    /// A project Tab's root is the project page: rebuild its buffers from the
    /// reloaded project (they aren't parked; edits committed on leaving).
    pub(super) fn restore_project_detail(&mut self) {
        let View::ProjectDetail(id) = &self.view else {
            return;
        };
        // A restored comment draft already rebuilt the detail.
        if self.project_detail.as_ref().is_some_and(|d| d.project_id == *id) {
            return;
        }
        let Some(project) = self.projects.iter().find(|p| p.id == *id) else {
            return;
        };
        self.project_detail = Some(project_detail::ProjectDetailState::from_project(project));
        let conn = self.db();
        self.load_detail_dependencies(&conn);
    }

    /// Scroll the live view's scrollables to `scroll_state`. Widgets keep
    /// their offset across Tabs, so this runs on every switch, back to 0 for a
    /// view the Tab never scrolled.
    fn restore_scroll(&self) -> Task<Message> {
        let (list_mode, lanes) = match self.view {
            View::Board | View::MyIssues => (
                self.board_display().view_mode == crate::display::ViewMode::List,
                self.board_columns().len(),
            ),
            _ => (false, 0),
        };
        // Sub-group rows scroll as one two-way scrollable, in place of the
        // board and per-lane scrolls; one task restores both its offsets.
        if self.swimlanes_active() {
            return self.scroll_key_to(crate::scroll::ScrollKey::Swimlanes);
        }
        let keys = tab_state::scroll_keys(&self.view, list_mode, lanes);
        let tasks = tab_state::restore_offsets(&keys, &self.scroll_state)
            .into_iter()
            .map(|(k, offset)| k.scroll_to(offset));
        Task::batch(tasks)
    }

    /// Scroll the tab bar so the active Tab is in view, when the active Tab or
    /// the number of Tabs changed since `before` (index, count).
    pub(super) fn reveal_active_tab(&mut self, before: (usize, usize)) -> Task<Message> {
        use crate::views::tab_bar;
        let Some(set) = &self.tab_set else {
            return Task::none();
        };
        let now = (set.active_index(), set.tabs().len());
        if now == before {
            return Task::none();
        }
        let viewport = tab_bar::tab_viewport(self.window_width, tab_bar::bar_left(self.sidebar_width()));
        let w = tab_bar::tab_width(now.1, viewport);
        let x = tab_bar::reveal_offset(now.0, now.1, w, viewport, self.tab_bar_offset);
        self.tab_bar_offset = x;
        iced::widget::operation::scroll_to(
            tab_bar::scroll_id(),
            iced::widget::scrollable::AbsoluteOffset { x, y: 0.0 },
        )
    }

    /// Active index and Tab count, for `reveal_active_tab`.
    pub(super) fn tab_position(&self) -> (usize, usize) {
        self.tab_set
            .as_ref()
            .map_or((0, 0), |s| (s.active_index(), s.tabs().len()))
    }

    /// Per Tab in bar order, what the Terminals of its own strip wait on
    /// the person for. The active Tab shows none for the Terminals on screen
    /// (they lose theirs at `sync`).
    pub(super) fn tab_needs(&self) -> Vec<Option<crate::terminal::Need>> {
        let Some(set) = &self.tab_set else {
            return Vec::new();
        };
        let pages = self.tab_pages(set);
        set.tabs()
            .iter()
            .zip(&pages)
            .map(|(tab, page)| {
                self.tab_terminal_scope(&tab.key, page).and_then(|s| self.terminals.scope_need(&s))
            })
            .collect()
    }

    /// Per Tab, whether it has unread Notifications: only the Inbox Tab, while
    /// the unread count is above zero.
    pub(super) fn tab_unread(&self) -> Vec<bool> {
        let Some(set) = &self.tab_set else {
            return Vec::new();
        };
        set.tabs()
            .iter()
            .map(|tab| tab.key == TabKey::Inbox && self.notif_unread_count > 0)
            .collect()
    }

    /// Bar labels in order, with whether each is the active Tab.
    pub(super) fn tab_labels(&self) -> Vec<(String, bool)> {
        let Some(set) = &self.tab_set else {
            return Vec::new();
        };
        let pages = self.tab_pages(set);
        set.tabs()
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                let project = match &pages[i] {
                    Page::Project(id) => self
                        .projects
                        .iter()
                        .find(|p| p.id == *id)
                        .map(|p| p.name.clone())
                        .or_else(|| self.tab_projects.get(id).map(|(name, _)| name.clone())),
                    _ => None,
                };
                let label = tab_state::label(
                    &tab.key,
                    project.as_deref(),
                    |id| {
                        self.teams
                            .iter()
                            .find(|t| t.id == id)
                            .map(|t| (t.identifier.clone(), t.name.clone()))
                    },
                    |id| {
                        self.dashboards
                            .iter()
                            .find(|d| d.id == id)
                            .map(|d| d.name.clone())
                    },
                );
                (label, i == set.active_index())
            })
            .collect()
    }

    /// Re-read the name and team of every project a Tab is on, so a rename
    /// that arrived from Data sync shows from this reload on. Projects of
    /// other teams aren't in `projects`, so this asks the local database.
    pub(super) fn reload_tab_projects(&mut self, conn: &rusqlite::Connection) {
        self.tab_projects.clear();
        let Some(set) = &self.tab_set else {
            return;
        };
        for page in self.tab_pages(set) {
            if let Page::Project(id) = page {
                if let Ok(Some(p)) = queries::get_project(conn, &id) {
                    self.tab_projects.insert(id, (p.name, p.team_id));
                }
            }
        }
    }
}

/// Whether a removed team's Tab refuses this message. That Tab keeps only the
/// team's Terminals; its board is gone, so anything that creates, edits or
/// moves an issue or project, or steps through the board, would act on a team
/// that no longer exists (and could enqueue a write for it). Panel keys,
/// Terminal messages, Tab switching and a plain sync are untouched.
pub(super) fn blocked_on_removed_team(message: &Message) -> bool {
    matches!(
        message,
        Message::CreateIssue
            | Message::CreateSubIssue(_)
            | Message::EditFocusedIssue
            | Message::ConfirmDeleteFocusedIssue
            | Message::MoveIssueNextLane
            | Message::MoveIssuePrevLane
            | Message::MoveFocusedIssueToTeam
            | Message::SetFocusedPriority(_)
            | Message::FocusNextIssue
            | Message::FocusPrevIssue
            | Message::FocusNextLane
            | Message::FocusPrevLane
            | Message::ToggleViewMode
            | Message::ToggleFocusedSection
            | Message::CreateProject
            | Message::NewRecurringIssue
            | Message::OpenLabels
            | Message::OpenPropertyPicker(_)
            | Message::PropertyPickerChoose(_)
            | Message::PropertyPickerSubmit
    )
}

#[cfg(test)]
mod removed_team_guard {
    use super::*;
    use crate::terminal::TerminalMessage;

    #[test]
    fn board_and_issue_actions_are_blocked_on_a_removed_teams_tab() {
        for m in [
            Message::CreateIssue,
            Message::EditFocusedIssue,
            Message::ConfirmDeleteFocusedIssue,
            Message::MoveIssueNextLane,
            Message::MoveIssuePrevLane,
            Message::MoveFocusedIssueToTeam,
            Message::SetFocusedPriority(2),
            Message::FocusNextIssue,
            Message::FocusPrevLane,
            Message::CreateProject,
        ] {
            assert!(blocked_on_removed_team(&m), "{m:?}");
        }
    }

    #[test]
    fn terminal_actions_tab_switching_and_sync_still_work() {
        for m in [
            Message::Terminal(TerminalMessage::New),
            Message::Terminal(TerminalMessage::ToggleFocus),
            Message::Terminal(TerminalMessage::Close(crate::terminal::TerminalId(1))),
            Message::Tab(TabMessage::Focus(0)),
            Message::Tab(TabMessage::Close(0)),
            Message::SyncNow,
            Message::OpenCommandPalette,
            Message::CloseModal,
        ] {
            assert!(!blocked_on_removed_team(&m), "{m:?}");
        }
    }
}
