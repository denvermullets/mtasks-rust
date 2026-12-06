//! Command palette logic with no rendering: the results function and the
//! palette's state (query, rows, highlight). The view only renders a
//! `PaletteState`, so this module is the main test seam. A new target kind
//! is a `PaletteNav` variant (plus its `label`) and a `push_*` function
//! called from `palette_results`.

use crate::app::View;
use crate::db::models::Team;
use crate::db::queries::{SearchableIssue, SearchableProject};
use crate::issue_match::IssueQuery;
use crate::terminal_list::{Dot, ProgramKind};

/// Where choosing a row goes; also says what kind of row it is.
#[derive(Debug, Clone, PartialEq)]
pub enum PaletteNav {
    /// Switch view for the current team (`Message::NavigateToView`).
    View(View),
    /// Open one of this team's pages (`Message::SelectTeamView(team_id, view)`):
    /// its Board for the team row, or a sub-page row (Projects, Roadmap, ...).
    Team { team_id: String, view: View },
    /// Open this issue's detail (`App::open_issue_detail`).
    Issue(String),
    /// Open a project's detail, switching to `team_id` first when needed.
    Project { project_id: String, team_id: String },
    /// Open a Saved view by local id, switching team when needed
    /// (`Message::OpenSavedView`).
    SavedView(String),
    /// Open a dashboard by local id (`Message::OpenDashboard`).
    Dashboard(String),
    /// Attach files to the open issue (`Message::PickAttachmentFiles`).
    AttachFiles,
    /// Open the open issue's dependency map (`Message::OpenDependencyMap`).
    OpenDependencyMap,
    /// Open the open project's dependency map (`Message::OpenProjectDependencyMap`).
    OpenProjectDependencyMap,
    /// Give the keyboard to the Terminal (`TerminalMessage::FocusTerminal`).
    FocusTerminal,
    /// Give the keyboard back to the app (`TerminalMessage::FocusApp`).
    FocusApp,
    /// Hide the Terminal panel (`TerminalMessage::Hide`).
    HidePanel,
    /// Reveal the top Terminal that Needs you
    /// (`Message::GoToNextNeedsYouTerminal`), as Cmd+P does.
    NextNeedsYouTerminal,
    /// Show or hide the issue or project page's Properties
    /// (`Message::ToggleProperties`).
    ToggleProperties,
    /// Switch the project page between always-stacked cards and side by side
    /// when roomy (`Message::ToggleProjectCardsStacked`).
    ToggleProjectCardsStacked,
    /// Split the focused Pane (`TerminalMessage::Split`), as the strip's
    /// split button does.
    SplitTerminal,
    /// Back to one Pane (`TerminalMessage::Unsplit`), as the strip menu's
    /// "Unsplit" does.
    UnsplitTerminal,
    /// Open or focus the Tab's following Claude pane
    /// (`TerminalMessage::ShowClaudePane`). `enabled` is false at four panes,
    /// where the row is listed but does nothing.
    ShowClaudePane { enabled: bool },
    /// Open a Claude pane pinned to this live session, split off the focused
    /// pane (`TerminalMessage::OpenPinnedClaudePane`). `enabled` is false at
    /// four panes, where the row is listed but does nothing.
    ClaudeSession { session_id: String, enabled: bool },
    /// A centre drop of this Terminal on the focused Pane
    /// (`TerminalMessage::ShowOnFocusedPane`).
    ShowTerminalHere(crate::terminal::TerminalId),
    /// Dock the Terminal panel on this edge (`Message::SetTerminalDock`).
    SetTerminalDock(crate::window_arrangement::Dock),
    /// Focus the open Tab at this position (`TabMessage::Focus`).
    Tab(usize),
    /// Open the Settings modal (`Message::OpenSettings`).
    Settings,
    /// Open or focus the Session archive Tab (`Message::OpenSessionArchive`).
    SessionArchive,
    /// Open or focus the Shortcuts Tab (`Message::OpenShortcuts`).
    Shortcuts,
    /// Open the changelog (`Message::OpenWhatsNew`).
    WhatsNew,
    /// Collapse or expand the teams sidebar (`Message::ToggleSidebar`).
    ToggleSidebar,
    /// Move the sidebar to this side (`Message::SettingsSidebarSideChanged`).
    MoveSidebar(crate::window_arrangement::SidebarSide),
    /// Check for a newer Release (`Message::UpdateCheckClicked`).
    CheckForUpdates,
    /// Restart now (`Message::RestartNowClicked`); offered only while an Update is ready.
    RestartToUpdate,
    /// Pick this Open Terminal (`App::reveal_terminal`): its Tab, then the
    /// Terminal. Opens no page, so "Open in new Tab" is a plain pick. The
    /// kind and dot are what the row draws.
    Terminal { id: crate::terminal::TerminalId, kind: ProgramKind, dot: Dot },
}

impl PaletteNav {
    /// Whether choosing this row goes to a page, which "Open in new Tab"
    /// (Cmd+T, Cmd+click) can open in a Tab of its own. Commands and
    /// focusing an open Tab don't.
    pub fn opens_page(&self) -> bool {
        matches!(
            self,
            PaletteNav::View(_)
                | PaletteNav::Team { .. }
                | PaletteNav::Issue(_)
                | PaletteNav::Project { .. }
                | PaletteNav::SavedView(_)
                | PaletteNav::Dashboard(_)
        )
    }

    /// The row is listed but can't be chosen (it says why in its secondary
    /// line): the view draws it muted and choosing it does nothing.
    pub fn is_disabled(&self) -> bool {
        matches!(
            self,
            PaletteNav::ShowClaudePane { enabled: false } | PaletteNav::ClaudeSession { enabled: false, .. }
        )
    }

    /// The kind label shown on a row, so rows can be scanned by kind.
    pub fn label(&self) -> &'static str {
        match self {
            PaletteNav::View(_) => "View",
            PaletteNav::Team { .. } => "Team",
            PaletteNav::Issue(_) => "Issue",
            PaletteNav::Project { .. } => "Project",
            PaletteNav::SavedView(_) => "View",
            PaletteNav::Dashboard(_) => "Dashboard",
            PaletteNav::AttachFiles
            | PaletteNav::OpenDependencyMap
            | PaletteNav::OpenProjectDependencyMap
            | PaletteNav::FocusTerminal
            | PaletteNav::FocusApp
            | PaletteNav::HidePanel
            | PaletteNav::NextNeedsYouTerminal
            | PaletteNav::ToggleProperties
            | PaletteNav::ToggleProjectCardsStacked
            | PaletteNav::SetTerminalDock(_)
            | PaletteNav::SplitTerminal
            | PaletteNav::UnsplitTerminal
            | PaletteNav::ShowClaudePane { .. }
            | PaletteNav::ClaudeSession { .. }
            | PaletteNav::ShowTerminalHere(_)
            | PaletteNav::Settings
            | PaletteNav::SessionArchive
            | PaletteNav::Shortcuts
            | PaletteNav::WhatsNew
            | PaletteNav::ToggleSidebar
            | PaletteNav::MoveSidebar(_)
            | PaletteNav::CheckForUpdates
            | PaletteNav::RestartToUpdate => "Command",
            PaletteNav::Tab(_) => "Tab",
            PaletteNav::Terminal { .. } => "Terminal",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PaletteRow {
    pub primary: String,
    pub secondary: String,
    pub nav: PaletteNav,
}

/// A Saved view as the palette searches it.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchableSavedView {
    pub id: String,
    pub team_id: String,
    pub team_name: String,
    pub name: String,
}

/// A dashboard as the palette searches it.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchableDashboard {
    pub id: String,
    pub name: String,
}

/// An open Tab as the palette searches it: its bar label, in bar order.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchableTab {
    pub label: String,
    pub active: bool,
}

/// An Open Terminal as the palette searches it: one sidebar row, minus the
/// focused Terminal.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchableTerminal {
    pub id: crate::terminal::TerminalId,
    pub name: String,
    pub tab_title: String,
    /// The row's middle text, as the sidebar shows it.
    pub middle: String,
    pub kind: ProgramKind,
    pub dot: Dot,
    /// Time in its bucket when the palette opened.
    pub age: std::time::Duration,
}

