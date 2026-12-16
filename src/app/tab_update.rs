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
    /// Cmd+T: a new Tab on the active Tab's page, right after it.
    New,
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
    /// The Tab's Terminal panel when it closed (visible, layout, which
    /// Terminal is in which pane, by record key). `None` for a Tab that never
    /// showed one.
    pub panel: Option<crate::db::panel_states::StoredPanel>,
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
    teams: &[jait_core::models::Team],
    dashboards: &[crate::db::dashboards::Dashboard],
    key: &TabKey,
) -> bool {
    match key {
        TabKey::Team(id) => teams.iter().any(|t| t.id == *id),
        TabKey::Dashboard(id) => dashboards.iter().any(|d| d.id == *id),
        TabKey::MyIssues | TabKey::Inbox | TabKey::Settings | TabKey::SessionArchive | TabKey::Shortcuts => true,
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
            // With keyboard focus in the Claude panel, Cmd+W closes only the
            // panel (never its session, a Terminal or the Tab).
            TabMessage::CloseActive if self.terminals.claude_has_focus() => {
                return self.update(Message::Terminal(crate::terminal::TerminalMessage::CloseClaudePanel));
            }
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
            TabMessage::New => return self.open_new_tab(),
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
        let (span, left) = self.tab_span();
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
        let viewport = tab_bar::tab_viewport(span, left);
        let w = tab_bar::tab_width(count, viewport);
        let to = tab_bar::drop_index(x, left, self.tab_bar_offset, count, w);
        if set.move_tab(drag.index, to) {
            drag.index = to;
        }
    }

    /// Close the Tab at `index`. Closing the active Tab (or the last Tab,
    /// which becomes the Home page) restores the Tab that takes over;
    /// closing a background Tab only forgets its parked state, comment draft
    /// included (ADR 0001). The Tab's Terminals are killed with it; while one
    /// of them is busy, the Tab asks first unless `confirmed`.
    fn close_tab(&mut self, index: usize, confirmed: bool) -> Task<Message> {
        self.ensure_tab_set();
        let home = self.home_tab_key();
        let Some(tab) = self.tab_set.as_ref().and_then(|s| s.tabs().get(index)).cloned() else {
            return Task::none();
        };
        if !confirmed && !self.tab_busy_names(tab.id).is_empty() {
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
        // The panel as it was: the live one for the active Tab, else the one
        // parked with it. Taken before the shells stop (which remaps panes).
        let parked = self.parked_tabs.forget(closed.tab.id);
        let panel = if closed.tab.id == from.id {
            Some(self.terminals.stored_panel())
        } else {
            parked.as_ref().and_then(|p| p.panel.clone())
        };
        self.closed_tabs.retain(|c| c.tab.id != closed.tab.id);
        self.closed_tabs.push(ClosedTab { tab: closed.tab.clone(), index, page, panel });
        if self.closed_tabs.len() > CLOSED_TABS_KEPT {
            let evicted = self.closed_tabs.remove(0);
            self.terminals.forget_tab(evicted.tab.id);
        }
        // The closed Tab's comment draft goes with it, staged files included.
        if let Some(draft) = parked.and_then(|p| p.comment_draft) {
            self.drop_drafts(&draft.owner_ids());
        }
        // Shells stop; the records stay for Cmd+Shift+T.
        self.terminals.stop_tab(closed.tab.id);
        self.host_stop_tab(closed.tab.id);
        if closed.tab.id == from.id {
            self.discard_live_composers();
        }
        if let Some(to) = closed.to {
            // The closed Tab is gone, so its live state is dropped, not
            // stashed. Edits still commit, as on any switch.
            self.commit_issue_detail();
            self.commit_project_detail();
            self.stash_dashboard_session();
            if closed.tab.id != from.id {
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
    /// Cmd+T: open a Tab on the active Tab's current page, next to it. It has
    /// no parked state, so it starts with no panes and a hidden panel.
    pub(super) fn open_new_tab(&mut self) -> Task<Message> {
        self.ensure_tab_set();
        let Some(key) = self.active_tab_key().cloned() else {
            return Task::none();
        };
        let page = tab_state::stored_page(&key, &self.view, self.open_view.as_ref(), self.detail_from_page.as_ref());
        let Some(set) = self.tab_set.as_mut() else {
            return Task::none();
        };
        let from = set.active().clone();
        set.open_new_after_active(key);
        let to = set.active().clone();
        self.restored_pages.insert(to.id, page);
        self.apply_switch(Switch::Moved { from, to })
    }

    fn reopen_closed_tab(&mut self) -> Task<Message> {
        self.ensure_tab_set();
        while let Some(closed) = self.closed_tabs.pop() {
            let Some(set) = self.tab_set.as_ref() else {
                return Task::none();
            };
            let open = set.is_open(closed.tab.id);
            if open || !tab_subject_exists(&self.teams, &self.dashboards, &closed.tab.key) {
                // Its page is gone: it can't come back, so neither can its records.
                if !open {
                    self.terminals.forget_tab(closed.tab.id);
                }
                continue;
            }
            let Some(set) = self.tab_set.as_mut() else {
                return Task::none();
            };
            let from = set.active().clone();
            set.reopen(closed.tab.clone(), closed.index);
            self.restored_pages.insert(closed.tab.id, closed.page);
            // Its panel comes back as it was; its Terminals start when a pane
            // shows them, as after a relaunch.
            if let Some(panel) = closed.panel {
                self.restored_panels.insert(closed.tab.id, panel);
            }
            return self.apply_switch(Switch::Moved { from, to: closed.tab });
        }
        Task::none()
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

    /// Handle the Tabs whose team or Dashboard a pull removed. Such a Tab goes
    /// to the Home page and keeps its id, panel and Terminals (ADR 0004); only
    /// closing a Tab ends its Terminals. A Tab parked on a removed project
    /// shows its team's page when next focused (see resolve_parked). An
    /// archived team still exists, so it keeps its Tab. Run after the mirror
    /// is reloaded. When the active Tab moves, it is restored on its new page.
    pub(super) fn close_removed_tabs(&mut self) -> Task<Message> {
        let home = self.home_tab_key();
        let Some(set) = self.tab_set.as_mut() else {
            return Task::none();
        };
        let (teams, dashboards) = (&self.teams, &self.dashboards);
        let exists = |key: &TabKey| tab_subject_exists(teams, dashboards, key);
        let active_before = set.active_id();
        let rehomed = set.send_removed_home(exists, &home);
        let active = set.active().clone();
        for id in &rehomed {
            // The Tab is on the Home page now: what it parked for the removed
            // page isn't its own any more. Its panel stays.
            self.restored_pages.remove(id);
            if let Some(draft) = self.parked_tabs.forget(*id).and_then(|p| p.comment_draft) {
                self.drop_drafts(&draft.owner_ids());
            }
        }
        if rehomed.contains(&active_before) {
            // The removed page's live state goes with it; edits can't commit to a
            // row that no longer exists.
            self.discard_live_composers();
            return self.restore_tab(&active);
        }
        Task::none()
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
    ///
    /// Returns whether the stored Tabs are the current ones: false only when
    /// the write failed, so Terminal records wait (see
    /// `take_record_changes_if_tabs_saved`).
    pub(super) fn save_tabs(&mut self) -> bool {
        let Some(set) = self.tab_set.clone() else {
            return true;
        };
        let pages = self.tab_pages(&set);
        if self.saved_tabs.as_ref().is_some_and(|(s, p)| *s == set && *p == pages) {
            return true;
        }
        let conn = self.db();
        if crate::open_tabs_store::save(&conn, &set, &pages).is_ok() {
            self.saved_tabs = Some((set, pages));
            // A Tab may be on another team's project: its label needs the name.
            self.reload_tab_projects(&conn);
            true
        } else {
            false
        }
    }

    /// JRST-828: tell the Host the open Tabs (id, name, team, project) when
    /// they differ from what it was last told, and once on connect. Builds
    /// nothing while the link is down.
    pub(super) fn send_host_tabs(&mut self) {
        use crate::host_client::tabs;
        use jait_proto::control::Call;
        let up = self.host.is_up();
        let mut sync = std::mem::take(&mut self.host_tabs);
        let list = || {
            let Some(set) = &self.tab_set else {
                return Vec::new();
            };
            let pages = self.tab_pages(set);
            let labels = self.tab_labels();
            let facts = set.tabs().iter().zip(&pages).zip(&labels).map(|((tab, page), (name, _))| {
                let team = match &tab.key {
                    TabKey::Team(id) => Some(id.as_str()),
                    _ => None,
                };
                let project = match page {
                    Page::Project(id) => Some(id.as_str()),
                    _ => None,
                };
                let cwd = self.terminals.start_dir(team.unwrap_or(crate::terminal::Scope::NO_TEAM), project);
                tabs::TabFacts { id: tab.id.to_string(), name, team, project, cwd }
            });
            tabs::build(facts)
        };
        let next = sync.next(up, list);
        self.host_tabs = sync;
        if let Some(tabs) = next {
            self.host.handle().map(|h| h.call(Call::SetTabs { tabs }));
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
                    tab_state::stored_page(&tab.key, &self.view, self.open_view.as_ref(), self.detail_from_page.as_ref())
                } else if let Some(p) = self.parked_tabs.get(tab.id) {
                    tab_state::stored_page(&tab.key, &p.view, p.open_view.as_ref(), p.detail_from.page.as_ref())
                } else {
                    self.restored_pages.get(&tab.id).cloned().unwrap_or(Page::Root)
                }
            })
            .collect()
    }

    /// Launch: restore the stored Tabs (those whose subject still exists)
    /// with the last active one focused, or open the Home page's Tab on a
    /// first run, and make it live. With no teams yet there's nothing to show
    /// and no set is made. Returns the task that scrolls the view into place,
    /// and whether stored Tabs were restored (a relaunch).
    pub(super) fn launch_tabs(&mut self) -> (Task<Message>, bool) {
        if self.teams.is_empty() {
            return (Task::none(), false);
        }
        let conn = self.db();
        let fallback = self.fallback_tab_key();
        let stored = crate::open_tabs_store::load(&conn, &fallback).ok().flatten();
        let relaunch = stored.is_some();
        let (stored_set, pages) = match stored {
            Some(s) => (Some(s.tabs), s.pages),
            None => (None, Default::default()),
        };
        let stored_keys: std::collections::HashMap<_, _> = stored_set
            .iter()
            .flat_map(|s| s.tabs().iter().map(|t| (t.id, t.key.clone())))
            .collect();
        let (teams, dashboards) = (&self.teams, &self.dashboards);
        let set = TabSet::for_launch(stored_set, self.resolved_home_key(), &fallback, |key| {
            tab_subject_exists(teams, dashboards, key)
        });
        // A Tab sent Home no longer has the stored page of the removed one.
        let mut pages = pages;
        for tab in set.tabs() {
            if stored_keys.get(&tab.id).is_some_and(|k| *k != tab.key) {
                pages.remove(&tab.id);
            }
        }
        let active = set.active().clone();
        let panels = crate::db::panel_states::load(&conn).unwrap_or_default();
        self.restored_panels = tab_state::launch_panels(panels, set.tabs(), &active);
        self.tab_set = Some(set);
        self.restored_pages = pages;
        (self.restore_tab(&active), relaunch)
    }

    /// The set starts with the selected team's Tab once a team exists.
    /// Focus the Settings Tab, opening one at the end of the bar if none is.
    /// A newly opened one starts from the saved config; a focused one keeps
    /// what was typed in it. With no Tabs yet (nothing synced), the page shows
    /// in place.
    pub(super) fn open_settings_tab(&mut self) -> Task<Message> {
        self.ensure_tab_set();
        let open = self.tab_set.as_ref().is_some_and(|s| s.tabs().iter().any(|t| t.key == TabKey::Settings));
        if !open && self.view != View::Settings {
            self.settings_form = Some(crate::views::settings::SettingsFormState::from_config(&self.config));
            self.sync_devices_form();
        }
        let Some(set) = self.tab_set.as_mut() else {
            self.switch_view(View::Settings);
            return Task::none();
        };
        let from = set.active().clone();
        if from.key == TabKey::Settings {
            return Task::none();
        }
        set.open(TabKey::Settings);
        let to = set.active().clone();
        self.apply_switch(Switch::Moved { from, to })
    }

    /// Focus the Session archive Tab, opening one at the end of the bar if
    /// none is. With no Tabs yet, the page shows in place.
    pub(super) fn open_session_archive_tab(&mut self) -> Task<Message> {
        self.open_singleton_tab(TabKey::SessionArchive, View::SessionArchive)
    }

    /// Focus the Shortcuts Tab, opening one if none is.
    pub(super) fn open_shortcuts_tab(&mut self) -> Task<Message> {
        self.open_singleton_tab(TabKey::Shortcuts, View::Shortcuts)
    }

    /// Focus the Inbox Tab, opening one if none is, leaving the Tab you were
    /// on where it was (JRST-880). An Inbox Tab sitting on an issue opened
    /// from it goes back to the list. With no Tabs yet, the Inbox shows in
    /// place.
    pub(super) fn open_inbox_tab(&mut self) -> Task<Message> {
        let task = self.open_singleton_tab(TabKey::Inbox, View::Inbox);
        if self.view != View::Inbox {
            self.commit_issue_detail();
            self.commit_project_detail();
            self.detail_from_my_issues = false;
            self.detail_from_inbox = false;
            self.detail_from_dashboard = None;
            self.issue_detail = None;
            self.switch_view(View::Inbox);
        }
        task
    }

    fn open_singleton_tab(&mut self, key: TabKey, view: View) -> Task<Message> {
        self.ensure_tab_set();
        let Some(set) = self.tab_set.as_mut() else {
            self.switch_view(view);
            return Task::none();
        };
        let from = set.active().clone();
        if from.key == key {
            return Task::none();
        }
        set.open(key);
        let to = set.active().clone();
        self.apply_switch(Switch::Moved { from, to })
    }

    pub(super) fn ensure_tab_set(&mut self) {
        if self.tab_set.is_none() {
            if let Some(id) = self.selected_team_id.clone() {
                self.tab_set = Some(TabSet::new(TabKey::Team(id)));
            }
        }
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
        let team_changed = matches!(&key, TabKey::Team(_));
        if let Some(set) = self.tab_set.as_mut() {
            set.set_key(id, key);
        }
        // Moving onto another team focuses the sidebar there, as a Tab
        // switch does.
        if team_changed {
            self.focus_sidebar_on_active_team();
        }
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

    /// The panel the active Tab shows (ADR 0004): its own Terminals, on every
    /// page of the Tab, so moving between pages never changes them. The page
    /// only decides what a new Terminal gets: where it starts and its name.
    /// A cross-team page has the Tab's panel too, with no team. `None` before
    /// the Tab set exists.
    pub(super) fn panel_scope(&self) -> Option<crate::terminal::Scope> {
        let set = self.tab_set.as_ref()?;
        let key = set.active_key();
        let mut scope = tab_state::panel_scope(set.active_id(), key)?;
        // A Tab on a project's page starts its Terminals in the project's
        // folder. The page, not the view: an issue opened from the project,
        // or the project's dependency map, is still on the project's page
        // (the same rule `send_host_tabs` gives the Host for the phone).
        let page = tab_state::stored_page(key, &self.view, self.open_view.as_ref(), self.detail_from_page.as_ref());
        if let crate::tabs::Page::Project(project) = page {
            scope.project.get_or_insert(project);
        }
        Some(scope)
    }

    /// The active Tab's key, once the set exists.
    pub(super) fn active_tab_key(&self) -> Option<&TabKey> {
        self.tab_set.as_ref().map(|set| set.active_key())
    }

    /// The active Tab's id, once the set exists.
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
                panel: Some(self.terminals.stored_panel()),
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
            comment_tokens: files.comment_tokens.clone(),
            reply_tokens: files.reply_tokens.clone(),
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
            inline: Vec::new(),
            comment_tokens: draft.comment_tokens.clone(),
            reply_tokens: draft.reply_tokens.clone(),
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
        // A Tab never shown has the default hidden panel.
        let may_drop = crate::terminal::panel::may_drop_unknown(self.host.roster().is_loaded());
        self.terminals.restore_panel_when(&panel.unwrap_or_default(), may_drop);
        let archived = self.claude_sync();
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
        Task::batch([self.restore_scroll(), opened, archived])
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
    pub(super) fn restore_scroll(&self) -> Task<Message> {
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
        let (span, left) = self.tab_span();
        let viewport = tab_bar::tab_viewport(span, left);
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

    /// Per Tab in bar order, what its Terminals wait on
    /// the person for. The active Tab shows none for the Terminals on screen
    /// (they lose theirs at `sync`).
    pub(super) fn tab_needs(&self) -> Vec<Option<crate::terminal::Need>> {
        let Some(set) = &self.tab_set else {
            return Vec::new();
        };
        set.tabs()
            .iter()
            .map(|tab| self.terminals.tab_need(tab.id))
            .collect()
    }

    /// Every open Tab's id and bar label, in bar order (the "Move in" list's groups).
    pub(super) fn tab_titles(&self) -> Vec<(TabId, String)> {
        let Some(set) = &self.tab_set else {
            return Vec::new();
        };
        set.tabs().iter().map(|t| t.id).zip(self.tab_labels().into_iter().map(|(l, _)| l)).collect()
    }

    /// Per Tab in bar order, how many of its Terminals are Open.
    pub(super) fn tab_open_counts(&self) -> Vec<usize> {
        let Some(set) = &self.tab_set else {
            return Vec::new();
        };
        set.tabs().iter().map(|tab| self.terminals.tab_open_count(tab.id)).collect()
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
