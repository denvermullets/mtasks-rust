//! Plain data that crosses the Terminal API. The plain types the engine uses live in
//! `jait-term` and are re-exported here; this file keeps the app's own ids and scope.
use crate::tabs::TabId;

pub use jait_term::types::*;

/// Local id of one Terminal, unique for the life of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerminalId(pub u64);

/// The panel the active Tab shows (ADR 0004). `tab` owns the Terminals: the
/// strip is every Terminal started in it, on whatever page it is on now. `team`
/// and `project` are where the Tab is now, and only decide what a Terminal
/// started here gets: its starting folder (the project's, else the team's) and
/// its default name (the team's identifier). A Terminal keeps both when the
/// Tab moves on. Ids are local ids.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Scope {
    pub tab: TabId,
    pub team: String,
    pub project: Option<String>,
}

impl Scope {
    /// The team of a Tab on a cross-team page: none, so no folder and no team name.
    pub const NO_TEAM: &'static str = "";

    pub fn new(tab: TabId, team: impl Into<String>, project: Option<String>) -> Self {
        Scope { tab, team: team.into(), project }
    }

    /// Why the folder button is unavailable here: folders are per team, and a
    /// cross-team page has none. `None` where a folder can be set.
    pub fn folder_unavailable(&self) -> Option<&'static str> {
        (self.team == Self::NO_TEAM).then_some("Folders are set per team \u{2014} go to a team page")
    }
}

#[cfg(test)]
mod scope_folder_tests {
    use super::*;

    #[test]
    fn cross_team_scopes_say_why_the_folder_button_is_off() {
        let none = Scope::new(Scope::tab_n(1), Scope::NO_TEAM, None);
        assert_eq!(none.folder_unavailable(), Some("Folders are set per team \u{2014} go to a team page"));
        assert_eq!(Scope::team("a").folder_unavailable(), None);
        assert_eq!(Scope::project("a", "p").folder_unavailable(), None);
    }
}

#[cfg(test)]
impl Scope {
    /// The fixed Tab `n`, for tests.
    pub fn tab_n(n: u128) -> TabId {
        TabId::parse(&format!("{n:032x}")).unwrap()
    }

    /// Tab 1, on the team's page.
    pub fn team(team: impl Into<String>) -> Self {
        Scope::new(Self::tab_n(1), team, None)
    }

    /// Tab 1, on a project's page.
    pub fn project(team: impl Into<String>, project: impl Into<String>) -> Self {
        Scope::new(Self::tab_n(1), team, Some(project.into()))
    }
}