impl SearchableTerminal {
    fn needs_you(&self) -> bool {
        matches!(self.dot, Dot::NeedsYou | Dot::NeedsYouError)
    }

    /// `Tab \u{b7} middle \u{b7} 2m`, like the sidebar row's second line.
    fn secondary(&self) -> String {
        let age = crate::terminal::age::compact_age(self.age);
        let parts = [self.tab_title.trim(), self.middle.trim(), age.as_str()];
        parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" \u{b7} ")
    }
}

/// Where the keyboard is, as far as the focus commands care.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TerminalFocus {
    /// This page has no panel (a cross-team page): no focus commands.
    #[default]
    Unavailable,
    /// The app has the keyboard; a Terminal can take it.
    App,
    /// A Terminal has the keyboard (the palette opened over it).
    Terminal,
}

/// Local data the palette searches, owned so `PaletteState` can keep it and
/// recompute rows on every keystroke. Issues and projects of archived teams,
/// and those teams themselves, are already left out when this is loaded.
/// Whether the "Show Claude pane" command is offered, and can run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClaudePaneCommand {
    /// No Terminal panel on screen: not offered.
    #[default]
    Hidden,
    Available,
    /// Four panes and no following Claude pane to focus: listed, disabled.
    FourPanes,
}

/// A live Claude session as the palette searches it.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchableSession {
    pub session_id: String,
    pub title: String,
    pub folder: Option<String>,
    /// The Terminal's name, or "outside".
    pub place: String,
    pub status: String,
    pub group: SessionGroup,
}

/// Where a live session runs, from the active Tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionGroup {
    ThisTab,
    OtherTabs,
    Outside,
}

impl SessionGroup {
    fn label(self) -> &'static str {
        match self {
            SessionGroup::ThisTab => "This tab",
            SessionGroup::OtherTabs => "Other tabs",
            SessionGroup::Outside => "Outside the app",
        }
    }
}

/// The palette's rows for live Claude sessions: this tab's first, then other
/// tabs', then outside the app. Typed for (an empty search lists none, so the
/// palette doesn't fill up). Disabled at four panes with the usual reason;
/// none while the panel isn't showing.
pub fn claude_session_rows(needle: &str, data: &PaletteData) -> Vec<PaletteRow> {
    if !data.terminal_panel_showing || needle.is_empty() {
        return Vec::new();
    }
    let enabled = data.terminal_pane_count < crate::terminal::pane_tree::MAX_PANES;
    let mut rows = Vec::new();
    for group in [SessionGroup::ThisTab, SessionGroup::OtherTabs, SessionGroup::Outside] {
        for s in data.claude_sessions.iter().filter(|s| s.group == group) {
            let haystack = format!("claude {} {} {}", s.title, s.folder.as_deref().unwrap_or(""), s.place);
            if !name_matches(needle, &haystack) {
                continue;
            }
            let detail = [Some(group.label()), Some(s.place.as_str()), Some(s.status.as_str()), s.folder.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" \u{b7} ");
            rows.push(PaletteRow {
                primary: format!("Claude: {}", s.title),
                secondary: if enabled {
                    detail
                } else {
                    crate::terminal::pane_tree::DropRefusal::FourPanes.reason().to_string()
                },
                nav: PaletteNav::ClaudeSession { session_id: s.session_id.clone(), enabled },
            });
        }
    }
    rows
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaletteData {
    /// Live Claude sessions (see `claude_session_rows`).
    pub claude_sessions: Vec<SearchableSession>,
    pub issues: Vec<SearchableIssue>,
    /// The selected team; its issues rank first. `None` ranks none first.
    pub current_team_id: Option<String>,
    pub teams: Vec<Team>,
    pub projects: Vec<SearchableProject>,
    pub saved_views: Vec<SearchableSavedView>,
    pub dashboards: Vec<SearchableDashboard>,
    /// Open Tabs in bar order; the position is what choosing a row focuses.
    pub tabs: Vec<SearchableTab>,
    /// An issue detail is open, so issue-only commands are offered.
    pub on_issue_detail: bool,
    /// A project page is open, so its properties toggle is offered.
    pub on_project_detail: bool,
    pub terminal_focus: TerminalFocus,
    /// The Terminal panel is on screen, so it can be hidden.
    pub terminal_panel_showing: bool,
    /// Panes in the showing panel, empty ones included (0 while it is hidden).
    pub terminal_pane_count: usize,
    /// What "Show Claude pane" can do right now.
    pub claude_pane: ClaudePaneCommand,
    /// This Tab's Terminals (name, in strip order) the focused Pane isn't
    /// showing; empty while the panel is hidden.
    pub other_terminals: Vec<(crate::terminal::TerminalId, String)>,
    /// Every Open Terminal but the focused one, in sidebar order (Tab bar
    /// order, then strip order).
    pub terminals: Vec<SearchableTerminal>,
    /// The project page stacks its cards at every width.
    pub project_cards_stacked: bool,
    /// Where the Terminal panel is docked.
    pub terminal_dock: crate::window_arrangement::Dock,
    /// Which side the sidebar is on, so its move row names the other one.
    pub sidebar_side: crate::window_arrangement::SidebarSide,
    /// A Staged update is ready to install (`UpdaterView.ready`).
    pub update_ready: bool,
    /// Some Terminal Needs you, so "Go to next Terminal that Needs you" is offered.
    pub terminal_needs_you: bool,
}

/// Most rows the palette ever shows.
pub const MAX_ROWS: usize = 20;

/// Ordered palette rows for `query`, capped at `MAX_ROWS`. An empty (or
/// blank) query lists every navigation target.
pub fn palette_results(query: &str, data: &PaletteData) -> Vec<PaletteRow> {
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    // A typed query that names a team ranks the team (and its pages) above
    // issues whose titles merely contain it. The empty palette keeps views
    // first.
    if needle.is_empty() {
        // Cmd+K then Enter goes to whatever waits on the person.
        push_terminals(&needle, data, &mut rows);
    } else {
        push_teams(&needle, data, &mut rows);
    }
    push_issues(query, data, &mut rows);
    if !needle.is_empty() {
        push_terminals(&needle, data, &mut rows);
    }
    push_commands(&needle, data, &mut rows);
    push_tabs(&needle, data, &mut rows);
    push_views(&needle, data, &mut rows);
    if needle.is_empty() {
        push_teams(&needle, data, &mut rows);
    }
    push_projects(&needle, data, &mut rows);
    push_saved_views(&needle, data, &mut rows);
    push_dashboards(&needle, data, &mut rows);
    // After ordering, so the best matches survive.
    rows.truncate(MAX_ROWS);
    rows
}

/// An open palette: the query, its rows and the highlighted row.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteState {
    pub query: String,
    pub rows: Vec<PaletteRow>,
    /// Index of the highlighted row; always 0 when there are no rows.
    pub selected: usize,
    data: PaletteData,
}

impl PaletteState {
    pub fn new(data: PaletteData) -> Self {
        let mut state = PaletteState {
            query: String::new(),
            rows: Vec::new(),
            data,
            selected: 0,
        };
        state.set_query(String::new());
        state
    }

    /// Store the query and recompute the rows.
    pub fn set_query(&mut self, query: String) {
        self.rows = palette_results(&query, &self.data);
        self.query = query;
        self.selected = 0;
    }

    /// Move the highlight by `delta` rows, wrapping at both ends.
    pub fn move_selection(&mut self, delta: i32) {
        let n = self.rows.len() as i32;
        if n > 0 {
            self.selected = (self.selected as i32 + delta).rem_euclid(n) as usize;
        }
    }

    /// Where Enter goes: the highlighted row's target, if any.
    pub fn chosen(&self) -> Option<PaletteNav> {
        self.rows.get(self.selected).map(|r| r.nav.clone())
    }
}

/// Case-insensitive substring match; `needle` is already trimmed and lowercased.
fn name_matches(needle: &str, name: &str) -> bool {
    name.to_lowercase().contains(needle)
}

