//! A device asked for a new Tab (`Event::OpenTab`): open it like "Open in new
//! Tab" would, then tell the Host its id. Only the desktop makes Tabs (ADR
//! 0007); a phone asking is how it gets one for a project no Tab is on.
//!
//! Two steps, two messages: [`Message::HostOpenTab`] opens the Tab, and the
//! update that handles it sends the new Tab list (`set_tabs`) on its way out;
//! [`Message::HostTabOpened`] then answers, so the Host has the Tab stored
//! before the device hears its id.

use iced::Task;
use jait_core::models::Team;
use jait_proto::control::Call;

use super::tab_update::NewTabTarget;
use super::{App, Message};
use crate::host_client::TabRequest;

/// Where a request's Tab opens: a project's page, or else the team's Board.
/// `project` is the request's project as stored here (its id and team), or
/// `None` when the request named none. Teams match by key, case aside.
pub(super) fn target_for(
    teams: &[Team],
    team_key: &str,
    project_remote_id: Option<i64>,
    project: Option<(String, String)>,
) -> Result<NewTabTarget, String> {
    let team = teams.iter().find(|t| t.identifier.eq_ignore_ascii_case(team_key.trim()));
    match (project_remote_id, project) {
        // The project knows its own team, should the key be stale.
        (Some(_), Some((id, team_id))) if teams.iter().any(|t| t.id == team_id) => Ok(NewTabTarget::Project(id)),
        (Some(_), _) => Err("That project isn't on this Mac yet".to_string()),
        (None, _) => match team {
            Some(t) => Ok(NewTabTarget::Team(t.id.clone())),
            None => Err(format!("No team {team_key} on this Mac")),
        },
    }
}

impl App {
    /// The Host relayed new-Tab requests: handle each in its own update.
    pub(super) fn host_tab_requests(&mut self) -> Task<Message> {
        let asks = self.host.take_tab_requests();
        Task::batch(asks.into_iter().map(|r| Task::done(Message::HostOpenTab(r))))
    }

    /// Open the requested Tab (active, as "Open in new Tab" does) and answer
    /// once this update has sent the Tab list.
    pub(super) fn host_open_tab(&mut self, req: TabRequest) -> Task<Message> {
        let project = req.project_remote_id.and_then(|rid| {
            crate::db::queries::find_project_by_remote_id(&self.db(), rid).ok().flatten().map(|p| (p.id, p.team_id))
        });
        let target = match target_for(&self.teams, &req.team_key, req.project_remote_id, project) {
            Ok(t) => t,
            Err(why) => return self.host_tab_answer(req.request_id, Err(why)),
        };
        let before = self.active_tab_id();
        let open = self.update_inner(Message::OpenInNewTab(target));
        match self.active_tab_id().filter(|id| Some(*id) != before) {
            Some(tab) => Task::batch([open, Task::done(Message::HostTabOpened(req.request_id, Ok(tab.to_string())))]),
            None => Task::batch([open, self.host_tab_answer(req.request_id, Err("JAIT couldn't open the Tab".into()))]),
        }
    }

    /// Tell the Host how a request went. The Tab list went out at the end of
    /// the update that opened the Tab; sending it again here is a no-op then.
    pub(super) fn host_tab_answer(&mut self, request_id: String, answer: Result<String, String>) -> Task<Message> {
        self.send_host_tabs();
        let (tab_id, error) = match answer {
            Ok(tab) => (Some(tab), None),
            Err(why) => (None, Some(why)),
        };
        if let Some(h) = self.host.handle() {
            h.call(Call::TabOpened { request_id, tab_id, error });
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(id: &str, key: &str) -> Team {
        Team {
            id: id.into(),
            name: format!("Team {key}"),
            identifier: key.into(),
            remote_id: None,
            archived_at: None,
            role: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn a_team_key_opens_its_board_case_aside() {
        let teams = [team("t1", "JRAN"), team("t2", "JRST")];
        assert_eq!(target_for(&teams, "jrst", None, None), Ok(NewTabTarget::Team("t2".into())));
    }

    #[test]
    fn a_project_opens_its_page_even_under_another_key() {
        let teams = [team("t1", "JRAN"), team("t2", "JRST")];
        let got = target_for(&teams, "JRAN", Some(9), Some(("p9".into(), "t2".into())));
        assert_eq!(got, Ok(NewTabTarget::Project("p9".into())));
    }

    #[test]
    fn unknown_teams_and_projects_say_why() {
        let teams = [team("t1", "JRAN")];
        assert_eq!(target_for(&teams, "NOPE", None, None), Err("No team NOPE on this Mac".into()));
        assert!(target_for(&teams, "JRAN", Some(9), None).unwrap_err().contains("isn't on this Mac"));
    }
}
