//! Cmd+Left: walk the active Tab back through the places it has been
//! (JRST-894). The stack itself is `back_stack::BackStack`; this file
//! records moves and reopens a popped place through the same paths a click
//! takes.

use iced::Task;

use super::{App, Message, View};
use crate::db::queries;
use crate::back_stack::Location;
use crate::tab_state::DetailFrom;
use crate::tabs::TabId;

impl App {
    /// Where the active Tab is now.
    pub(super) fn nav_location(&self) -> Location {
        Location {
            view: self.view.clone(),
            team: self.selected_team_id.clone(),
            saved_view: self.open_view.as_ref().map(|v| v.view_id.clone()),
            from: DetailFrom {
                my_issues: self.detail_from_my_issues,
                inbox: self.detail_from_inbox,
                dashboard: self.detail_from_dashboard.clone(),
                page: self.detail_from_page.clone(),
                page_team: self.detail_from_page_team.clone(),
            },
        }
    }

    /// After a message: when the Tab it started in is still active and is
    /// somewhere else now, remember where it was. A Tab switch isn't a move.
    pub(super) fn record_navigation(&mut self, before: Option<(TabId, Location)>) {
        let Some((tab, before)) = before else { return };
        if self.active_tab_id() != Some(tab) {
            return;
        }
        let here = self.nav_location();
        if before.same_place(&here) {
            return;
        }
        self.back_stack.record(tab, before, &here);
        let Some(set) = self.tab_set.as_ref() else { return };
        self.back_stack.retain(|id| set.is_open(id));
    }

    /// Go back to the active Tab's previous place. Places that no longer
    /// exist (a deleted issue, a removed team) are skipped. Not under a modal
    /// or a form page, whose draft going elsewhere would drop.
    pub(super) fn navigate_back(&mut self) -> Task<Message> {
        if self.modal != super::Modal::None {
            return Task::none();
        }
        let Some(tab) = self.active_tab_id() else {
            return Task::none();
        };
        let here = self.nav_location();
        while let Some(loc) = self.back_stack.pop(tab, &here) {
            if let Some(task) = self.open_location(loc) {
                self.nav_went_back = true;
                return task;
            }
        }
        Task::none()
    }

    /// Reopen `loc`, or `None` (nothing changed) when it no longer exists.
    fn open_location(&mut self, loc: Location) -> Option<Task<Message>> {
        if let Some(team) = &loc.team {
            if !self.teams.iter().any(|t| t.id == *team) {
                return None;
            }
        }
        match loc.view.clone() {
            View::IssueDetail(id) => {
                let issue = queries::get_issue(&self.db(), &id).ok().flatten()?;
                self.enter_team(&issue.team_id);
                let task = self.open_issue_detail(&issue);
                self.set_detail_from(loc.from);
                Some(task)
            }
            View::ProjectDetail(id) => {
                let project = queries::get_project(&self.db(), &id).ok().flatten()?;
                self.enter_team(&project.team_id);
                Some(self.open_project_detail(&project))
            }
            View::DependencyMap { issue_id, tab, depth } => {
                let issue = queries::get_issue(&self.db(), &issue_id).ok().flatten()?;
                self.enter_team(&issue.team_id);
                let task = if matches!(self.view, View::DependencyMap { .. }) {
                    self.update_inner(Message::FocusDependencyMap(issue_id))
                } else {
                    self.update_inner(Message::OpenDependencyMap(issue_id))
                };
                if let View::DependencyMap { tab: t, depth: d, .. } = &mut self.view {
                    (*t, *d) = (tab, depth);
                }
                self.set_detail_from(loc.from);
                Some(task)
            }
            View::ProjectDependencyMap { project_id, active_only } => {
                let project = queries::get_project(&self.db(), &project_id).ok().flatten()?;
                self.enter_team(&project.team_id);
                self.commit_issue_detail();
                self.commit_project_detail();
                self.issue_detail = None;
                self.composer_focused = false;
                self.view = View::ProjectDependencyMap { project_id, active_only };
                self.load_project_scope(&self.db());
                self.refresh_project_map();
                Some(Task::none())
            }
            View::Dashboard(id) => {
                if !self.dashboards.iter().any(|d| d.id == id) {
                    return None;
                }
                Some(self.leave_detail_for(Message::NavigateToView(View::Dashboard(id))))
            }
            view @ (View::MyIssues | View::Inbox) => {
                Some(self.leave_detail_for(Message::NavigateToView(view)))
            }
            view @ (View::Board | View::ProjectList | View::Roadmap | View::RecurringIssues) => {
                let team = loc.team.or_else(|| self.selected_team_id.clone())?;
                let saved = loc.saved_view.filter(|id| {
                    matches!(view, View::Board)
                        && self.saved_views.values().flatten().any(|v| v.id == *id)
                });
                let message = match saved {
                    Some(id) => Message::OpenSavedView(id),
                    None => Message::SelectTeamView(team, view),
                };
                Some(self.leave_detail_for(message))
            }
            // Pages that are their own Tab: never left inside a Tab.
            View::Settings | View::SessionArchive | View::Shortcuts => None,
        }
    }

    /// Close the open detail and go to a page with `message`, then put its
    /// scroll back.
    fn leave_detail_for(&mut self, message: Message) -> Task<Message> {
        self.commit_issue_detail();
        self.issue_detail = None;
        let task = self.update_inner(message);
        Task::batch([task, self.restore_scroll()])
    }

    /// Select `team` with its data loaded, as opening an issue from a
    /// cross-team page does.
    fn enter_team(&mut self, team: &str) {
        if self.selected_team_id.as_deref() == Some(team) && !self.view.is_cross_team() {
            return;
        }
        self.commit_issue_detail();
        self.commit_project_detail();
        self.expanded_teams.insert(team.to_string());
        self.selected_team_id = Some(team.to_string());
        self.focused_lane = 0;
        self.focused_issue = 0;
        self.view = View::Board;
        self.reload_data();
    }

    fn set_detail_from(&mut self, from: DetailFrom) {
        self.detail_from_my_issues = from.my_issues;
        self.detail_from_inbox = from.inbox;
        self.detail_from_dashboard = from.dashboard;
        self.detail_from_page = from.page;
        self.detail_from_page_team = from.page_team;
    }
}