/// Issues from every team matching `query` via the shared matcher. The
/// current team's come first; within a team the highest number first, with
/// unsynced (no number) issues after the numbered ones.
fn push_issues(query: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    let query = IssueQuery::parse(query);
    let mut found: Vec<&SearchableIssue> = data
        .issues
        .iter()
        .filter(|s| query.matches(&s.issue, &s.team_identifier))
        .collect();
    // Stable: ties (e.g. several unnumbered issues) keep their input order.
    found.sort_by_key(|s| {
        let other_team = data.current_team_id.as_deref() != Some(s.issue.team_id.as_str());
        (other_team, std::cmp::Reverse(s.issue.team_number))
    });
    for s in found {
        let number = s
            .issue
            .team_number
            .map_or_else(|| "\u{2014}".to_string(), |n| n.to_string());
        rows.push(PaletteRow {
            primary: format!("{}-{number}", s.team_identifier),
            secondary: format!("{} \u{b7} {}", s.issue.title, s.team_name),
            nav: PaletteNav::Issue(s.issue.id.clone()),
        });
    }
}

/// Terminal rows in sidebar order. The empty palette lists only those that
/// Need you; a typed query matches any Open Terminal by name, visible middle
/// text or Tab title.
fn push_terminals(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    for t in &data.terminals {
        let wanted = if needle.is_empty() {
            t.needs_you()
        } else {
            [&t.name, &t.middle, &t.tab_title].iter().any(|f| name_matches(needle, f))
        };
        if wanted {
            rows.push(PaletteRow {
                primary: t.name.clone(),
                secondary: t.secondary(),
                nav: PaletteNav::Terminal { id: t.id, kind: t.kind, dot: t.dot },
            });
        }
    }
}

fn push_commands(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    if data.on_issue_detail && name_matches(needle, "Attach file") {
        rows.push(PaletteRow {
            primary: "Attach file".to_string(),
            secondary: "Shortcut: a".to_string(),
            nav: PaletteNav::AttachFiles,
        });
    }
    if data.on_issue_detail && name_matches(needle, "Open dependency map") {
        rows.push(PaletteRow {
            primary: "Open dependency map".to_string(),
            secondary: "Blockers and sub-issues around this issue".to_string(),
            nav: PaletteNav::OpenDependencyMap,
        });
    }
    if data.on_project_detail && name_matches(needle, "Open project dependency map") {
        rows.push(PaletteRow {
            primary: "Open project dependency map".to_string(),
            secondary: "Blockers across this project's issues".to_string(),
            nav: PaletteNav::OpenProjectDependencyMap,
        });
    }
    let properties = if data.on_project_detail {
        Some("Toggle project properties")
    } else if data.on_issue_detail {
        Some("Toggle issue properties")
    } else {
        None
    };
    if let Some(name) = properties.filter(|n| name_matches(needle, n)) {
        rows.push(PaletteRow {
            primary: name.to_string(),
            secondary: "Shortcut: /".to_string(),
            nav: PaletteNav::ToggleProperties,
        });
    }
    if data.on_project_detail {
        let (name, secondary) = if data.project_cards_stacked {
            ("Side-by-side project cards", "Burndown and Issues side by side when there's room")
        } else {
            ("Stack project cards", "Burndown above Issues at every width")
        };
        if name_matches(needle, name) {
            rows.push(PaletteRow {
                primary: name.to_string(),
                secondary: secondary.to_string(),
                nav: PaletteNav::ToggleProjectCardsStacked,
            });
        }
    }
    if data.terminal_focus != TerminalFocus::Unavailable {
        use crate::window_arrangement::Dock;
        for edge in data.terminal_dock.others() {
            let name = match edge {
                Dock::Bottom => "Dock Terminal panel at the bottom",
                Dock::Left => "Dock Terminal panel on the left",
                Dock::Right => "Dock Terminal panel on the right",
            };
            if name_matches(needle, name) {
                rows.push(PaletteRow {
                    primary: name.to_string(),
                    secondary: "Every Tab's panel moves".to_string(),
                    nav: PaletteNav::SetTerminalDock(edge),
                });
            }
        }
    }
    if data.terminal_panel_showing
        && data.terminal_pane_count < crate::terminal::pane_tree::MAX_PANES
        && name_matches(needle, "Split Terminal")
    {
        rows.push(PaletteRow {
            primary: "Split Terminal".to_string(),
            secondary: "Split the focused pane along its longer side".to_string(),
            nav: PaletteNav::SplitTerminal,
        });
    }
    if data.claude_pane != ClaudePaneCommand::Hidden && name_matches(needle, "Show Claude pane") {
        let enabled = data.claude_pane == ClaudePaneCommand::Available;
        rows.push(PaletteRow {
            primary: "Show Claude pane".to_string(),
            secondary: if enabled {
                "Split the focused pane for a Claude pane".to_string()
            } else {
                crate::terminal::pane_tree::DropRefusal::FourPanes.reason().to_string()
            },
            nav: PaletteNav::ShowClaudePane { enabled },
        });
    }
    if data.terminal_panel_showing && data.terminal_pane_count > 1 && name_matches(needle, "Unsplit") {
        rows.push(PaletteRow {
            primary: "Unsplit".to_string(),
            secondary: "One pane; the other Terminals stay open".to_string(),
            nav: PaletteNav::UnsplitTerminal,
        });
    }
    // Typed for, not listed by default, so the empty palette doesn't fill
    // up with Terminal names.
    if data.terminal_panel_showing && !needle.is_empty() {
        for (id, terminal) in &data.other_terminals {
            let name = format!("Show {terminal} here");
            if name_matches(needle, &name) {
                rows.push(PaletteRow {
                    primary: name,
                    secondary: String::new(),
                    nav: PaletteNav::ShowTerminalHere(*id),
                });
            }
        }
    }
    rows.extend(claude_session_rows(needle, data));
    match data.terminal_focus {
        TerminalFocus::App if name_matches(needle, "Focus Terminal") => {
            rows.push(PaletteRow {
                primary: "Focus Terminal".to_string(),
                secondary: "Shortcut: Cmd+J".to_string(),
                nav: PaletteNav::FocusTerminal,
            });
        }
        TerminalFocus::Terminal if name_matches(needle, "Focus app") => {
            rows.push(PaletteRow {
                primary: "Focus app".to_string(),
                secondary: "Shortcut: Cmd+J".to_string(),
                nav: PaletteNav::FocusApp,
            });
        }
        _ => {}
    }
    if data.terminal_needs_you && name_matches(needle, "Go to next Terminal that Needs you") {
        rows.push(PaletteRow {
            primary: "Go to next Terminal that Needs you".to_string(),
            secondary: "Shortcut: Cmd+P".to_string(),
            nav: PaletteNav::NextNeedsYouTerminal,
        });
    }
    if data.terminal_panel_showing && name_matches(needle, "Hide Terminal panel") {
        rows.push(PaletteRow {
            primary: "Hide Terminal panel".to_string(),
            secondary: "Shortcut: Cmd+Shift+J · Terminals keep running".to_string(),
            nav: PaletteNav::HidePanel,
        });
    }
}

/// Switch-Tab commands: every open Tab but the active one, by label.
fn push_tabs(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    for (i, tab) in data.tabs.iter().enumerate() {
        if !tab.active && name_matches(needle, &tab.label) {
            rows.push(PaletteRow {
                primary: tab.label.clone(),
                secondary: "Switch to this Tab".to_string(),
                nav: PaletteNav::Tab(i),
            });
        }
    }
}

