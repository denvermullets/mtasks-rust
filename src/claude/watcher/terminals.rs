//! Which app Terminal runs which Claude session: a session belongs to the
//! Terminal whose foreground pid is the session's pid. The app sends the
//! foreground pids (it already reads them for its own sampler); the watcher
//! never walks the process table or runs `lsof`.

/// A tab, by the app's tab id.
pub type TabRef = uuid::Uuid;
/// A Terminal, by the app's terminal id.
pub type TerminalRef = u64;

/// One app Terminal, as the app describes it to the watcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFg {
    pub tab: TabRef,
    pub terminal: TerminalRef,
    /// The pid of the Terminal's foreground process (`None` at a prompt
    /// the app can't read).
    pub foreground_pid: Option<i32>,
    /// This is the tab's focused Terminal.
    pub focused_in_tab: bool,
}

/// Where a session's Terminal is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalPlace {
    pub tab: TabRef,
    pub terminal: TerminalRef,
}

/// A live session from one tab's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionClass {
    /// In this tab's Terminal.
    ThisTab(TerminalRef),
    /// In another tab's Terminal.
    OtherTab(TerminalPlace),
    /// Not in any of the app's Terminals.
    Outside,
}

/// The Terminal whose foreground pid is `pid`.
pub fn place_of(terminals: &[TerminalFg], pid: i32) -> Option<TerminalPlace> {
    terminals
        .iter()
        .find(|t| t.foreground_pid == Some(pid))
        .map(|t| TerminalPlace { tab: t.tab, terminal: t.terminal })
}