fn push_views(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    let views = [
        ("Board", "Current team", View::Board),
        ("Projects", "Current team", View::ProjectList),
        ("Roadmap", "Current team", View::Roadmap),
        ("Recurring issues", "Current team", View::RecurringIssues),
        ("My Issues", "All teams", View::MyIssues),
        ("Inbox", "Notifications", View::Inbox),
    ];
    for (name, scope, view) in views {
        if name_matches(needle, name) {
            rows.push(PaletteRow {
                primary: name.to_string(),
                secondary: scope.to_string(),
                nav: PaletteNav::View(view),
            });
        }
    }
    if name_matches(needle, "Settings") {
        rows.push(PaletteRow {
            primary: "Settings".to_string(),
            secondary: "Shortcut: ,".to_string(),
            nav: PaletteNav::Settings,
        });
    }
    if !needle.is_empty() && name_matches(needle, "Shortcuts") {
        rows.push(PaletteRow {
            primary: "Shortcuts".to_string(),
            secondary: "Shortcut: ?".to_string(),
            nav: PaletteNav::Shortcuts,
        });
    }
    // Typed for, not listed by default: the empty palette stays views + teams.
    if !needle.is_empty() && name_matches(needle, "Session archive") {
        rows.push(PaletteRow {
            primary: "Session archive".to_string(),
            secondary: "Claude usage".to_string(),
            nav: PaletteNav::SessionArchive,
        });
    }
    // Typed for, not listed by default, like the sidebar toggle.
    if !needle.is_empty() && name_matches(needle, "What's new") {
        rows.push(PaletteRow {
            primary: "What's new".to_string(),
            secondary: "Changelog".to_string(),
            nav: PaletteNav::WhatsNew,
        });
    }
    // Typed for, not listed by default: the empty palette stays views + teams.
    if !needle.is_empty() && name_matches(needle, "Toggle sidebar") {
        rows.push(PaletteRow {
            primary: "Toggle sidebar".to_string(),
            secondary: "Shortcut: \u{2318}B".to_string(),
            nav: PaletteNav::ToggleSidebar,
        });
    }
    // Typed for, not listed by default, named for the side it moves to.
    {
        use crate::window_arrangement::SidebarSide;
        let (name, to) = match data.sidebar_side {
            SidebarSide::Left => ("Move sidebar to the right", SidebarSide::Right),
            SidebarSide::Right => ("Move sidebar to the left", SidebarSide::Left),
        };
        if !needle.is_empty() && name_matches(needle, name) {
            rows.push(PaletteRow {
                primary: name.to_string(),
                secondary: "Also in Settings".to_string(),
                nav: PaletteNav::MoveSidebar(to),
            });
        }
    }
    // Typed for, not listed by default, like the sidebar toggle.
    if !needle.is_empty() && name_matches(needle, "Check for updates") {
        rows.push(PaletteRow {
            primary: "Check for updates".to_string(),
            secondary: "Look for a newer Release".to_string(),
            nav: PaletteNav::CheckForUpdates,
        });
    }
    if data.update_ready && !needle.is_empty() && name_matches(needle, "Restart to update") {
        rows.push(PaletteRow {
            primary: "Restart to update".to_string(),
            secondary: "Install the downloaded Update now".to_string(),
            nav: PaletteNav::RestartToUpdate,
        });
    }
}

/// A team's pages besides its Board, as the sidebar lists them under it.
const TEAM_PAGES: [(&str, View); 3] = [
    ("Projects", View::ProjectList),
    ("Roadmap", View::Roadmap),
    ("Recurring issues", View::RecurringIssues),
];

/// Team rows (each opens the team's Board), and once something is typed, each
/// matching team's other pages right under it. A page row also matches a
/// "team page" query such as `jrst road`.
fn push_teams(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    let team_matches = |team: &Team, n: &str| name_matches(n, &team.name) || name_matches(n, &team.identifier);
    // `jrst road` → ("jrst", "road"); both halves must be non-empty.
    let split = needle
        .split_once(char::is_whitespace)
        .map(|(t, p)| (t, p.trim_start()))
        .filter(|(t, p)| !t.is_empty() && !p.is_empty());
    for team in &data.teams {
        let whole = team_matches(team, needle);
        let (team_part, page_part) = match split {
            Some((t, p)) if team_matches(team, t) => (true, Some(p)),
            _ => (false, None),
        };
        if !whole && !team_part {
            continue;
        }
        if whole {
            rows.push(PaletteRow {
                primary: team.name.clone(),
                secondary: team.identifier.clone(),
                nav: PaletteNav::Team {
                    team_id: team.id.clone(),
                    view: View::Board,
                },
            });
        }
        if needle.is_empty() {
            continue;
        }
        for (page, view) in &TEAM_PAGES {
            let page_ok = whole || page_part.is_some_and(|p| page.to_lowercase().starts_with(p));
            if page_ok {
                rows.push(PaletteRow {
                    primary: format!("{} \u{203a} {page}", team.name),
                    secondary: team.identifier.clone(),
                    nav: PaletteNav::Team {
                        team_id: team.id.clone(),
                        view: view.clone(),
                    },
                });
            }
        }
    }
}

fn push_projects(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    for p in &data.projects {
        if name_matches(needle, &p.name) {
            rows.push(PaletteRow {
                primary: p.name.clone(),
                secondary: p.team_name.clone(),
                nav: PaletteNav::Project {
                    project_id: p.id.clone(),
                    team_id: p.team_id.clone(),
                },
            });
        }
    }
}

fn push_saved_views(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    for v in &data.saved_views {
        if name_matches(needle, &v.name) {
            rows.push(PaletteRow {
                primary: v.name.clone(),
                secondary: v.team_name.clone(),
                nav: PaletteNav::SavedView(v.id.clone()),
            });
        }
    }
}

fn push_dashboards(needle: &str, data: &PaletteData, rows: &mut Vec<PaletteRow>) {
    for d in &data.dashboards {
        if name_matches(needle, &d.name) {
            rows.push(PaletteRow {
                primary: d.name.clone(),
                secondary: String::new(),
                nav: PaletteNav::Dashboard(d.id.clone()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::Issue;

    fn team(id: &str, name: &str, ident: &str) -> Team {
        Team {
            id: id.into(),
            name: name.into(),
            identifier: ident.into(),
            remote_id: None,
            archived_at: None,
            role: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn data() -> PaletteData {
        PaletteData {
            teams: vec![
                team("t1", "JAIT App", "JRST"),
                team("t2", "Rails API", "RAIL"),
            ],
            ..PaletteData::default()
        }
    }

    fn issue(id: &str, team: &str, num: Option<i32>, title: &str) -> Issue {
        Issue {
            id: id.into(),
            title: title.into(),
            description: None,
            priority: 0,
            team_number: num,
            due_date: None,
            estimate: None,
            started_at: None,
            completed_at: None,
            canceled_at: None,
            lane_id: "l".into(),
            team_id: team.into(),
            project_id: None,
            parent_issue_id: None,
            assignee_id: None,
            creator_id: None,
            remote_id: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// Issue "ENG" team is "t-eng" named "ENG team"; identifier derives from id.
    fn si(id: &str, team_ident: &str, num: Option<i32>, title: &str) -> SearchableIssue {
        SearchableIssue {
            issue: issue(id, &format!("t-{}", team_ident.to_lowercase()), num, title),
            team_identifier: team_ident.into(),
            team_name: format!("{team_ident} team"),
        }
    }

    fn issue_data(current: Option<&str>, issues: Vec<SearchableIssue>) -> PaletteData {
        PaletteData {
            issues,
            current_team_id: current.map(String::from),
            ..PaletteData::default()
        }
    }

    fn issue_ids(query: &str, current: Option<&str>, issues: Vec<SearchableIssue>) -> Vec<String> {
        palette_results(query, &issue_data(current, issues))
            .into_iter()
            .filter_map(|r| match r.nav {
                PaletteNav::Issue(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn identifier_and_number_find_current_team_issue() {
        let issues = || vec![si("a", "ENG", Some(42), "Fix"), si("b", "ENG", Some(7), "Other")];
        for q in ["ENG-42", "eng-42", "42"] {
            assert_eq!(issue_ids(q, Some("t-eng"), issues()), ["a"], "query {q}");
        }
        assert!(issue_ids("OPS-42", Some("t-eng"), issues()).is_empty());
    }

    #[test]
    fn bare_number_matches_every_team_current_first() {
        let issues = vec![
            si("o", "OPS", Some(42), "ops"),
            si("e", "ENG", Some(42), "eng"),
            si("x", "ENG", Some(420), "no"),
        ];
        assert_eq!(issue_ids("42", Some("t-eng"), issues.clone()), ["e", "o"]);
        assert_eq!(issue_ids("42", Some("t-ops"), issues), ["o", "e"]);
    }

    #[test]
    fn prefixed_number_matches_only_that_team() {
        let issues = vec![si("o", "OPS", Some(42), "ops"), si("e", "ENG", Some(42), "eng")];
        assert_eq!(issue_ids("ops-42", Some("t-eng"), issues), ["o"]);
    }

    #[test]
    fn other_teams_title_matches_rank_after_current_team() {
        let issues = vec![
            si("o9", "OPS", Some(9), "login ops"),
            si("e1", "ENG", Some(1), "login eng"),
            si("e3", "ENG", Some(3), "Login bug"),
            si("o2", "OPS", Some(2), "login again"),
            si("u", "ENG", None, "login local"),
            si("n", "ENG", Some(5), "unrelated"),
        ];
        assert_eq!(
            issue_ids("login", Some("t-eng"), issues),
            ["e3", "e1", "u", "o9", "o2"]
        );
    }

    #[test]
    fn without_a_current_team_issues_still_match() {
        let issues = vec![si("a", "AAA", Some(1), "x"), si("b", "BBB", Some(1), "x")];
        assert_eq!(issue_ids("x", None, issues).len(), 2);
    }

    #[test]
    fn issue_row_shows_identifier_title_and_team() {
        let data = issue_data(Some("t-eng"), vec![si("a", "OPS", Some(42), "Fix it")]);
        let rows = palette_results("fix", &data);
        assert_eq!(rows[0].primary, "OPS-42");
        assert_eq!(rows[0].secondary, "Fix it \u{b7} OPS team");
    }

    #[test]
    fn unsynced_issue_row_shows_a_dash_for_its_number() {
        let data = issue_data(Some("t-eng"), vec![si("u", "OPS", None, "Fix new")]);
        assert_eq!(palette_results("fix", &data)[0].primary, "OPS-\u{2014}");
    }

    #[test]
    fn issues_come_before_views_and_empty_query_has_none() {
        let data = issue_data(Some("t-eng"), vec![si("a", "ENG", Some(1), "board fix")]);
        let rows = palette_results("board", &data);
        assert_eq!(rows[0].nav.label(), "Issue");
        assert_eq!(rows[0].primary, "ENG-1");
        assert_eq!(rows[1].nav.label(), "View");
        assert!(palette_results("", &data).iter().all(|r| r.nav.label() != "Issue"));
    }

    #[test]
    fn rows_are_capped_keeping_the_best_matches() {
        let issues = (1..=25)
            .map(|n| si(&format!("i{n}"), "ENG", Some(n), "login"))
            .collect();
        let rows = palette_results("login", &issue_data(Some("t-eng"), issues));
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(rows[0].primary, "ENG-25");
        assert_eq!(rows[MAX_ROWS - 1].primary, "ENG-6");
    }

    fn names(query: &str) -> Vec<String> {
        palette_results(query, &data())
            .into_iter()
            .map(|r| r.primary)
            .collect()
    }

    #[test]
    fn empty_query_lists_views_then_teams_in_order() {
        assert_eq!(
            names(""),
            ["Board", "Projects", "Roadmap", "Recurring issues", "My Issues", "Inbox", "Settings", "JAIT App", "Rails API"]
        );
    }

    /// Just the team rows (no sub-pages) for `query`.
    fn team_names(query: &str) -> Vec<String> {
        palette_results(query, &data())
            .into_iter()
            .filter(|r| matches!(&r.nav, PaletteNav::Team { view: View::Board, .. }))
            .map(|r| r.primary)
            .collect()
    }

    #[test]
    fn team_matches_name_substring_ignoring_case() {
        assert_eq!(team_names("RAILS"), ["Rails API"]);
        assert_eq!(team_names("app"), ["JAIT App"]);
    }

    #[test]
    fn team_matches_identifier() {
        assert_eq!(team_names("jrst"), ["JAIT App"]);
        assert_eq!(team_names("rail"), ["Rails API"]);
    }

    #[test]
    fn team_row_navigates_to_its_board() {
        let rows = palette_results("rails", &data());
        assert_eq!(rows[0].nav.label(), "Team");
        assert_eq!(rows[0].secondary, "RAIL");
        assert_eq!(
            rows[0].nav,
            PaletteNav::Team { team_id: "t2".into(), view: View::Board }
        );
    }

    #[test]
    fn typed_team_lists_its_pages_under_it() {
        assert_eq!(
            names("jrst"),
            [
                "JAIT App",
                "JAIT App \u{203a} Projects",
                "JAIT App \u{203a} Roadmap",
                "JAIT App \u{203a} Recurring issues",
            ]
        );
        let rows = palette_results("jrst", &data());
        assert_eq!(
            rows[2].nav,
            PaletteNav::Team { team_id: "t1".into(), view: View::Roadmap }
        );
    }

    #[test]
    fn team_then_page_query_narrows_to_that_page() {
        assert_eq!(names("jrst road"), ["JAIT App \u{203a} Roadmap"]);
        assert_eq!(names("rails  pro"), ["Rails API \u{203a} Projects"]);
        assert!(names("jrst zzz").is_empty());
    }

    #[test]
    fn matching_team_ranks_above_issues_titled_like_it() {
        let mut data = issue_data(Some("t-eng"), vec![si("a", "ENG", Some(1), "fix jrst sync")]);
        data.teams = vec![team("t1", "JAIT App", "JRST")];
        let rows = palette_results("jrst", &data);
        assert_eq!(rows[0].nav.label(), "Team");
        assert_eq!(rows[0].primary, "JAIT App");
        assert_eq!(rows[4].nav.label(), "Issue");
    }

    #[test]
    fn blank_query_is_like_empty() {
        assert_eq!(names("   "), names(""));
    }

    #[test]
    fn partial_query_narrows_ignoring_case() {
        assert_eq!(names("proj"), ["Projects"]);
        assert_eq!(names("recur"), ["Recurring issues"]);
        assert_eq!(names("ROAD"), ["Roadmap"]);
    }

    #[test]
    fn leading_and_trailing_spaces_are_ignored() {
        assert_eq!(names("  road "), ["Roadmap"]);
    }

    #[test]
    fn substring_matches_inside_name() {
        assert_eq!(names("issues"), ["Recurring issues", "My Issues"]);
    }

    #[test]
    fn inbox_row_navigates_to_the_inbox() {
        let rows = palette_results("inbox", &data());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].nav, PaletteNav::View(View::Inbox));
    }

    #[test]
    fn non_matching_query_returns_nothing() {
        assert!(names("zzz").is_empty());
    }

    fn project(id: &str, name: &str, team: &str) -> SearchableProject {
        SearchableProject {
            id: id.into(),
            name: name.into(),
            team_id: format!("t-{team}"),
            team_name: team.into(),
        }
    }

    fn project_data() -> PaletteData {
        PaletteData {
            projects: vec![
                project("p1", "Billing revamp", "Alpha"),
                project("p2", "Onboarding", "Beta"),
            ],
            ..PaletteData::default()
        }
    }

    fn project_rows(query: &str) -> Vec<PaletteRow> {
        palette_results(query, &project_data())
            .into_iter()
            .filter(|r| r.nav.label() == "Project")
            .collect()
    }

    #[test]
    fn project_matches_substring_ignoring_case_across_teams() {
        let rows = project_rows("ONBO");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Onboarding");
        assert_eq!(rows[0].secondary, "Beta");
        assert_eq!(
            rows[0].nav,
            PaletteNav::Project { project_id: "p2".into(), team_id: "t-Beta".into() }
        );
    }

    #[test]
    fn empty_query_lists_projects_after_views() {
        let labels: Vec<_> = palette_results("", &project_data())
            .iter()
            .map(|r| r.nav.label())
            .collect();
        assert_eq!(
            labels,
            ["View", "View", "View", "View", "View", "View", "Command", "Project", "Project"]
        );
    }

    #[test]
    fn rows_carry_kind_and_navigation() {
        let rows = palette_results("my", &data());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].nav.label(), "View");
        assert_eq!(rows[0].nav, PaletteNav::View(View::MyIssues));
    }

    fn sv(id: &str, team: &str, team_name: &str, name: &str) -> SearchableSavedView {
        SearchableSavedView {
            id: id.into(),
            team_id: team.into(),
            team_name: team_name.into(),
            name: name.into(),
        }
    }

    fn saved_view_data() -> PaletteData {
        PaletteData {
            saved_views: vec![
                sv("v1", "t1", "JAIT App", "Bugs this week"),
                sv("v2", "t2", "Rails API", "Bugs this week"),
            ],
            ..PaletteData::default()
        }
    }

    #[test]
    fn saved_view_matches_on_name_and_shows_team_name() {
        let rows = palette_results("BUGS", &saved_view_data());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].nav.label(), "View");
        assert_eq!(rows[0].primary, "Bugs this week");
        assert_eq!(rows[0].secondary, "JAIT App");
        assert_eq!(rows[1].secondary, "Rails API");
        assert!(palette_results("zzz", &saved_view_data()).is_empty());
    }

    #[test]
    fn same_named_saved_views_open_their_own_view() {
        let mut state = PaletteState::new(saved_view_data());
        state.set_query("bugs".into());
        assert_eq!(state.chosen(), Some(PaletteNav::SavedView("v1".into())));
        state.move_selection(1);
        assert_eq!(state.chosen(), Some(PaletteNav::SavedView("v2".into())));
    }

    #[test]
    fn saved_views_do_not_match_on_team_name() {
        assert!(palette_results("rails", &saved_view_data()).is_empty());
    }

    #[test]
    fn palette_starts_with_empty_query() {
        assert_eq!(PaletteState::new(PaletteData::default()).query, "");
    }

    #[test]
    fn typing_finds_the_sidebar_toggle() {
        let rows = palette_results("sidebar", &data());
        assert_eq!(rows[0].nav, PaletteNav::ToggleSidebar);
        assert!(names("").iter().all(|n| n != "Toggle sidebar"));
    }

    #[test]
    fn the_move_sidebar_row_is_typed_only_and_named_for_the_other_side() {
        use crate::window_arrangement::SidebarSide;
        let left = data();
        let right = PaletteData { sidebar_side: SidebarSide::Right, ..left.clone() };
        let row = |d: &PaletteData| {
            palette_results("move sidebar", d).into_iter().find(|r| matches!(r.nav, PaletteNav::MoveSidebar(_)))
        };
        let to_right = row(&left).unwrap();
        assert_eq!(to_right.primary, "Move sidebar to the right");
        assert_eq!(to_right.nav, PaletteNav::MoveSidebar(SidebarSide::Right));
        let to_left = row(&right).unwrap();
        assert_eq!(to_left.primary, "Move sidebar to the left");
        assert_eq!(to_left.nav, PaletteNav::MoveSidebar(SidebarSide::Left));
        for d in [&left, &right] {
            assert!(palette_results("", d).iter().all(|r| !matches!(r.nav, PaletteNav::MoveSidebar(_))));
        }
    }

    #[test]
    fn typing_recomputes_rows() {
        let mut state = PaletteState::new(PaletteData::default());
        assert_eq!(state.rows.len(), 7);
        state.set_query("road".into());
        assert_eq!(state.rows.len(), 1);
    }

    #[test]
    fn first_row_highlighted_on_open_and_after_typing() {
        let mut state = PaletteState::new(PaletteData::default());
        assert_eq!(state.selected, 0);
        state.move_selection(1);
        state.set_query("o".into());
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn down_wraps_to_first_and_up_wraps_to_last() {
        let mut state = PaletteState::new(PaletteData::default());
        state.move_selection(-1);
        assert_eq!(state.selected, 6);
        state.move_selection(1);
        assert_eq!(state.selected, 0);
        state.move_selection(1);
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn focus_commands_appear_only_where_they_apply() {
        let with = |terminal_focus| PaletteData { terminal_focus, ..PaletteData::default() };
        let navs = |d: &PaletteData| -> Vec<PaletteNav> {
            palette_results("focus", d).into_iter().map(|r| r.nav).collect()
        };
        assert!(navs(&with(TerminalFocus::Unavailable)).is_empty());
        assert_eq!(navs(&with(TerminalFocus::App)), vec![PaletteNav::FocusTerminal]);
        assert_eq!(navs(&with(TerminalFocus::Terminal)), vec![PaletteNav::FocusApp]);
        // Unfiltered, the commands are listed too.
        let all = palette_results("", &with(TerminalFocus::App));
        assert!(all.iter().any(|r| r.nav == PaletteNav::FocusTerminal));
    }

    #[test]
    fn next_needs_you_command_shows_only_while_a_terminal_needs_you() {
        let rows = |terminal_needs_you, q: &str| {
            let d = PaletteData { terminal_needs_you, ..PaletteData::default() };
            palette_results(q, &d)
                .into_iter()
                .filter(|r| r.nav == PaletteNav::NextNeedsYouTerminal)
                .collect::<Vec<_>>()
        };
        for q in ["", "next terminal", "needs you"] {
            let shown = rows(true, q);
            assert_eq!(shown.len(), 1, "query {q:?}");
            assert_eq!(shown[0].primary, "Go to next Terminal that Needs you");
            assert_eq!(shown[0].secondary, "Shortcut: Cmd+P");
            assert!(rows(false, q).is_empty(), "query {q:?}");
        }
    }

    #[test]
    fn split_terminal_is_offered_only_while_showing_with_room() {
        let split = |terminal_panel_showing, terminal_pane_count| {
            let d = PaletteData { terminal_panel_showing, terminal_pane_count, ..PaletteData::default() };
            palette_results("split", &d).into_iter().any(|r| r.nav == PaletteNav::SplitTerminal)
        };
        assert!(split(true, 1));
        assert!(split(true, 3));
        assert!(!split(true, 4));
        assert!(!split(false, 1));
        // Listed in the empty palette too.
        let d = PaletteData { terminal_panel_showing: true, terminal_pane_count: 1, ..PaletteData::default() };
        assert!(palette_results("", &d).iter().any(|r| r.nav == PaletteNav::SplitTerminal));
    }

    #[test]
    fn show_claude_pane_is_listed_while_the_panel_shows_and_disabled_at_four_panes() {
        let row = |claude_pane| {
            let d = PaletteData { claude_pane, ..PaletteData::default() };
            palette_results("claude pane", &d).into_iter().find(|r| r.primary == "Show Claude pane")
        };
        assert!(row(ClaudePaneCommand::Hidden).is_none());
        let on = row(ClaudePaneCommand::Available).expect("offered");
        assert_eq!(on.nav, PaletteNav::ShowClaudePane { enabled: true });
        assert!(!on.nav.is_disabled());
        let off = row(ClaudePaneCommand::FourPanes).expect("listed");
        assert!(off.nav.is_disabled());
        assert_eq!(off.secondary, "Four panes is the most");
    }

    #[test]
    fn live_claude_sessions_are_rows_in_three_groups_and_disabled_at_four_panes() {
        let session = |id: &str, group, place: &str| SearchableSession {
            session_id: id.into(),
            title: format!("work {id}"),
            folder: Some("~/api".into()),
            place: place.into(),
            status: "Idle".into(),
            group,
        };
        let mut d = PaletteData {
            terminal_panel_showing: true,
            terminal_pane_count: 2,
            claude_sessions: vec![
                session("c", SessionGroup::Outside, "outside"),
                session("a", SessionGroup::ThisTab, "build"),
                session("b", SessionGroup::OtherTabs, "api"),
            ],
            ..PaletteData::default()
        };
        assert!(claude_session_rows("", &d).is_empty(), "typed for, not listed");
        let rows = claude_session_rows("work", &d);
        let ids: Vec<_> = rows
            .iter()
            .map(|r| match &r.nav {
                PaletteNav::ClaudeSession { session_id, enabled } => (session_id.as_str(), *enabled),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(ids, [("a", true), ("b", true), ("c", true)]);
        assert!(rows[0].secondary.starts_with("This tab"));
        assert!(rows[1].secondary.starts_with("Other tabs"));
        assert!(rows[2].secondary.starts_with("Outside the app"));
        assert_eq!(claude_session_rows("outside", &d).len(), 1);
        d.terminal_pane_count = 4;
        let rows = claude_session_rows("work", &d);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.nav.is_disabled() && r.secondary == "Four panes is the most"));
        d.terminal_panel_showing = false;
        assert!(claude_session_rows("work", &d).is_empty());
    }

    #[test]
    fn unsplit_is_offered_only_while_showing_more_than_one_pane() {
        let unsplit = |terminal_panel_showing, terminal_pane_count| {
            let d = PaletteData { terminal_panel_showing, terminal_pane_count, ..PaletteData::default() };
            palette_results("unsplit", &d).into_iter().find(|r| r.nav == PaletteNav::UnsplitTerminal)
        };
        assert!(unsplit(true, 1).is_none());
        assert!(unsplit(false, 2).is_none());
        let row = unsplit(true, 2).expect("offered with two panes");
        assert_eq!(row.secondary, "One pane; the other Terminals stay open");
        assert!(unsplit(true, 4).is_some());
    }

    #[test]
    fn show_here_rows_are_typed_only_and_skip_the_focused_panes_terminal() {
        use crate::terminal::TerminalId;
        let d = PaletteData {
            terminal_panel_showing: true,
            // The caller has already left the focused Pane's Terminal out.
            other_terminals: vec![(TerminalId(2), "build".into()), (TerminalId(3), "server".into())],
            ..PaletteData::default()
        };
        let shows = |q: &str, d: &PaletteData| -> Vec<PaletteNav> {
            palette_results(q, d)
                .into_iter()
                .map(|r| r.nav)
                .filter(|n| matches!(n, PaletteNav::ShowTerminalHere(_)))
                .collect()
        };
        assert!(shows("", &d).is_empty(), "absent from the empty query");
        assert_eq!(shows("show", &d).len(), 2);
        assert_eq!(shows("serv", &d), vec![PaletteNav::ShowTerminalHere(TerminalId(3))]);
        let row = &palette_results("build", &d)[0];
        assert_eq!(row.primary, "Show build here");
        assert!(row.secondary.is_empty(), "the ticket gives no subtitle");
        let hidden = PaletteData { terminal_panel_showing: false, ..d };
        assert!(shows("show", &hidden).is_empty());
    }

    #[test]
    fn hide_panel_is_offered_only_while_the_panel_shows() {
        let hide = |terminal_panel_showing| {
            let d = PaletteData { terminal_panel_showing, ..PaletteData::default() };
            palette_results("hide", &d).into_iter().any(|r| r.nav == PaletteNav::HidePanel)
        };
        assert!(hide(true));
        assert!(!hide(false));
    }

    #[test]
    fn shortcuts_command_is_found_by_name() {
        let rows = palette_results("shortcut", &PaletteData::default());
        assert!(rows.iter().any(|r| r.nav == PaletteNav::Shortcuts));
    }

    #[test]
    fn session_archive_command_is_found_by_name() {
        let rows = palette_results("session arch", &PaletteData::default());
        assert!(rows.iter().any(|r| r.nav == PaletteNav::SessionArchive));
    }

    #[test]
    fn move_with_no_rows_stays_put() {
        let mut state = PaletteState::new(PaletteData::default());
        state.set_query("zzz".into());
        state.move_selection(1);
        state.move_selection(-1);
        assert_eq!(state.selected, 0);
        assert_eq!(state.chosen(), None);
    }

    #[test]
    fn chosen_is_the_highlighted_rows_target() {
        let mut state = PaletteState::new(PaletteData::default());
        assert_eq!(state.chosen(), Some(PaletteNav::View(View::Board)));
        state.move_selection(-1);
        assert_eq!(state.chosen(), Some(PaletteNav::Settings));
    }

    #[test]
    fn typing_finds_check_for_updates_but_empty_query_does_not() {
        let rows = palette_results("updates", &PaletteData::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].nav, PaletteNav::CheckForUpdates);
        assert_eq!(rows[0].nav.label(), "Command");
        assert!(names("").iter().all(|n| n != "Check for updates"));
    }

    #[test]
    fn restart_to_update_shows_only_while_an_update_is_ready() {
        let ready = PaletteData { update_ready: true, ..PaletteData::default() };
        let rows = palette_results("restart", &ready);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Restart to update");
        assert_eq!(rows[0].nav, PaletteNav::RestartToUpdate);
        assert_eq!(rows[0].nav.label(), "Command");
        assert!(palette_results("restart", &PaletteData::default()).is_empty());
    }

    #[test]
    fn settings_row_opens_settings() {
        let rows = palette_results("sett", &PaletteData::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].nav, PaletteNav::Settings);
        assert_eq!(rows[0].nav.label(), "Command");
    }

    #[test]
    fn attach_command_only_on_issue_detail() {
        let on = PaletteData { on_issue_detail: true, ..PaletteData::default() };
        let rows = palette_results("attach", &on);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].nav, PaletteNav::AttachFiles);
        assert!(palette_results("attach", &PaletteData::default()).is_empty());
    }

    #[test]
    fn dependency_map_command_only_on_issue_detail() {
        let on = PaletteData { on_issue_detail: true, ..PaletteData::default() };
        let rows = palette_results("dependency map", &on);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Open dependency map");
        assert_eq!(rows[0].nav, PaletteNav::OpenDependencyMap);
        assert_eq!(rows[0].nav.label(), "Command");
        assert!(palette_results("dependency map", &PaletteData::default()).is_empty());
    }

    #[test]
    fn project_dependency_map_command_only_on_the_project_page() {
        let on = PaletteData { on_project_detail: true, ..PaletteData::default() };
        let rows = palette_results("project dependency", &on);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].nav, PaletteNav::OpenProjectDependencyMap);
        assert!(palette_results("project dependency", &PaletteData::default()).is_empty());
    }

    #[test]
    fn toggle_properties_command_only_on_the_project_page() {
        let on = PaletteData { on_project_detail: true, ..PaletteData::default() };
        let rows = palette_results("toggle project", &on);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Toggle project properties");
        assert_eq!(rows[0].secondary, "Shortcut: /");
        assert_eq!(rows[0].nav, PaletteNav::ToggleProperties);
        assert_eq!(rows[0].nav.label(), "Command");
        assert!(palette_results("toggle project", &PaletteData::default()).is_empty());
        let issue = PaletteData { on_issue_detail: true, ..PaletteData::default() };
        let rows = palette_results("toggle issue", &issue);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Toggle issue properties");
        assert_eq!(rows[0].nav, PaletteNav::ToggleProperties);
        assert!(palette_results("toggle issue", &on).is_empty());
    }

    #[test]
    fn stack_cards_command_only_on_the_project_page_and_names_the_other_layout() {
        let side = PaletteData { on_project_detail: true, ..PaletteData::default() };
        let rows = palette_results("project cards", &side);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Stack project cards");
        assert_eq!(rows[0].nav, PaletteNav::ToggleProjectCardsStacked);
        let stacked = PaletteData { project_cards_stacked: true, ..side };
        assert_eq!(palette_results("project cards", &stacked)[0].primary, "Side-by-side project cards");
        assert!(palette_results("project cards", &PaletteData::default()).is_empty());
    }

    #[test]
    fn dock_commands_offer_each_other_edge_wherever_a_panel_can_show() {
        use crate::window_arrangement::Dock;
        let rows_for = |dock: Dock| {
            let data = PaletteData { terminal_focus: TerminalFocus::App, terminal_dock: dock, ..PaletteData::default() };
            palette_results("dock terminal", &data)
                .into_iter()
                .map(|r| (r.primary, r.secondary, r.nav))
                .collect::<Vec<_>>()
        };
        let row = |name: &str, dock: Dock| (name.to_string(), "Every Tab's panel moves".to_string(), PaletteNav::SetTerminalDock(dock));
        let bottom = row("Dock Terminal panel at the bottom", Dock::Bottom);
        let left = row("Dock Terminal panel on the left", Dock::Left);
        let right = row("Dock Terminal panel on the right", Dock::Right);
        assert_eq!(rows_for(Dock::Bottom), vec![left.clone(), right.clone()]);
        assert_eq!(rows_for(Dock::Left), vec![bottom.clone(), right]);
        assert_eq!(rows_for(Dock::Right), vec![bottom, left]);
        assert!(palette_results("dock", &PaletteData::default()).is_empty());
    }

    fn dashboard_data() -> PaletteData {
        PaletteData {
            dashboards: vec![
                SearchableDashboard { id: "d1".into(), name: "Morning Triage".into() },
                SearchableDashboard { id: "d2".into(), name: "Hot list".into() },
            ],
            ..PaletteData::default()
        }
    }

    #[test]
    fn dashboard_matches_name_ignoring_case_and_is_labelled() {
        let rows = palette_results("TRIAGE", &dashboard_data());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary, "Morning Triage");
        assert_eq!(rows[0].nav, PaletteNav::Dashboard("d1".into()));
        assert_eq!(rows[0].nav.label(), "Dashboard");
        assert!(palette_results("zzz", &dashboard_data()).is_empty());
    }

    #[test]
    fn empty_query_lists_dashboards_after_other_targets() {
        let mut data = dashboard_data();
        data.saved_views = vec![sv("v1", "t1", "JAIT App", "Bugs")];
        let rows = palette_results("", &data);
        let labels: Vec<_> = rows.iter().map(|r| r.nav.label()).collect();
        assert!(labels.starts_with(&["View"; 5][..]));
        assert_eq!(&labels[labels.len() - 2..], ["Dashboard", "Dashboard"]);
        assert_eq!(rows[rows.len() - 2].primary, "Morning Triage");
    }

    #[test]
    fn choosing_a_dashboard_row_yields_its_local_id() {
        let mut state = PaletteState::new(dashboard_data());
        state.set_query("hot".into());
        assert_eq!(state.chosen(), Some(PaletteNav::Dashboard("d2".into())));
    }

    fn tab(label: &str, active: bool) -> SearchableTab {
        SearchableTab { label: label.into(), active }
    }

    #[test]
    fn open_tabs_appear_by_name_with_their_bar_position() {
        let data = PaletteData {
            tabs: vec![tab("JRST JAIT App", true), tab("RAIL Rails API", false)],
            ..PaletteData::default()
        };
        let rows = palette_results("rails", &data);
        let tabs: Vec<_> = rows.iter().filter(|r| r.nav.label() == "Tab").collect();
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].nav, PaletteNav::Tab(1));
        assert_eq!(tabs[0].primary, "RAIL Rails API");
    }

    #[test]
    fn the_active_tab_is_not_offered_and_empty_query_lists_the_rest() {
        let data = PaletteData {
            tabs: vec![tab("A", false), tab("B", true), tab("C", false)],
            ..PaletteData::default()
        };
        let navs: Vec<_> = palette_results("", &data)
            .into_iter()
            .map(|r| r.nav)
            .filter(|n| matches!(n, PaletteNav::Tab(_)))
            .collect();
        assert_eq!(navs, vec![PaletteNav::Tab(0), PaletteNav::Tab(2)]);
        assert!(palette_results("zzz", &data).is_empty());
    }

    fn term(id: u64, name: &str, dot: Dot) -> SearchableTerminal {
        SearchableTerminal {
            id: crate::terminal::TerminalId(id),
            name: name.into(),
            tab_title: "JRST JAIT App".into(),
            middle: "Fixing tests".into(),
            kind: ProgramKind::Claude,
            dot,
            age: std::time::Duration::from_secs(125),
        }
    }

    #[test]
    fn a_terminal_line_never_has_a_dangling_separator() {
        let line = |tab: &str, middle: &str| {
            SearchableTerminal { tab_title: tab.into(), middle: middle.into(), ..term(1, "zsh", Dot::Idle) }.secondary()
        };
        assert_eq!(line("Tab", "cargo"), "Tab \u{b7} cargo \u{b7} 2m");
        assert_eq!(line("Tab", ""), "Tab \u{b7} 2m");
        assert_eq!(line("Tab", "  "), "Tab \u{b7} 2m");
        assert_eq!(line("", ""), "2m");
    }

    fn terminal_navs(rows: &[PaletteRow]) -> Vec<crate::terminal::TerminalId> {
        rows.iter()
            .filter_map(|r| match r.nav {
                PaletteNav::Terminal { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn empty_palette_lists_needs_you_terminals_first_in_list_order() {
        let mut data = data();
        data.terminals = vec![
            term(1, "api", Dot::NeedsYouError),
            term(2, "web", Dot::NeedsYou),
            term(3, "busy", Dot::Working),
            term(4, "idle", Dot::Idle),
        ];
        let rows = palette_results("", &data);
        assert_eq!(terminal_navs(&rows), vec![crate::terminal::TerminalId(1), crate::terminal::TerminalId(2)]);
        assert!(matches!(rows[0].nav, PaletteNav::Terminal { .. }));
        assert!(matches!(rows[1].nav, PaletteNav::Terminal { .. }));
        assert!(rows.len() > 2, "views follow");
    }

    #[test]
    fn terminal_row_shows_name_and_tab_middle_age() {
        let mut data = data();
        data.terminals = vec![term(1, "api", Dot::NeedsYou)];
        let row = &palette_results("", &data)[0];
        assert_eq!(row.primary, "api");
        assert_eq!(row.secondary, "JRST JAIT App \u{b7} Fixing tests \u{b7} 2m");
        assert_eq!(row.nav.label(), "Terminal");
        assert!(!row.nav.opens_page());
    }

    #[test]
    fn no_needs_you_terminal_leaves_the_empty_palette_unchanged() {
        let mut with = data();
        with.terminals = vec![term(3, "busy", Dot::Working), term(4, "idle", Dot::Idle)];
        assert_eq!(palette_results("", &with), palette_results("", &data()));
    }

    #[test]
    fn choosing_a_terminal_row_returns_its_nav() {
        let mut data = data();
        data.terminals = vec![term(7, "api", Dot::NeedsYou)];
        let state = PaletteState::new(data);
        assert_eq!(
            state.chosen(),
            Some(PaletteNav::Terminal { id: crate::terminal::TerminalId(7), kind: ProgramKind::Claude, dot: Dot::NeedsYou })
        );
    }

    #[test]
    fn open_in_new_tab_treats_terminal_rows_like_tab_rows() {
        let terminal = PaletteNav::Terminal {
            id: crate::terminal::TerminalId(1),
            kind: ProgramKind::Generic,
            dot: Dot::Idle,
        };
        // Both stay on their existing Tab: no page, so no new Tab.
        assert!(!terminal.opens_page());
        assert!(!PaletteNav::Tab(0).opens_page());
        // Cmd+T chooses the highlighted row, so it lands on the same nav.
        let mut data = data();
        data.terminals = vec![term(1, "api", Dot::NeedsYou)];
        let state = PaletteState::new(data);
        assert!(!state.chosen().unwrap().opens_page());
    }

    #[test]
    fn typed_query_finds_the_issue_first_then_the_terminal_before_commands() {
        let mut data = issue_data(None, vec![si("i1", "JRST", Some(624), "Terminals section")]);
        data.terminals = vec![SearchableTerminal { middle: "JRST-624".into(), ..term(1, "api", Dot::Idle) }];
        data.terminal_panel_showing = true;
        data.other_terminals = vec![(crate::terminal::TerminalId(9), "jrst-624 shell".into())];
        let rows = palette_results("jrst-624", &data);
        let labels: Vec<_> = rows.iter().map(|r| r.nav.label()).collect();
        assert_eq!(labels, vec!["Issue", "Terminal", "Command"]);
    }

    #[test]
    fn typed_query_matches_name_middle_and_tab_title_only() {
        let mut data = data();
        data.terminals = vec![term(1, "api", Dot::Idle)];
        for hit in ["API", "fixing", "jait app"] {
            assert_eq!(terminal_navs(&palette_results(hit, &data)).len(), 1, "{hit}");
        }
        // Not matched: the Terminal id, the dot or the kind.
        for miss in ["claude", "idle", "needs"] {
            assert!(terminal_navs(&palette_results(miss, &data)).is_empty(), "{miss}");
        }
    }

    #[test]
    fn typed_terminals_keep_sidebar_order_and_include_every_bucket() {
        let mut data = data();
        data.terminals = vec![
            term(1, "web-a", Dot::Idle),
            term(2, "web-b", Dot::NeedsYou),
            term(3, "other", Dot::Working),
        ];
        let ids: Vec<_> = terminal_navs(&palette_results("web", &data)).into_iter().map(|i| i.0).collect();
        assert_eq!(ids, vec![1, 2]);
    }
}
