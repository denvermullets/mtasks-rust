//! `TerminalState` is the one field `App` holds for Terminals, and
//! `TerminalMessage` the one message it handles. Everything else (the set, the
//! panel, the canvas caches) is inside.
//!
//! Terminals are outside every Tab (ADR 0001 doesn't apply to them). The
//! panel state is per Tab: `panel` is the active Tab's, and the app parks and
//! restores it on a switch with `stored_panel` and `restore_panel`.
//!
//! Which Terminals the panel shows is a `Scope`: the active Tab's (ADR 0004),
//! whatever page it is on. The app passes it in with every call.
//!
//! The app calls `sync` after every message. It reconciles what the engine is
//! told (visible, size, theme) with what is on screen, sending only changes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use iced::futures::channel::mpsc::{unbounded, UnboundedReceiver};
use iced::futures::{SinkExt, StreamExt};
use iced::keyboard::{self, key::Physical};
use iced::{event, window, Element, Size, Subscription, Task};

use super::attention::{self, Need};
use super::status::{self, Notify};
use super::chip_drag::ChipDrag;
use super::claude_panel::ClaudeMode;
use jait_proto::control::Call;

use super::input::{self, Route};
use super::links::Link;
use super::pane_tree::{
    screen_axis, DropKind, DropRefusal, DropTarget, DropZone, EdgeDrop, PaneTree, ScreenAxis, SplitAxis, SplitPath,
};
use super::panel::{self, Dock, PanelState, Toggle, MAX_PANES};
use super::program::ProgramKind;
use super::roster::Roster;
use crate::claude::watcher::TerminalFg;
use crate::db::panel_states::StoredPanel;
use crate::tabs::TabId;
use crate::window_arrangement::{arrange, Arrangement, Inputs, SidebarSide};
use super::{
    active_term_theme, MouseAction, MouseInput, Scope, TerminalId, Terminals,
    WheelInput,
};
/// How often the activity tick runs (JRST-640).
const ACTIVITY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

use crate::app::Message;
use crate::theme as t;
use crate::views::terminal_panel::{self, Pane, PaneView, PanelView, StripItem, TermFont};

/// A change in the strip that the Host should hear of (JRST-826).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostOp {
    Rename { key: String, name: String },
    /// The Terminal's Tab left the reopen history: its record is deleted.
    Forget { key: String },
    /// JRST-827: the Terminal went to another Tab (the Tab's id, as the Host knows it).
    MoveToTab { key: String, tab: String },
    /// JRST-827: the Terminal took this place within its Tab.
    Reorder { key: String, index: u32 },
    /// JRST-829: a folder's team/project mapping moved Terminals started on
    /// (`team`, `project`) from `old` to `new` (the same decision the local
    /// roster's `retarget` takes).
    Retarget { team: String, project: Option<String>, old: Option<String>, new: Option<String> },
    /// JRST-869: Restart on a Terminal whose shell exited by itself.
    Restart { key: String },
}

#[derive(Debug, Clone)]
pub enum TerminalMessage {
    /// The engine has a new frame.
    Wake,
    /// A drag held past a Host Terminal's edge is due to scroll (JRST-822).
    MirrorAutoscroll,
    /// The window opened or resized.
    Window(Size),
    /// Cmd+J.
    ToggleFocus,
    /// A click on the pane in this slot.
    Focus(usize),
    /// A pointer event over the pane in this slot. A press also focuses it.
    Mouse(usize, MouseInput),
    /// Wheel or trackpad movement over the pane in this slot.
    Wheel(usize, WheelInput),
    /// The link under Cmd+hover in this slot changed (or Cmd was let go).
    Hover(usize, Option<Link>),
    /// Cmd+click on a link.
    OpenLink { url: String, explicit: bool },
    /// Palette: show the panel if needed and give the Terminal the keyboard.
    FocusTerminal,
    /// Palette: give the keyboard back to the app.
    FocusApp,
    /// The pointer moved (window point). Sent only while a Terminal has focus.
    Moved(f32, f32),
    /// A left press anywhere, sent only while a Terminal has focus. One
    /// outside the panel, at the last pointer position, moves focus to the app.
    PressedAt,
    /// The pointer pressed the strip (docked at the bottom) or the left edge
    /// (docked right).
    DragStart,
    /// The pointer pressed the Claude column's left-edge divider.
    ClaudeDragStart,
    /// A double click on that divider: the column is its default width again.
    ResetClaudeWidth,
    /// The pointer pressed the divider after child `after` of the split at
    /// `path` (empty is the root). `horizontal` is whether the children sit
    /// side by side on screen, so the divider moves with x.
    SplitDragStart { path: SplitPath, after: usize, horizontal: bool },
    /// A double click on the divider of the split at `path`: its panes
    /// share it evenly again.
    ResetSplit(SplitPath),
    /// The pointer moved (window x, y) while dragging.
    DragMove(f32, f32),
    /// The right-docked panel's body (every pane, strip excluded) was laid
    /// out at this size.
    BodySize(Size),
    DragEnd,
    /// The pointer pressed the strip's grip: a move of the panel starts once
    /// it travels `GRIP_THRESHOLD`.
    GripPress,
    /// The pointer moved (window x, y) while the grip is held.
    GripMove(f32, f32),
    /// The pointer left the window while the grip is held.
    GripLeft,
    /// The grip was released: inside the window it keeps the Dock, outside
    /// it reverts.
    GripEnd,
    /// Esc (or anything else that abandons the move): back to the Dock the
    /// move started from.
    GripCancel,
    /// The pointer pressed a strip chip (its Terminal; whether it is the shown
    /// one). Under `GRIP_THRESHOLD` of travel it stays a click.
    ChipPress(TerminalId, bool),
    /// The pointer moved (window x, y) while a chip is held.
    ChipMove(f32, f32),
    /// The pointer left the window while a chip is held.
    ChipLeft,
    /// The chip was released: a click selects it, a drag ends.
    ChipEnd,
    /// Esc (or anything else that abandons the drag): nothing changes.
    ChipCancel,
    /// A frame of the cancelled ghost's fade-out.
    GhostFadeTick,
    /// Hide the panel. Every Terminal keeps running; the keyboard goes to the app.
    Hide,
    /// "New Terminal", from the strip or an empty panel.
    New,
    /// "New Terminal" offered by the empty pane in this slot.
    NewIn(usize),
    /// A Terminal chosen in the strip: it goes in the focused pane.
    Select(TerminalId),
    /// The strip's "Move in" control: open or close the list of other Tabs'
    /// Terminals (JRST-565).
    ToggleMoveMenu,
    /// A Terminal of another Tab chosen in that list: it moves into this Tab.
    MoveHere(TerminalId),
    /// A Terminal chosen in an empty pane. One already in another pane moves.
    Pick(usize, TerminalId),
    /// The strip's split button: one more pane (one becomes two, two become
    /// four) with a new Terminal in it, as VS Code's split does.
    Split,
    /// The palette's "Show ‹Terminal› here": a centre drop of this Terminal
    /// on the focused pane (JRST-600). Unify with the chip-drop path
    /// (`apply_drop`) once both are on one branch.
    ShowOnFocusedPane(TerminalId),
    /// "Show Claude panel" (palette, strip menu): open the Tab's Claude
    /// panel (it keeps its mode and width).
    ShowClaudePanel,
    /// Cmd+Shift+L and the "Hide Claude panel" rows: close the panel when
    /// it is on screen, else show it (Following the first time).
    ToggleClaudePanel,
    /// Focus the pane at this position.
    FocusPane(usize),
    /// A click inside the Claude panel: keyboard focus is the panel's, so
    /// Cmd+W closes it (`TerminalState::claude_has_focus`).
    FocusClaudePanel,
    /// The Claude panel's x: close only the panel. The Claude session is not
    /// touched and nothing is asked.
    CloseClaudePanel,
    /// The Following/Pinned chip on a following panel: pin it to this
    /// session (also what the pin picker sends).
    PinClaudePanel(String),
    /// The chip on a pinned panel: follow again.
    FollowClaudePanel,
    /// The pin picker's button on the Claude panel: open or close its list.
    ToggleClaudePicker,
    /// A live Claude session chosen in the command palette: open the Claude
    /// panel pinned to it.
    OpenPinnedClaudePanel(String),
    /// The strip menu's "Unsplit": back to one pane showing the focused
    /// Terminal. The others stay open in the strip.
    Unsplit,
    /// The Terminal menu's "Close Pane": what the focused pane's x sends (its
    /// Terminal's `Close`). The app resolves it
    /// (`TerminalState::close_focused_pane_message`); nothing when the panel
    /// is hidden or the pane is empty.
    CloseFocusedPane,
    /// The strip's menu button: open or close the menu (dock, folder, unsplit).
    ToggleActionsMenu,
    /// A click outside the open strip menu.
    CloseActionsMenu,
    /// Focus the next or previous pane (Cmd+Shift+] and Cmd+Shift+[).
    CyclePane(i32),
    /// The shown Terminal's name was clicked.
    RenameStart(TerminalId),
    RenameInput(String),
    /// Enter: an empty name is refused and the old one kept.
    RenameSubmit,
    /// Escape: leave the field and keep the old name.
    RenameCancel,
    /// The strip's close button. The app asks first when the Terminal is busy
    /// (`close_needs_confirm`), then sends `CloseConfirmed`.
    Close(TerminalId),
    CloseConfirmed(TerminalId),
    /// Start a new shell in an exited Terminal, keeping name and directory.
    Restart(TerminalId),
    /// "Folder" in the strip: choose where the strip's new shells start.
    PickDir,
    /// The picker's answer; the app stores it (`db::terminal_dirs`) for the
    /// team, or for the project on a project's strip.
    DirPicked(Option<std::path::PathBuf>),
    /// The strip's clear button. The app forgets the stored folder
    /// (`db::terminal_dirs`): a team's new shells start in home again, a
    /// project's in the team's folder.
    ClearDir,
    Key(Physical, keyboard::Modifiers, Option<String>),
    Pasted(Option<String>),
    /// The selected text, back from the Terminal (JRST-386); `None` copies nothing.
    Copied(Option<String>),
    /// Once a second while the panel shows: follow each shown shell's folder
    /// and read git again where it is due (JRST-616).
    GitTick,
    /// Every ~2 s while any Terminal is Open: sample CPU, program name and
    /// kind of each Busy Terminal's foreground group (JRST-640).
    ActivityTick,
    /// A git read of the work tree at this root finished; `None` when git couldn't read it.
    GitLoaded(TerminalId, std::path::PathBuf, Option<Arc<super::git::GitStatus>>),
    /// The git bar's counts in this slot: open or close its file list.
    ToggleGitFiles(usize),
    /// A click outside the open file list.
    CloseGitFiles,
    /// The git bar's issue chip: the app opens issue `number` of the team.
    OpenIssueRef { team_id: String, number: i32 },
    /// The git bar's team chip: the app takes the active Tab to this team's board.
    OpenTeam(String),
}

/// How often a shown Terminal in a repo reads git again with no other cause.
const GIT_POLL: std::time::Duration = std::time::Duration::from_secs(5);

/// How often a Terminal in no Pane (or while the panel is off screen) reads git
/// again: only the Terminals section's branch issue depends on it.
const GIT_POLL_HIDDEN: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a Terminal waits between git reads when nothing else prompts one.
fn git_poll_interval(shown: bool) -> std::time::Duration {
    if shown { GIT_POLL } else { GIT_POLL_HIDDEN }
}

/// The poll interval has passed since the last read (or there was none).
fn git_read_due(shown: bool, read_at: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    read_at.is_none_or(|at| now.duration_since(at) >= git_poll_interval(shown))
}

/// One Terminal's git bar: where its shell is, and what git last said there.
#[derive(Default)]
struct GitWatch {
    /// The shell's folder at the last tick it could be read.
    cwd: Option<std::path::PathBuf>,
    /// The work tree the shell's folder is in, at the last tick.
    root: Option<std::path::PathBuf>,
    status: Option<Arc<super::git::GitStatus>>,
    /// The shell had a program in the foreground at the last tick.
    busy: bool,
    /// When the last read started.
    read_at: Option<std::time::Instant>,
    in_flight: bool,
}

static WAKE_RX: OnceLock<Mutex<Option<UnboundedReceiver<()>>>> = OnceLock::new();

/// A resize drag in progress. The first pointer move after the press fixes
/// where the drag started (y or x).
struct Drag {
    start: Option<f32>,
    kind: DragKind,
}

enum DragKind {
    /// The panel's height docked at the bottom, its width docked right.
    Panel { start_size: f32 },
    /// The Claude column's width, dragged by its left edge.
    Claude { start_size: f32 },
    /// The divider after column or row `index`, from the splits at the press.
    /// The divider after child `after` of the split at `path`, dragged along
    /// the screen axis `horizontal`, from the tree at the press.
    Split { path: SplitPath, after: usize, horizontal: bool, start: PaneTree },
}

/// What a mouse event means to a held panel-grip press. A press while one is
/// held means its release never came (the pointer let go outside the window,
/// say): that is a cancel, so the Dock reverts.
fn grip_event(e: &iced::Event) -> Option<Message> {
    use iced::mouse::Event as M;
    let msg = match e {
        iced::Event::Mouse(M::CursorMoved { position }) => TerminalMessage::GripMove(position.x, position.y),
        iced::Event::Mouse(M::CursorLeft) => TerminalMessage::GripLeft,
        iced::Event::Mouse(M::ButtonReleased(_)) => TerminalMessage::GripEnd,
        iced::Event::Mouse(M::ButtonPressed(_)) => TerminalMessage::GripCancel,
        _ => return None,
    };
    Some(Message::Terminal(msg))
}

/// What a mouse event means to a held chip press; a press while one is held
/// cancels it, as for `grip_event`.
fn chip_event(e: &iced::Event) -> Option<Message> {
    use iced::mouse::Event as M;
    let msg = match e {
        iced::Event::Mouse(M::CursorMoved { position }) => TerminalMessage::ChipMove(position.x, position.y),
        iced::Event::Mouse(M::CursorLeft) => TerminalMessage::ChipLeft,
        iced::Event::Mouse(M::ButtonReleased(_)) => TerminalMessage::ChipEnd,
        iced::Event::Mouse(M::ButtonPressed(_)) => TerminalMessage::ChipCancel,
        _ => return None,
    };
    Some(Message::Terminal(msg))
}

/// How long a cancelled chip drag's ghost takes to fade out.
pub const GHOST_FADE: std::time::Duration = std::time::Duration::from_millis(150);

/// A cancelled chip drag's ghost, fading.
struct GhostFade {
    name: String,
    pos: (f32, f32),
    started: std::time::Instant,
}

/// The ghost's opacity `elapsed` after the cancel: 1 falling linearly to 0.
pub fn ghost_alpha(elapsed: std::time::Duration) -> f32 {
    (1.0 - elapsed.as_secs_f32() / GHOST_FADE.as_secs_f32()).clamp(0.0, 1.0)
}

/// Pixels the pointer travels from a grip press before it is a move.
pub const GRIP_THRESHOLD: f32 = 5.0;

/// A press on the strip's grip. The first pointer move fixes where it
/// started; past `GRIP_THRESHOLD` from there it is a move of the panel.
struct Grip {
    /// The Dock the panel had at the press: Esc goes back to it.
    origin: Dock,
    start: Option<(f32, f32)>,
    moving: bool,
    pos: (f32, f32),
    /// The pointer is inside the window (a release outside reverts).
    inside: bool,
}

pub struct TerminalState {
    drag: Option<Drag>,
    grip: Option<Grip>,
    /// A strip chip is held (a click, or a drag of its Terminal).
    chip: Option<ChipDrag>,
    /// The ghost of a cancelled chip drag, fading out where it was let go.
    ghost_fade: Option<GhostFade>,
    /// The Dock a finished move left, for the app to store (`take_dock_to_save`).
    dock_to_save: Option<Dock>,
    pointer: Option<(f32, f32)>,
    terminals: Terminals,
    roster: Roster,
    renaming: Option<(TerminalId, String)>,
    shutting_down: bool,
    /// Each team's starting directory; unset means home.
    team_dirs: HashMap<String, std::path::PathBuf>,
    /// Each project's starting directory; unset means its team's.
    project_dirs: HashMap<String, std::path::PathBuf>,
    /// Each team's identifier ("JRST"), which new Terminals are named after.
    team_labels: HashMap<String, String>,
    /// JRST-826: keys of Terminals the Host owns that have no shell here: they
    /// are never started locally, their mirror draws them.
    hosted: std::collections::HashSet<String>,
    /// JRST-830: the Host roster's facts for hosted Terminals, by Host id.
    /// `None` while the Host is off or down. Set only when the roster changed.
    host_facts: Option<std::collections::HashMap<String, crate::terminal_list::HostFact>>,
    /// JRST-832: the git bars the Host sent, by Host id. Host Terminals run no git here.
    host_git: HashMap<String, Arc<jait_proto::control::GitBar>>,
    /// JRST-825: badge text ("On iPhone") by Host id for Terminals another
    /// device holds input of. Empty while the Host is off or down.
    held_away: std::collections::HashMap<String, String>,
    /// JRST-845: Host Terminals a Host crash ended, waiting for Restart (not
    /// attached, so the Host does not start them silently).
    host_ended: std::collections::HashSet<String>,
    /// JRST-869: Host Terminals whose shell exited by itself (Stopped, last
    /// screen kept by the Host). Drawn from the mirror with the exited bar.
    host_exited: std::collections::HashSet<String>,
    /// Of those, the ones Restart was pressed for, until the roster stops
    /// marking them.
    host_released: std::collections::HashSet<String>,
    /// JRST-826: Terminals asked of the Host, to show in a Pane once its
    /// roster delta puts them in the strip: (key, scope, pane).
    expected: Vec<(String, Scope, usize)>,
    /// JRST-826: Host calls the strip's changes call for (`take_outgoing`).
    outgoing: Vec<HostOp>,
    /// JRST-823: input for Host Terminals, in order, for the app to send
    /// (`host_input`). Drained, so its capacity is reused.
    host_input: Vec<jait_proto::control::Call>,
    /// For the app to show (`take_notices`).
    notices: Vec<String>,
    panel: PanelState,
    /// Where the panel sits. Device-wide, set by the app from its config.
    dock: Dock,
    /// Docked right: the requested width (`None` is the default). Device-wide.
    width: Option<f32>,
    /// The app sidebar's stored width (0 while collapsed). The window may draw it narrower.
    sidebar: f32,
    /// Which side the app sidebar is on (the device-wide setting).
    sidebar_side: SidebarSide,
    /// The page being shown is an issue or project with its Properties open.
    properties_open: bool,
    /// Docked right: the panel body's laid-out size, once measured.
    body: Option<Size>,
    focused: bool,
    /// The last click landed in the Claude panel (not persisted). Cleared by
    /// a click in a Terminal pane or outside the panel.
    claude_focused: bool,
    window: Size,
    cell: Option<(f32, f32)>,
    font: TermFont,
    panes: [Pane; MAX_PANES],
    /// What each pane shows now, in tree order: the panel's panes reconciled with the team.
    shown: panel::Panes,
    /// Mirrors of attached Host Terminals (JRST-820). Empty with the Host switch off.
    mirrors: super::mirror::Mirrors,
    theme_key: &'static str,
    error: Option<String>,
    /// A drag (a chip, or the panel's grip) is in progress: the Host is told
    /// to hold Pane sizes back until it ends (`host_wants().holding`).
    dragging: bool,
    /// Terminals whose program is waiting on the person (attention.rs).
    attention: HashMap<TerminalId, Need>,
    /// Banners to post, for the app to take (`take_alerts`).
    alerts: Vec<TerminalAlert>,
    /// The app window has focus. Set by the app.
    window_focused: bool,
    /// The panel was on screen at the last `sync`.
    on_screen: bool,
    /// The "Move in" list is open.
    move_menu: bool,
    /// The strip's menu (dock, folder, unsplit) is open.
    actions_menu: bool,
    /// Git bars, by Terminal (JRST-616).
    git: HashMap<TerminalId, GitWatch>,
    /// The slot whose git bar has its file list open.
    git_files: Option<usize>,
    /// What the Terminals section remembers per Terminal between rebuilds
    /// (time in bucket, Working linger). Memory only, never synced.
    list_state: crate::terminal_list::TerminalListState,
    /// The Terminals section's rows and counts as of the last `refresh_list`.
    list: crate::terminal_list::TerminalList,
    /// Program names, kinds and CPU activity, fed by the activity tick.
    activity: super::activity::ActivityProbe,
    /// Each Tab's most recently focused Terminal. Focusing a Claude panel
    /// doesn't change it, so a following pane keeps its subject.
    claude_focus: HashMap<TabId, TerminalId>,
    /// The Claude panel's pin picker is open.
    claude_picker: bool,
    /// A stored layout kept whole until the Host answers (JRST-819).
    held_panel: Option<StoredPanel>,
}

/// A banner about one Terminal, for the app to post. A click on it reveals
/// the Terminal (`reveal`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalAlert {
    pub id: TerminalId,
    pub title: String,
    pub body: String,
}

impl TerminalState {
    pub fn new() -> Self {
        let (tx, rx) = unbounded::<()>();
        WAKE_RX.set(Mutex::new(Some(rx))).ok();
        TerminalState {
            terminals: Terminals::new(move || {
                let _ = tx.unbounded_send(());
            }),
            drag: None,
            grip: None,
            chip: None,
            ghost_fade: None,
            dock_to_save: None,
            pointer: None,
            roster: Roster::default(),
            renaming: None,
            shutting_down: false,
            team_dirs: HashMap::new(),
            project_dirs: HashMap::new(),
            team_labels: HashMap::new(),
            hosted: Default::default(),
            host_facts: None,
            host_git: HashMap::new(),
            held_away: Default::default(),
            host_ended: Default::default(),
            host_exited: Default::default(),
            host_released: Default::default(),
            expected: Vec::new(),
            outgoing: Vec::new(),
            host_input: Vec::new(),
            notices: Vec::new(),
            panel: PanelState::default(),
            dock: Dock::Bottom,
            width: None,
            sidebar: panel::SIDEBAR_WIDTH,
            sidebar_side: SidebarSide::Left,
            properties_open: false,
            body: None,
            focused: false,
            claude_focused: false,
            window: Size::new(1100.0, 700.0),
            cell: None,
            font: TermFont::default(),
            panes: std::array::from_fn(Pane::for_slot),
            shown: [None; MAX_PANES],
            mirrors: super::mirror::Mirrors::default(),
            dragging: false,
            theme_key: t::tok().key,
            error: None,
            attention: HashMap::new(),
            alerts: Vec::new(),
            window_focused: true,
            on_screen: false,
            move_menu: false,
            actions_menu: false,
            git: HashMap::new(),
            git_files: None,
            list_state: Default::default(),
            list: Default::default(),
            activity: super::activity::ActivityProbe::new(),
            claude_focus: HashMap::new(),
            claude_picker: false,
            held_panel: None,
        }
    }

    /// Put the stored Terminals back in the strips at launch. No shells start:
    /// each starts when a pane first shows it.
    pub fn restore_records(&mut self, stored: Vec<crate::db::terminal_records::Stored>) {
        self.roster.restore(stored);
    }

    /// The live panel as stored, panes by record key.
    pub fn stored_panel(&self) -> StoredPanel {
        if let Some(held) = &self.held_panel {
            return held.clone();
        }
        self.panel.to_stored(|id| self.roster.key_of(id))
    }

    /// Make `stored` the live panel: a Tab was focused, or the app launched.
    /// A pane whose Terminal is gone comes back empty. The size each Terminal
    /// was last sent is kept: `sync` resizes any that the new panel shows at
    /// another size.
    pub fn restore_panel(&mut self, stored: &StoredPanel) {
        self.restore_panel_when(stored, true);
    }

    /// `restore_panel`, but with the Host on, Panes for unknown ids may only be
    /// dropped once the Host has answered (`panel::may_drop_unknown`). Before
    /// that the stored layout is held and saved as it was, and
    /// `release_held_panel` re-applies it when the roster arrives.
    pub fn restore_panel_when(&mut self, stored: &StoredPanel, may_drop: bool) {
        self.held_panel = (!may_drop).then(|| stored.clone());
        self.panel = PanelState::from_stored(stored, |key| self.roster.id_of_key(key));
        self.renaming = None;
        self.drag = None;
        self.cancel_grip(None);
        self.cancel_chip(None);
        self.move_menu = false;
        self.actions_menu = false;
    }

    /// The Host's roster arrived: apply a layout that was held back, dropping
    /// Panes whose ids are still unknown. Returns whether one was held.
    pub fn release_held_panel(&mut self) -> bool {
        let Some(held) = self.held_panel.take() else {
            return false;
        };
        self.restore_panel(&held);
        true
    }

    /// Close the strip's menu: its dock and clear-folder items are handled
    /// by the app, not `update`.
    pub fn close_actions_menu(&mut self) {
        self.actions_menu = false;
    }

    /// The strip is being dragged: its height is stored on release.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The panel is being moved by its grip (the press has travelled far enough).
    pub fn is_moving_panel(&self) -> bool {
        self.grip.as_ref().is_some_and(|g| g.moving)
    }

    /// A press on the grip is held, moving yet or not.
    pub fn grip_held(&self) -> bool {
        self.grip.is_some()
    }

    /// While the panel is being moved: where the pointer is (window point),
    /// for the "Terminal panel" ghost.
    pub fn panel_ghost(&self) -> Option<(f32, f32)> {
        self.grip.as_ref().filter(|g| g.moving).map(|g| g.pos)
    }

    /// The Dock a finished move left, once. The app stores it; nothing else
    /// about a move is stored.
    pub fn take_dock_to_save(&mut self) -> Option<Dock> {
        self.dock_to_save.take()
    }

    /// A chip is being dragged (the press has travelled far enough).
    pub fn is_dragging_chip(&self) -> bool {
        self.chip.as_ref().is_some_and(|c| c.moving)
    }

    /// A press on a chip is held, dragging yet or not.
    pub fn chip_held(&self) -> bool {
        self.chip.is_some()
    }

    /// The Terminal whose chip is being dragged: its chip shows dimmed.
    pub fn dragged_chip(&self) -> Option<TerminalId> {
        self.chip.as_ref().filter(|c| c.moving).map(|c| c.id)
    }

    /// While a chip is dragged: its name and where the pointer is (window
    /// point), for the ghost.
    pub fn chip_ghost(&self) -> Option<(String, f32, f32)> {
        let c = self.chip.as_ref().filter(|c| c.moving)?;
        Some((self.roster.get(c.id)?.name.clone(), c.pos.0, c.pos.1))
    }

    /// Abandon a chip press or drag: nothing changes but the resize hold,
    /// which ends. Harmless with no chip held.
    pub fn cancel_chip(&mut self, scope: Option<&Scope>) {
        if let Some(c) = self.chip.take() {
            if c.moving {
                self.start_ghost_fade(&c);
                self.finish_move(scope);
            }
        }
    }

    /// The cancelled drag's ghost stays where it was let go and fades out.
    fn start_ghost_fade(&mut self, c: &ChipDrag) {
        if let Some(r) = self.roster.get(c.id) {
            self.ghost_fade = Some(GhostFade { name: r.name.clone(), pos: c.pos, started: std::time::Instant::now() });
        }
    }

    /// A cancelled chip drag's ghost while it fades: name, window point and
    /// opacity (1 down to 0) at `now`. `None` once it has gone.
    pub fn fading_ghost(&self, now: std::time::Instant) -> Option<(String, f32, f32, f32)> {
        let g = self.ghost_fade.as_ref()?;
        let alpha = ghost_alpha(now.saturating_duration_since(g.started));
        (alpha > 0.0).then(|| (g.name.clone(), g.pos.0, g.pos.1, alpha))
    }

    /// Abandon a grip press or move: the Dock the move began at comes back,
    /// the Terminals get their one resize, nothing is stored. Harmless with
    /// no press held.
    pub fn cancel_grip(&mut self, scope: Option<&Scope>) {
        if let Some(g) = self.grip.take() {
            if g.moving {
                self.set_dock(g.origin);
                self.finish_move(scope);
            }
        }
    }

    /// End the resize hold. Sized for the Dock it ended on first, so a
    /// Terminal that ended where it started isn't resized at all.
    fn finish_move(&mut self, scope: Option<&Scope>) {
        if scope.is_some() {
            self.sync(scope);
        }
        self.dragging = false;
    }

    pub fn update(&mut self, message: TerminalMessage, scope: Option<&Scope>) -> Task<Message> {
        match message {
            TerminalMessage::Wake => {
                // Take the wake first: a frame published after this notifies again.
                self.terminals.ack_wake();
                self.refresh_frame();
                let signals = self.terminals.take_signals();
                for (id, signal) in signals {
                    self.take_signal(id, &signal);
                }
            }
            TerminalMessage::MirrorAutoscroll => self.host_autoscroll_tick(),
            TerminalMessage::Window(size) => self.window = size,
            TerminalMessage::ToggleFocus => {
                let has = scope.is_some_and(|s| !self.owned_by(s).is_empty());
                match panel::toggle(scope.is_some(), self.panel.visible, has, self.focused) {
                    Toggle::Ignore => {}
                    Toggle::Show { create } => {
                        self.claude_focused = false;
                        self.panel.visible = true;
                        self.focused = true;
                        // JRST-839: no local shell; the App asks the Host.
                        if create && scope.is_some() {
                            return Task::done(Message::Terminal(TerminalMessage::NewIn(self.panel.focused_pane)));
                        }
                    }
                    Toggle::SetFocus(f) => {
                        self.focused = f;
                        self.claude_focused = false;
                    }
                }
            }
            TerminalMessage::Hover(slot, link) => {
                if let Some(pane) = self.panes.get_mut(slot) {
                    pane.set_hover(link);
                }
            }
            TerminalMessage::OpenLink { url, explicit } => {
                // `open` re-checks the scheme: nothing but http(s), or a safe explicit link, opens.
                super::links::open(&url, explicit);
            }
            // A chip being dragged over a pane is the drag's: the program
            // sees no motion, wheel or release from it.
            TerminalMessage::Wheel(..) | TerminalMessage::Mouse(..) if self.is_dragging_chip() => {}
            TerminalMessage::Wheel(slot, w) => {
                if let Some(id) = self.shown.get(slot).copied().flatten() {
                    if let Some(key) = self.host_key(id) {
                        self.host_wheel(id, key, w);
                    }
                }
            }
            TerminalMessage::Mouse(slot, m) => {
                if matches!(m.action, MouseAction::Press(_)) {
                    self.claude_focused = false;
                    self.focus_slot(slot);
                    self.focused = true;
                }
                if let Some(id) = self.shown.get(slot).copied().flatten() {
                    if let Some(key) = self.host_key(id) {
                        self.host_mouse(id, key, m);
                    }
                }
            }
            TerminalMessage::Focus(slot) => {
                self.claude_focused = false;
                self.focus_slot(slot);
                self.focused = true;
            }
            TerminalMessage::FocusTerminal => {
                if !self.focused {
                    return self.update(TerminalMessage::ToggleFocus, scope);
                }
            }
            TerminalMessage::FocusApp => {
                self.focused = false;
                self.claude_focused = false;
            }
            TerminalMessage::Moved(x, y) => self.pointer = Some((x, y)),
            TerminalMessage::PressedAt => {
                // Unknown until the pointer moves after focus was taken.
                let leaves = self.pointer.is_some_and(|(x, y)| self.press_leaves(x, y));
                if leaves {
                    self.focused = false;
                    self.claude_focused = false;
                }
            }
            TerminalMessage::DragStart => {
                let start_size = match self.dock {
                    Dock::Bottom => self.height(),
                    Dock::Left | Dock::Right => self.panel_width(),
                };
                self.drag = Some(Drag { start: None, kind: DragKind::Panel { start_size } });
            }
            TerminalMessage::ClaudeDragStart => {
                let start_size = self.claude_column();
                self.drag = Some(Drag { start: None, kind: DragKind::Claude { start_size } });
            }
            TerminalMessage::ResetClaudeWidth => {
                self.panel.claude.reset_width();
            }
            TerminalMessage::SplitDragStart { path, after, horizontal } => {
                let start = self.panel.tree.clone();
                self.drag = Some(Drag { start: None, kind: DragKind::Split { path, after, horizontal, start } });
            }
            TerminalMessage::ResetSplit(path) => {
                self.panel.tree = self.panel.tree.reset_split(&path);
            }
            TerminalMessage::DragMove(x, y) => {
                let body = self.body();
                let dock = self.dock;
                let panel_width = self.panel_width();
                if let Some(drag) = &mut self.drag {
                    match (&drag.kind, self.dock) {
                        (DragKind::Panel { start_size }, Dock::Bottom) => {
                            let start = *drag.start.get_or_insert(y);
                            self.panel.height = Some(panel::drag_height(*start_size, start, y));
                        }
                        (DragKind::Panel { start_size }, Dock::Left | Dock::Right) => {
                            let start = *drag.start.get_or_insert(x);
                            self.width = Some(panel::drag_width(dock, *start_size, start, x));
                        }
                        (DragKind::Claude { start_size }, _) => {
                            let start = *drag.start.get_or_insert(x);
                            self.panel.claude.set_width(panel::drag_claude_width(*start_size, start, x, panel_width));
                        }
                        (DragKind::Split { path, after, horizontal, start: tree }, dock) => {
                            let at = if *horizontal { x } else { y };
                            let start = *drag.start.get_or_insert(at);
                            self.panel.tree = tree.drag_divider(body, dock, path, *after, at - start);
                        }
                    }
                }
            }
            TerminalMessage::BodySize(size) => self.body = Some(size),
            TerminalMessage::DragEnd => self.drag = None,
            TerminalMessage::GripPress => {
                self.grip = Some(Grip { origin: self.dock, start: None, moving: false, pos: (0.0, 0.0), inside: true });
            }
            TerminalMessage::GripMove(x, y) => {
                let inside = x >= 0.0 && y >= 0.0 && x <= self.window.width && y <= self.window.height;
                let window = (self.window.width, self.window.height);
                let Some(g) = &mut self.grip else {
                    return Task::none();
                };
                g.pos = (x, y);
                g.inside = inside;
                let (sx, sy) = *g.start.get_or_insert((x, y));
                let starts = !g.moving && (x - sx).hypot(y - sy) >= GRIP_THRESHOLD;
                if starts {
                    g.moving = true;
                }
                let moving = g.moving;
                if starts {
                    self.dragging = true;
                }
                // The panel follows the nearest edge, live. Outside the window
                // it stays where it was: a release there reverts.
                if moving && inside {
                    let target = crate::window_arrangement::nearest_edge(window, (x, y));
                    if target != self.dock {
                        self.set_dock(target);
                    }
                }
            }
            TerminalMessage::GripLeft => {
                if let Some(g) = &mut self.grip {
                    g.inside = false;
                }
            }
            TerminalMessage::GripEnd => {
                if let Some(g) = self.grip.take() {
                    if g.moving {
                        if g.inside {
                            if self.dock != g.origin {
                                self.dock_to_save = Some(self.dock);
                            }
                            self.finish_move(scope);
                        } else {
                            self.set_dock(g.origin);
                            self.finish_move(scope);
                        }
                    }
                }
            }
            TerminalMessage::GripCancel => self.cancel_grip(scope),
            TerminalMessage::ChipPress(id, active) => {
                self.cancel_chip(scope);
                self.ghost_fade = None;
                self.chip = Some(ChipDrag::press(id, active));
            }
            TerminalMessage::ChipMove(x, y) => {
                let inside = x >= 0.0 && y >= 0.0 && x <= self.window.width && y <= self.window.height;
                let Some(c) = &mut self.chip else {
                    return Task::none();
                };
                if c.sample(x, y, inside) {
                    self.dragging = true;
                }
            }
            TerminalMessage::ChipLeft => {
                if let Some(c) = &mut self.chip {
                    c.inside = false;
                }
            }
            TerminalMessage::ChipEnd => {
                let Some(c) = self.chip.take() else {
                    return Task::none();
                };
                if !c.moving {
                    // Under the threshold it was a click on the chip.
                    return self.update(
                        if c.active { TerminalMessage::RenameStart(c.id) } else { TerminalMessage::Select(c.id) },
                        scope,
                    );
                }
                // Released on a Pane where the drop works: do it. Anywhere
                // else (outside the window, a gap, a refusal) nothing changes.
                let mut dropped = false;
                if c.inside {
                    self.chip = Some(c);
                    let target = self.chip_target();
                    let c = self.chip.take().expect("just set");
                    if let Some(DropTarget { pane, zone, verdict: Ok(_) }) = target {
                        if self.apply_drop(c.id, pane, zone).is_ok() {
                            self.focused = true;
                            dropped = true;
                        }
                    }
                    if !dropped {
                        self.start_ghost_fade(&c);
                    }
                } else {
                    self.start_ghost_fade(&c);
                }
                self.finish_move(scope);
            }
            TerminalMessage::ChipCancel => self.cancel_chip(scope),
            TerminalMessage::GhostFadeTick => {
                if self.fading_ghost(std::time::Instant::now()).is_none() {
                    self.ghost_fade = None;
                }
            }
            TerminalMessage::Hide => {
                self.cancel_grip(scope);
                self.cancel_chip(scope);
                self.panel.visible = false;
                self.focused = false;
            }
            // The App turns these into a Host `Create` (`host_create`); no
            // shell starts here.
            TerminalMessage::New | TerminalMessage::NewIn(_) => {}
            TerminalMessage::Select(id) => {
                self.renaming = None;
                if scope.is_some_and(|s| self.owned_by(s).contains(&id)) {
                    // Its group comes back: its split, or it alone.
                    self.panel.show(id);
                    self.reshow_panes();
                    self.focused = true;
                }
            }
            TerminalMessage::Pick(slot, id) => {
                self.renaming = None;
                if scope.is_some_and(|s| self.owned_by(s).contains(&id)) {
                    self.panel.leave_groups(id);
                    self.focus_slot(slot);
                    self.place(slot, id);
                    self.focused = true;
                }
            }
            TerminalMessage::ShowOnFocusedPane(id) => {
                if scope.is_some_and(|s| self.owned_by(s).contains(&id)) {
                    self.drop_on_focused_centre(id);
                }
            }
            TerminalMessage::ToggleMoveMenu => self.move_menu = !self.move_menu,
            TerminalMessage::MoveHere(id) => {
                self.move_menu = false;
                if let Some(scope) = scope {
                    self.move_into(id, scope);
                }
            }
            TerminalMessage::Split => {
                if scope.is_none() {
                    return Task::none();
                }
                // The focused pane splits along its longer side; the new pane
                // starts empty and the new shell takes it.
                let Some(slot) = self.panel.split(self.body(), self.dock) else {
                    return Task::none();
                };
                self.reshow_panes();
                self.panel.visible = true;
                self.focused = true;
                // The new Pane starts empty; the Host makes the Terminal for it.
                return Task::done(Message::Terminal(TerminalMessage::NewIn(slot)));
            }
            TerminalMessage::ShowClaudePanel => {
                self.actions_menu = false;
                if scope.is_none() {
                    return Task::none();
                }
                self.panel.claude.open();
                self.panel.visible = true;
                self.focus_after_opening_claude(scope);
            }
            TerminalMessage::ToggleClaudePanel => {
                if self.claude_visible() {
                    return self.update(TerminalMessage::CloseClaudePanel, scope);
                }
                return self.update(TerminalMessage::ShowClaudePanel, scope);
            }
            TerminalMessage::FocusClaudePanel => {
                if self.claude_visible() {
                    // The keyboard leaves the shell; Cmd+W reaches the app.
                    self.focused = false;
                    self.claude_focused = true;
                }
            }
            TerminalMessage::CloseClaudePanel => {
                self.claude_focused = false;
                self.panel.claude.close();
                self.claude_picker = false;
            }
            TerminalMessage::PinClaudePanel(session_id) => {
                self.panel.claude.pin(&session_id);
                self.claude_picker = false;
            }
            TerminalMessage::OpenPinnedClaudePanel(session_id) => {
                self.actions_menu = false;
                if scope.is_none() {
                    return Task::none();
                }
                self.panel.claude.open_pinned(&session_id);
                self.claude_picker = false;
                self.panel.visible = true;
                self.focus_after_opening_claude(scope);
            }
            TerminalMessage::ToggleClaudePicker => {
                self.claude_picker = !self.claude_picker;
            }
            TerminalMessage::FollowClaudePanel => {
                self.panel.claude.follow();
            }
            TerminalMessage::FocusPane(slot) => {
                self.claude_focused = false;
                self.renaming = None;
                self.panel.focus(slot);
                self.focused = true;
            }
            TerminalMessage::Unsplit => {
                self.actions_menu = false;
                self.panel.unsplit();
                self.reshow_panes();
            }
            // Resolved by the app into Close before it gets here.
            TerminalMessage::CloseFocusedPane => {}
            TerminalMessage::ToggleActionsMenu => self.actions_menu = !self.actions_menu,
            TerminalMessage::CloseActionsMenu => self.actions_menu = false,
            TerminalMessage::CyclePane(delta) => self.panel.cycle_focus(delta),
            TerminalMessage::RenameStart(id) => {
                if let Some(r) = self.roster.get(id) {
                    self.renaming = Some((id, r.name.clone()));
                    // The text field takes the keyboard, not the shell.
                    self.focused = false;
                    return iced::widget::operation::focus(terminal_panel::rename_input_id());
                }
            }
            TerminalMessage::RenameInput(s) => {
                if let Some((_, draft)) = self.renaming.as_mut() {
                    *draft = s;
                }
            }
            TerminalMessage::RenameSubmit => {
                if let Some((id, draft)) = self.renaming.take() {
                    if self.roster.rename(id, &draft) {
                        if let Some(r) = self.roster.get(id) {
                            self.outgoing.push(HostOp::Rename { key: r.key.clone(), name: r.name.clone() });
                        }
                    }
                    self.focused = true;
                }
            }
            TerminalMessage::RenameCancel => {
                if self.renaming.take().is_some() {
                    self.focused = true;
                }
            }
            TerminalMessage::Close(id) => {
                // Without the app's ask there is nothing to confirm with: an
                // idle Terminal closes at once, a busy one waits for the ask.
                if !self.close_needs_confirm(id) {
                    self.close(id);
                }
            }
            TerminalMessage::CloseConfirmed(id) => self.close(id),
            TerminalMessage::Restart(id) => {
                if !self.host_restart_ended(id) {
                    self.host_restart_exited(id);
                }
            }
            TerminalMessage::PickDir => {
                self.actions_menu = false;
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Folder for new Terminals")
                            .pick_folder()
                            .await
                            .map(|h| h.path().to_path_buf())
                    },
                    |dir| Message::Terminal(TerminalMessage::DirPicked(dir)),
                );
            }
            // The app stores it first and then calls `set_dir`.
            TerminalMessage::DirPicked(_) | TerminalMessage::ClearDir => {}
            // A move in progress takes the keyboard: Esc abandons it, and the
            // shell sees none of it.
            TerminalMessage::Key(Physical::Code(code), ..) if self.grip.is_some() || self.chip.is_some() => {
                if code == keyboard::key::Code::Escape {
                    self.cancel_grip(scope);
                    self.cancel_chip(scope);
                }
            }
            TerminalMessage::Key(Physical::Code(code), mods, text) => {
                match input::route(code, mods, text.as_deref()) {
                    Route::ToggleFocus => return self.update(TerminalMessage::ToggleFocus, scope),
                    Route::Hide => return self.update(TerminalMessage::Hide, scope),
                    Route::Palette => return Task::done(Message::OpenCommandPalette),
                    Route::Paste => {
                        return iced::clipboard::read()
                            .map(|s| Message::Terminal(TerminalMessage::Pasted(s)))
                    }
                    Route::CyclePane(delta) => self.panel.cycle_focus(delta),
                    // The answer comes from the Terminal's owner thread, which
                    // can take up to 500 ms if it is stuck: wait on a plain OS
                    // thread (not tokio) so `update` returns at once. No selection copies
                    // nothing, and nothing is sent to the program either way.
                    Route::Copy => {
                        if let Some(text) = self.focused_terminal().and_then(|id| self.host_selection_text(id)) {
                            return Task::done(Message::Terminal(TerminalMessage::Copied(Some(text))));
                        }
                        return Task::none();
                    }
                    // The app's own Tab switch. Focus follows `sync`: it stays
                    // with the Terminal while the new Tab shows a panel, and
                    // falls to the app on a page without one.
                    Route::Tab(i) => {
                        return Task::done(Message::Tab(crate::app::TabMessage::Focus(i)))
                    }
                    Route::CloseTab => {
                        return Task::done(Message::Tab(crate::app::TabMessage::CloseActive))
                    }
                    Route::NewTab => {
                        return Task::done(Message::Tab(crate::app::TabMessage::New))
                    }
                    Route::ReopenTab => {
                        return Task::done(Message::Tab(crate::app::TabMessage::ReopenClosed))
                    }
                    Route::CycleTab(delta) => {
                        return Task::done(Message::Tab(crate::app::TabMessage::Cycle(delta)))
                    }
                    Route::ToggleSidebar => return Task::done(Message::ToggleSidebar),
                    Route::NextNeedsYou => return Task::done(Message::GoToNextNeedsYouTerminal),
                    Route::ToggleClaudePanel => return self.update(TerminalMessage::ToggleClaudePanel, scope),
                    Route::OpenSessionArchive => return Task::done(Message::OpenSessionArchive),
                    Route::Send(key) => {
                        if let Some(id) = self.focused_terminal() {
                            if let Some(terminal_id) = self.host_key(id) {
                                self.host_input.push(Call::Key { terminal_id, key: input::host_key(key) });
                            }
                        }
                    }
                    Route::Ignore => {}
                }
            }
            TerminalMessage::Key(..) => {}
            // No text on the clipboard (an image, say) still goes through as an
            // empty paste: a bracketed-paste program sees `ESC[200~ESC[201~` and
            // can read the clipboard itself, the way Claude Code pulls in an
            // image. Without bracketed paste nothing is sent.
            TerminalMessage::Pasted(text) => {
                if let Some(id) = self.focused_terminal() {
                    self.paste_into(id, text.unwrap_or_default());
                }
            }
            TerminalMessage::Copied(Some(text)) if !text.is_empty() => {
                return iced::clipboard::write(text);
            }
            TerminalMessage::Copied(_) => {}
            TerminalMessage::GitTick => return self.git_tick(),
            TerminalMessage::ActivityTick => self.sample_activity(std::time::Instant::now()),
            TerminalMessage::GitLoaded(id, root, status) => {
                if let Some(w) = self.git.get_mut(&id) {
                    w.in_flight = false;
                    // A read of a folder the shell has since left is dropped.
                    if w.root.as_ref() == Some(&root) {
                        w.status = status;
                    }
                }
            }
            TerminalMessage::ToggleGitFiles(slot) => {
                self.git_files = if self.git_files == Some(slot) { None } else { Some(slot) };
            }
            TerminalMessage::CloseGitFiles => self.git_files = None,
            // The app opens the issue before handing the message here.
            TerminalMessage::OpenIssueRef { .. } | TerminalMessage::OpenTeam(_) => self.git_files = None,
        }
        Task::none()
    }

    /// Reconcile the engine and the canvas with the current strip and layout.
    /// Cheap when nothing changed: it sends only differences.
    pub fn sync(&mut self, scope: Option<&Scope>) {
        if scope.is_none() || !self.panel.visible {
            self.focused = false;
        }
        if scope.is_none() || !self.claude_visible() {
            self.claude_focused = false;
        }
        let on_screen = scope.is_some() && self.panel.visible;
        self.on_screen = on_screen;
        // The cell is measured once, when the panel is first on screen; Pane
        // sizes (the Host's `ReportSize`) come from it.
        if on_screen && self.cell.is_none() {
            let cell = terminal_panel::measure_cell(self.font);
            self.cell = Some(cell);
            for pane in &mut self.panes {
                pane.set_cell(cell);
            }
        }
        if let Some(s) = scope {
            let owned = self.owned_by(s);
            // Groups lose Terminals closed or moved to another Tab. With
            // nothing of the Tab's showing, its first Terminal's group
            // shows: its split, not the first Terminal pulled out of it.
            self.panel.tidy_groups(|id| owned.contains(&id));
            let shows_own = self.panel.slots().iter().flatten().any(|id| owned.contains(id));
            if let (false, Some(first)) = (shows_own, owned.first()) {
                self.panel.show(*first);
            }
            self.panel.reconcile(&owned);
        }
        let shown = if scope.is_some() { self.panel.slots() } else { [None; MAX_PANES] };
        let mut newly_shown = Vec::new();
        for (slot, ((new, old), pane)) in shown.iter().zip(self.shown.iter()).zip(self.panes.iter_mut()).enumerate() {
            if new != old {
                pane.reset();
                newly_shown.extend(*new);
                if self.git_files == Some(slot) {
                    self.git_files = None;
                }
            }
        }
        if !on_screen {
            self.git_files = None;
        }
        self.shown = shown;
        let visible_ids = &shown;
        // A Terminal that just took a Pane draws its mirror's frame at once.
        if on_screen {
            for id in newly_shown {
                self.refresh_frame_of(id);
            }
        }
        // Seen is handled: a Terminal on screen in a focused window loses its badge.
        if on_screen && self.window_focused {
            for id in visible_ids.iter().flatten() {
                self.attention.remove(id);
            }
        }
        let key = t::tok().key;
        if key != self.theme_key {
            self.theme_key = key;
            let theme = active_term_theme();
            // Host Terminals draw from mirrors, which keep the colours of
            // their snapshot unless told (JRST-871).
            self.mirrors.set_theme(&theme);
            for pane in &mut self.panes {
                pane.reset();
            }
        }
        for (slot, pane) in self.panes.iter_mut().enumerate() {
            pane.set_focused(self.focused && slot == self.panel.focused_pane);
        }
        if !self.focused {
            // A position seen before focus began may be stale by the time of a press.
            self.pointer = None;
        }
    }

    /// A drag started (chip or panel grip): hold every Terminal's grid resize
    /// until `end_drag`. `sync` keeps running; its resizes are held.
    pub fn begin_drag(&mut self) {
        self.dragging = true;
    }

    /// The drag ended, dropped or cancelled: each Terminal whose size ended
    /// different gets one resize. Harmless when no drag is on.
    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// Whether a drag is holding resizes back.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Apply the Terminal font from config, live. The cell is measured again;
    /// `sync` then resizes the shown Terminal's grid and PTY to it, and a
    /// hidden Terminal follows when it is next shown.
    pub fn set_font(&mut self, font: TermFont) {
        if font == self.font {
            return;
        }
        self.font = font;
        for pane in &mut self.panes {
            pane.set_font(font);
        }
        if self.cell.is_some() {
            let cell = terminal_panel::measure_cell(font);
            self.cell = Some(cell);
            for pane in &mut self.panes {
                pane.set_cell(cell);
            }
        }
    }

    /// Keyboard focus is in the Claude panel (the last click was inside it and
    /// it is on screen): Cmd+W closes the panel, not a Terminal or the Tab.
    pub fn claude_has_focus(&self) -> bool {
        self.claude_focused && !self.focused && self.claude_visible()
    }

    /// Opening the Claude panel: with a Terminal in the Tab the keyboard goes
    /// to it; with none there is nothing to focus, so the panel takes focus
    /// (Cmd+W then closes the panel, not the Tab).
    fn focus_after_opening_claude(&mut self, scope: Option<&Scope>) {
        let has_terminal = scope.is_some_and(|s| !self.strip(s).is_empty());
        self.focused = has_terminal;
        self.claude_focused = !has_terminal;
    }

    fn claude_visible(&self) -> bool {
        self.panel.visible && self.panel.claude.open
    }

    /// Whether key presses go to the Terminal instead of the app's shortcuts.
    pub fn takes_keys(&self, modal_open: bool) -> bool {
        panel::keys_go_to_terminal(self.focused, self.panel.visible, modal_open)
    }

    /// Which focus commands the palette offers on this page.
    pub fn palette_focus(&self, scope: Option<&Scope>) -> crate::palette_results::TerminalFocus {
        use crate::palette_results::TerminalFocus as F;
        match (scope, self.focused && self.panel.visible) {
            (None, _) => F::Unavailable,
            (Some(_), true) => F::Terminal,
            (Some(_), false) => F::App,
        }
    }

    /// What the focused pane's x sends: its Terminal's `Close`. `None` (a
    /// no-op) with no scope, a hidden panel or an empty pane.
    pub fn close_focused_pane_message(&self, scope: Option<&Scope>) -> Option<TerminalMessage> {
        if scope.is_none() || !self.panel.visible {
            return None;
        }
        self.panel.focused_terminal().map(TerminalMessage::Close)
    }

    /// Live Claude sessions for the palette, as the active Tab sees them.
    pub fn palette_claude_sessions(
        &self,
        scope: Option<&Scope>,
        live: &[crate::claude::watcher::LiveSession],
        home: Option<&str>,
    ) -> Vec<crate::palette_results::SearchableSession> {
        use crate::palette_results::{SearchableSession, SessionGroup};
        let Some(scope) = scope else { return Vec::new() };
        let g = crate::claude::panel::pick_groups(
            live,
            scope.tab.uuid(),
            |t| {
                self.roster
                    .records()
                    .iter()
                    .find(|r| r.id.0 == t)
                    .map_or_else(|| "a closed Terminal".to_string(), |r| r.name.clone())
            },
            home,
        );
        let to = |rows: Vec<crate::claude::panel::PickRow>, group| {
            rows.into_iter()
                .map(move |r| SearchableSession {
                    session_id: r.session_id,
                    title: r.title,
                    folder: r.folder,
                    place: r.place,
                    status: r.status,
                    group,
                })
                .collect::<Vec<_>>()
        };
        let mut out = to(g.this_tab, SessionGroup::ThisTab);
        out.extend(to(g.other_tabs, SessionGroup::OtherTabs));
        out.extend(to(g.outside, SessionGroup::Outside));
        out
    }

    /// Which Claude panel command is offered: Show or Hide by whether the
    /// panel is on screen; none without a page to scope it to.
    pub fn palette_claude_panel(&self, scope: Option<&Scope>) -> crate::palette_results::ClaudePanelCommand {
        use crate::palette_results::ClaudePanelCommand as C;
        if scope.is_none() {
            C::Hidden
        } else if self.claude_visible() {
            C::Hide
        } else {
            C::Show
        }
    }

    /// The panel is on screen for this page.
    pub fn panel_showing(&self, scope: Option<&Scope>) -> bool {
        scope.is_some() && self.panel.visible
    }

    /// This Tab's Terminals (name, in strip order) that the focused pane
    /// isn't showing, for the palette's "Show ‹Terminal› here". Empty when
    /// the panel isn't showing.
    pub fn palette_terminals(&self, scope: Option<&Scope>) -> Vec<(TerminalId, String)> {
        let Some(scope) = scope.filter(|s| self.panel_showing(Some(s))) else { return Vec::new() };
        let focused = self.panel.focused_terminal();
        self.strip(scope).into_iter().filter(|r| Some(r.id) != focused).map(|r| (r.id, r.name.clone())).collect()
    }

    /// Centre drop of `x` on the focused pane: a swap when `x` shows in
    /// another pane, else it replaces the focused pane's Terminal (or fills
    /// an empty pane). The displaced Terminal goes on its own; `x` leaves any
    /// parked group.
    fn drop_on_focused_centre(&mut self, x: TerminalId) {
        if self.apply_drop(x, self.panel.focused_pane, DropZone::Centre).is_ok() {
            self.renaming = None;
            self.focused = true;
        }
    }

    /// Every Terminal with a shell, with its foreground pid and which one is
    /// its Tab's most recently focused (for the Claude watcher, ADR 0004).
    /// `active` is the Tab whose panel is live; the others' focus comes from
    /// what was remembered while they were active, else their parked panel.
    pub fn claude_terminals(
        &mut self,
        active: Option<TabId>,
        parked: &crate::tab_state::Parked,
        host_pids: &std::collections::HashMap<String, i32>,
    ) -> Vec<TerminalFg> {
        if let Some((tab, id)) = active.zip(self.panel.focused_terminal()) {
            self.claude_focus.insert(tab, id);
        }
        let tabs: Vec<TabId> = self.roster.records().iter().map(|r| r.tab).collect();
        for tab in tabs {
            if self.claude_focus.contains_key(&tab) || Some(tab) == active {
                continue;
            }
            let from_parked = parked.get(tab).and_then(|p| p.panel.as_ref()).and_then(|stored| {
                PanelState::from_stored(stored, |key| self.roster.id_of_key(key)).focused_terminal()
            });
            if let Some(id) = from_parked {
                self.claude_focus.insert(tab, id);
            }
        }
        self.roster
            .records()
            .iter()
            .filter(|r| host_pids.contains_key(&r.key))
            .map(|r| TerminalFg {
                tab: r.tab.uuid(),
                terminal: r.id.0,
                // A Host Terminal's pid comes from the Host.
                foreground_pid: host_pids.get(&r.key).copied(),
                focused_in_tab: self.claude_focus.get(&r.tab) == Some(&r.id),
            })
            .collect()
    }

    /// What the active Tab's Claude panel shows now (`None` while it is
    /// closed or the Terminal panel it draws in is hidden).
    pub fn claude_screen(&self) -> Option<super::claude_panel::ClaudeMode> {
        claude_screen_of(self.panel.visible, &self.panel.claude)
    }

    /// Panes in the showing panel for this page, empty ones included; 0 when
    /// the panel isn't showing.
    pub fn palette_pane_count(&self, scope: Option<&Scope>) -> usize {
        if self.panel_showing(scope) { self.panel.pane_count() } else { 0 }
    }

    /// The Host-down panel in place of `panel_view`, same visibility and size;
    /// nothing in the panel state changes. `connecting` greys out Retry.
    pub fn host_down_view(&self, scope: Option<&Scope>, title: &str, why: &str, connecting: bool) -> Option<Element<'_, Message>> {
        scope?;
        if !self.panel.visible {
            return None;
        }
        Some(terminal_panel::host_down(self.dock, self.height(), self.panel_width(), title, why, connecting))
    }

    /// The "restart to update" panel (JRST-843): [`host_down_view`](Self::host_down_view)
    /// with its own button, or none when no restart is offered (`action` None
    /// keeps Retry, which re-checks after the user updated the app).
    pub fn host_outdated_view(&self, scope: Option<&Scope>, title: &str, why: &str, action: (&str, Message)) -> Option<Element<'_, Message>> {
        scope?;
        if !self.panel.visible {
            return None;
        }
        Some(terminal_panel::host_down_with(self.dock, self.height(), self.panel_width(), title, why, false, action))
    }

    /// The panel for the current strip, if it is showing.
    /// `other_tabs` is every open Tab's title in bar order, for the "Move in" list.
    pub fn panel_view(
        &self,
        scope: Option<&Scope>,
        other_tabs: &[(TabId, String)],
        claude: crate::claude::panel::Feed<'_>,
    ) -> Option<Element<'_, Message>> {
        let scope = scope?;
        if !self.panel.visible {
            return None;
        }
        let owned = self.owned_by(scope);
        let offer: Vec<(TerminalId, String)> = self
            .panel
            .unshown(&owned)
            .into_iter()
            .filter_map(|id| Some((id, self.roster.get(id)?.name.clone())))
            .collect();
        let contents = self.panel.tree.contents();
        let slots = (0..self.panel.pane_count())
            .map(|slot| {
                let id = self.shown[slot];
                let too_small = self.cell.is_some_and(|c| {
                    let (cols, rows) = self.grid(c, slot);
                    panel::too_small(cols, rows)
                });
                PaneView {
                    slot,
                    pane: id.map(|_| &self.panes[slot]),
                    too_small,
                    offer: if contents[slot].is_empty() { offer.clone() } else { Vec::new() },
                    notice: id.and_then(|id| {
                        let dead = self.terminals.frame(id).is_some_and(|f| f.dead);
                        let exited = self.is_exited(id);
                        let crashed = self.roster.key_of(id).is_some_and(|k| self.host_ended.contains(&k));
                        panel::pane_notice(exited, dead, crashed).map(|n| (id, n))
                    }),
                    held: id.and_then(|id| self.held_badge(id)).cloned(),
                    git: self.bar_folder(slot).filter(|_| !too_small).map(|folder| {
                        let (status, files) = self.git_summary(slot);
                        let issue = match status.as_ref().and_then(|s| s.head.as_ref()) {
                            Some(super::git::Head::Branch(b)) => super::git::branch_issue(b, &self.team_labels),
                            _ => None,
                        };
                        terminal_panel::GitBarView {
                            folder,
                            status,
                            files,
                            issue,
                            files_open: self.git_files == Some(slot),
                            team: id
                                .and_then(|id| self.roster.get(id))
                                .filter(|r| r.team != super::Scope::NO_TEAM)
                                .and_then(|r| Some((r.team.clone(), self.team_labels.get(&r.team)?.clone()))),
                        }
                    }),
                }
            })
            .collect();
        // One entry per group (VS Code), named after its first Terminal,
        // which renaming it renames. Its close button closes the focused pane.
        let order: Vec<TerminalId> = self.strip(scope).into_iter().map(|r| r.id).collect();
        let items = self
            .panel
            .strip_groups(&order)
            .into_iter()
            .filter_map(|g| {
                let first = *g.members.first()?;
                let r = self.roster.get(first)?;
                Some(StripItem {
                    id: first,
                    close: g.focused,
                    name: r.name.clone(),
                    active: g.showing,
                    exited: g.members.iter().all(|id| self.is_exited(*id)),
                    need: g.members.iter().find_map(|id| self.need_of(*id)),
                    dragging: self.dragged_chip() == Some(first),
                    editing: self
                        .renaming
                        .as_ref()
                        .filter(|(id, _)| *id == first)
                        .map(|(_, draft)| draft.clone()),
                })
            })
            .collect();
        let claude_view = self.panel.claude.open.then(|| self.claude_panel_view(&self.panel.claude.mode, scope, claude));
        let note = self
            .error
            .clone()
            .or_else(|| owned.is_empty().then(|| "none open".to_string()));
        let groups = self.movable(scope.tab, other_tabs);
        Some(terminal_panel::view(PanelView {
            move_groups: groups,
            move_open: self.move_menu,
            actions_open: self.actions_menu,
            tree: &self.panel.tree,
            slots,
            items,
            claude_panel: self.palette_claude_panel(Some(scope)),
            claude_view,
            items_empty: owned.is_empty(),
            claude_width: self.claude_column(),
            dir_label: self.dir_for(scope).zip(self.dir_is_own(scope)).map(|(d, own)| {
                let name =
                    d.file_name().map_or_else(|| d.display().to_string(), |n| n.to_string_lossy().into_owned());
                match (&scope.project, own) {
                    (Some(_), true) => format!("Project folder: {name}"),
                    (Some(_), false) => format!("Team folder: {name}"),
                    (None, _) => format!("Team folder: {name}"),
                }
            }),
            can_clear_dir: self.dir_is_own(scope) == Some(true),
            dir_blocked: scope.folder_unavailable(),
            note,
            dock: self.dock,
            height: self.height(),
            width: self.panel_width(),
        }))
    }

    /// What the Tab's Claude panel shows.
    fn claude_panel_view(
        &self,
        mode: &ClaudeMode,
        scope: &Scope,
        feed: crate::claude::panel::Feed<'_>,
    ) -> crate::views::claude_panel::ClaudePanelView {
        use crate::claude::panel::FollowingView;
        use crate::views::claude_panel::{ClaudePanelView, SessionHeader, Subject};
        let header = |card: &crate::claude::panel::Card| SessionHeader {
            session_id: card.session_id.clone(),
            title: card.title(feed.home),
            status: card.status_text(feed.now_ms),
            frozen: card.is_frozen(),
            last_from: None,
            transcript: crate::views::claude_panel::transcript::TranscriptView::new(feed.transcripts, &card.session_id),
            gauges: feed.gauges.panel(&card.session_id),
        };
        let (pinned, subject) = match mode {
            ClaudeMode::Following => match feed.ui.following(scope.tab.uuid()) {
                FollowingView::NoSession => (false, Subject::NoSession),
                FollowingView::Session { card, last_from } => {
                    let mut h = header(&card);
                    h.last_from = last_from.map(|t| {
                        self.roster
                            .records()
                            .iter()
                            .find(|r| r.id.0 == t)
                            .map_or_else(|| "a closed Terminal".to_string(), |r| r.name.clone())
                    });
                    (false, Subject::Session(h))
                }
            },
            ClaudeMode::Pinned(id) => match feed.ui.card(id) {
                Some(card) => (true, Subject::Session(header(card))),
                // Not seen since the app started (restored pin of a session
                // that has ended): still shown, as ended, never unpinned.
                None => (
                    true,
                    Subject::Session(SessionHeader {
                        session_id: id.clone(),
                        title: id.chars().take(8).collect(),
                        status: crate::claude::panel::ended_text(None),
                        frozen: true,
                        last_from: None,
                        transcript: crate::views::claude_panel::transcript::TranscriptView::new(feed.transcripts, id),
                        gauges: feed.gauges.panel(id),
                    }),
                ),
            },
        };
        // The picker is open on request, and always in the empty state.
        let picker = (self.claude_picker || matches!(subject, Subject::NoSession)).then(|| {
            crate::claude::panel::pick_groups(
                feed.live,
                scope.tab.uuid(),
                |t| {
                    self.roster
                        .records()
                        .iter()
                        .find(|r| r.id.0 == t)
                        .map_or_else(|| "a closed Terminal".to_string(), |r| r.name.clone())
                },
                feed.home,
            )
        });
        ClaudePanelView { pinned, subject, picker }
    }

    pub fn subscription(&self, modal_open: bool) -> Subscription<Message> {
        let wake = Subscription::run(|| {
            iced::stream::channel(1, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
                let rx = WAKE_RX.get().and_then(|m| m.lock().ok()?.take());
                if let Some(mut rx) = rx {
                    while rx.next().await.is_some() {
                        let _ = out.send(Message::Terminal(TerminalMessage::Wake)).await;
                    }
                }
                std::future::pending::<()>().await;
            })
        });
        let window = event::listen_with(|e, _status, _id| match e {
            iced::Event::Window(window::Event::Opened { size, .. })
            | iced::Event::Window(window::Event::Resized(size)) => {
                Some(Message::Terminal(TerminalMessage::Window(size)))
            }
            _ => None,
        });
        let mut subs = vec![wake, window];
        if self.drag.is_some() {
            subs.push(event::listen_with(|e, _status, _id| match e {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::Terminal(TerminalMessage::DragMove(position.x, position.y)))
                }
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(_)) => {
                    Some(Message::Terminal(TerminalMessage::DragEnd))
                }
                _ => None,
            }));
        }
        if self.grip.is_some() {
            subs.push(event::listen_with(|e, _status, _id| grip_event(&e)));
        }
        if self.ghost_fade.is_some() {
            // One frame at a time while the ghost fades (~60 per second).
            subs.push(
                iced::time::every(std::time::Duration::from_millis(16))
                    .map(|_| Message::Terminal(TerminalMessage::GhostFadeTick)),
            );
        }
        if self.chip.is_some() {
            subs.push(event::listen_with(|e, _status, _id| chip_event(&e)));
        }
        // The in-app sampler only reads local engines (none run any more; S6 deletes it).
        if !self.terminals.ids().is_empty() {
            subs.push(
                iced::time::every(ACTIVITY_INTERVAL).map(|_| Message::Terminal(TerminalMessage::ActivityTick)),
            );
        }
        if self.shown.iter().any(Option::is_some) || !self.terminals.ids().is_empty() {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(1))
                    .map(|_| Message::Terminal(TerminalMessage::GitTick)),
            );
        }
        if self.takes_keys(modal_open) || self.claude_has_focus() {
            // Needs the cursor position, which a press event doesn't carry.
            // Also runs while the Claude panel has focus, so a click outside
            // it clears that.
            subs.push(event::listen_with(|e, _status, _id| match e {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::Terminal(TerminalMessage::Moved(position.x, position.y)))
                }
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
                    Some(Message::Terminal(TerminalMessage::PressedAt))
                }
                _ => None,
            }));
        }
        if self.takes_keys(modal_open) {
            subs.push(event::listen_with(|e, _status, _id| match e {
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    physical_key,
                    modifiers,
                    text,
                    ..
                }) => Some(Message::Terminal(TerminalMessage::Key(
                    physical_key,
                    modifiers,
                    text.map(|t| t.to_string()),
                ))),
                _ => None,
            }));
        }
        Subscription::batch(subs)
    }

    /// What the window arrangement needs from here. `panel_shown` is whether
    /// the panel takes room (the caller knows the scope).
    fn inputs(&self, panel_shown: bool) -> Inputs {
        Inputs {
            window: (self.window.width, self.window.height),
            sidebar_side: self.sidebar_side,
            sidebar_width: self.sidebar,
            sidebar_collapsed: self.sidebar <= 0.0,
            dock: self.dock,
            panel_shown,
            side_width: self.width,
            bottom_height: self.panel.height,
            // Properties are a column of their own unless a side panel is
            // showing, which puts them inline (`properties_placement`).
            properties_column: self.properties_open && !(panel_shown && self.dock.is_side()),
        }
    }

    /// The window's regions for the panel's Dock and size, for a Tab whose
    /// panel is showing or not (`panel_showing`).
    pub fn arrangement(&self, scope: Option<&Scope>) -> Arrangement {
        arrange(&self.inputs(self.panel_showing(scope)))
    }

    /// The window's regions with the panel showing, whichever Tab is current.
    fn shown_arrangement(&self) -> Arrangement {
        arrange(&self.inputs(true))
    }

    fn height(&self) -> f32 {
        self.shown_arrangement().panel.map_or(0.0, |p| p.h)
    }

    /// Width of the panel docked at a side.
    fn panel_width(&self) -> f32 {
        self.shown_arrangement().panel.map_or(0.0, |p| p.w)
    }

    /// Whether a left press at window point (`x`, `y`) is outside the panel.
    fn press_leaves(&self, x: f32, y: f32) -> bool {
        panel::press_leaves_panel(&self.shown_arrangement(), x, y)
    }

    pub fn dock(&self) -> Dock {
        self.dock
    }

    /// Dock the panel. Every pane changes size, so each Terminal is resized.
    pub fn set_dock(&mut self, dock: Dock) {
        if self.dock != dock {
            self.dock = dock;
            self.body = None;
            self.drag = None;
        }
    }

    /// The requested right-docked width, for the app to store.
    pub fn width(&self) -> Option<f32> {
        self.width
    }

    pub fn set_width(&mut self, width: Option<f32>) {
        self.width = width;
    }

    /// The app sidebar collapsed or expanded: the panel's room changes, so
    /// the right-docked body is re-measured and each pane resized.
    /// Whether the current page is an issue or project detail with its
    /// Properties open: they then take a column of the page's width.
    pub fn set_properties_open(&mut self, open: bool) {
        self.properties_open = open;
    }

    pub fn set_sidebar_side(&mut self, side: SidebarSide) {
        if self.sidebar_side != side {
            self.sidebar_side = side;
            self.body = None;
        }
    }

    pub fn set_sidebar_width(&mut self, width: f32) {
        if self.sidebar != width {
            self.sidebar = width;
            self.body = None;
        }
    }

    /// Width a side-docked (left or right) panel takes from the page now (its
    /// edge handle included), or 0 when it isn't showing at a side.
    pub fn side_panel_width(&self, scope: Option<&Scope>) -> f32 {
        if self.dock.is_side() && self.panel_showing(scope) {
            self.panel_width()
        } else {
            0.0
        }
    }

    /// The Terminals the panel lists for `scope`: its Tab's.
    fn strip<'a>(&'a self, scope: &'a Scope) -> Vec<&'a super::roster::Record> {
        self.roster.of_tab(scope.tab).collect()
    }

    fn owned_by(&self, scope: &Scope) -> Vec<TerminalId> {
        self.strip(scope).into_iter().map(|r| r.id).collect()
    }

    /// Where new shells started at `scope` start: the project's folder, else
    /// the team's, else none (home).
    fn dir_for(&self, scope: &Scope) -> Option<&std::path::PathBuf> {
        self.dir_at(&scope.team, scope.project.as_deref())
    }

    fn dir_at(&self, team: &str, project: Option<&str>) -> Option<&std::path::PathBuf> {
        project.and_then(|p| self.project_dirs.get(p)).or_else(|| self.team_dirs.get(team))
    }

    /// Strip changes since the last call, for the app to store.
    pub fn take_record_changes(&mut self) -> Vec<crate::db::terminal_records::Change> {
        self.roster.take_changes()
    }

    /// Like `take_record_changes`, but only once the open Tabs are on disk: a
    /// record must never name a Tab id that `open_tabs` lacks, or the next
    /// launch purges it. While `tabs_saved` is false the changes stay queued.
    pub fn take_record_changes_if_tabs_saved(&mut self, tabs_saved: bool) -> Vec<crate::db::terminal_records::Change> {
        if tabs_saved {
            self.take_record_changes()
        } else {
            Vec::new()
        }
    }

    /// A strip name is being edited.
    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    pub fn set_team_dirs(&mut self, dirs: HashMap<String, std::path::PathBuf>) {
        self.team_dirs = dirs;
    }

    pub fn set_project_dirs(&mut self, dirs: HashMap<String, std::path::PathBuf>) {
        self.project_dirs = dirs;
    }

    /// Team id → identifier, for naming new Terminals.
    pub fn set_team_labels(&mut self, labels: HashMap<String, String>) {
        self.team_labels = labels;
    }

    /// New shells started at `scope` start in `dir`; the live shell of an Open Terminal doesn't
    /// move. A project's folder is its own: clearing it falls back to the
    /// team's, and setting the team's leaves it alone. Records that were
    /// started in an old folder follow it, so their next shell (Restart, or
    /// the next launch) starts in the new one, in whichever Tab they are:
    /// that includes the team's projects that use the team's folder.
    pub fn set_dir(&mut self, scope: &Scope, dir: Option<std::path::PathBuf>) {
        let starts = self.roster.starts_of_team(&scope.team);
        let before: Vec<Option<std::path::PathBuf>> =
            starts.iter().map(|p| self.dir_at(&scope.team, p.as_deref()).cloned()).collect();
        let (dirs, key) = match &scope.project {
            Some(p) => (&mut self.project_dirs, p),
            None => (&mut self.team_dirs, &scope.team),
        };
        match dir {
            Some(d) => dirs.insert(key.clone(), d),
            None => dirs.remove(key),
        };
        for (p, old) in starts.iter().zip(before) {
            let new = self.dir_at(&scope.team, p.as_deref()).cloned();
            if new != old {
                self.roster.retarget(&scope.team, p.as_deref(), old.as_deref(), new.as_deref());
                let text = |d: Option<&std::path::PathBuf>| d.map(|d| d.to_string_lossy().into_owned());
                self.outgoing.push(HostOp::Retarget {
                    team: scope.team.clone(),
                    project: p.clone(),
                    old: text(old.as_ref()),
                    new: text(new.as_ref()),
                });
            }
        }
    }

    /// Whether the strip of `scope` uses its own folder (true) or, on a
    /// project's strip, the team's (false). `None` when no folder applies.
    fn dir_is_own(&self, scope: &Scope) -> Option<bool> {
        match &scope.project {
            Some(p) if self.project_dirs.contains_key(p) => Some(true),
            Some(_) => self.team_dirs.contains_key(&scope.team).then_some(false),
            None => self.team_dirs.contains_key(&scope.team).then_some(true),
        }
    }

    /// Messages for the app to show as toasts since the last call: a shell
    /// that could not start in its folder and started in home instead.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// The Host roster's fact for a Terminal: present while the Host is up
    /// and the Terminal is Open (not Stopped).
    fn fact_of(&self, id: TerminalId) -> Option<&crate::terminal_list::HostFact> {
        let key = self.roster.key_of(id)?;
        self.host_facts.as_ref()?.get(&key)
    }

    /// The Terminal has a live shell on the Host.
    fn is_open(&self, id: TerminalId) -> bool {
        self.fact_of(id).is_some()
    }

    /// A program other than the shell is in the foreground, as the Host says.
    fn is_busy(&self, id: TerminalId) -> bool {
        self.fact_of(id).is_some_and(|f| f.busy)
    }

    /// The Pane or chip shows "exited": the Host reports the shell ended by
    /// itself, or this is a restored placeholder the Host has no shell for.
    fn is_exited(&self, id: TerminalId) -> bool {
        self.roster.key_of(id).is_some_and(|k| self.host_exited.contains(&k))
            || (self.roster.get(id).is_some_and(|r| r.shell) && !self.is_open(id))
    }

    /// Whether any Terminal, on any team and shown or hidden, is busy (the
    /// Host's roster; nothing while the link is down).
    pub fn any_busy(&self) -> bool {
        self.host_facts.as_ref().is_some_and(|f| f.values().any(|f| f.busy))
    }

    pub fn quit_plan(&self, host_busy: bool, fate: crate::host_client::quit::Fate, confirmed: bool) -> panel::QuitPlan {
        crate::host_client::quit::plan(host_busy, fate, confirmed, self.shutting_down)
    }

    /// A quit is under way: a second request is ignored and the keyboard is released.
    pub fn begin_quit(&mut self) {
        self.shutting_down = true;
        self.focused = false;
    }

    /// Closing a busy Terminal asks first; an idle or exited one doesn't.
    pub fn close_needs_confirm(&self, id: TerminalId) -> bool {
        self.is_busy(id)
    }

    /// The Terminal's name, for the ask.
    pub fn name_of(&self, id: TerminalId) -> Option<String> {
        self.roster.get(id).map(|r| r.name.clone())
    }

    /// The names of the busy Terminals in one Tab, for the Tab-close ask.
    pub fn busy_names(&self, tab: TabId) -> Vec<String> {
        self.roster
            .of_tab(tab)
            .filter(|r| self.is_busy(r.id))
            .map(|r| r.name.clone())
            .collect()
    }

    /// Stop every Terminal of one Tab at once, busy ones included: the Tab
    /// is closing.
    pub fn close_tab(&mut self, tab: TabId) {
        for id in self.roster.ids_of_tab(tab) {
            self.close(id);
        }
    }

    /// The Tab is closing but may come back: stop every shell and keep the
    /// records (names, folders) as unstarted Terminals, which start when a
    /// pane first shows them.
    pub fn stop_tab(&mut self, tab: TabId) {
        for id in self.roster.ids_of_tab(tab) {
            if !self.roster.get(id).is_some_and(|r| r.shell) {
                continue;
            }
            let Some(new) = self.roster.stop(id) else { continue };
            self.attention.remove(&id);
                    if self.renaming.as_ref().is_some_and(|(r, _)| *r == id) {
                self.renaming = None;
            }
            self.panel.replace_id(id, new);
        }
        for pane in &mut self.panes {
            pane.reset();
        }
        self.shown = self.panel.slots();
    }

    /// The Tab left the reopen history: delete its records.
    pub fn forget_tab(&mut self, tab: TabId) {
        for r in self.roster.of_tab(tab) {
            self.outgoing.push(HostOp::Forget { key: r.key.clone() });
        }
        self.close_tab(tab);
    }

    /// Stop a Terminal now. It leaves the strip at once; its shell is
    /// reaped in the background.
    fn close(&mut self, id: TerminalId) {
        self.roster.remove(id);
        self.attention.remove(&id);
        if self.renaming.as_ref().is_some_and(|(r, _)| *r == id) {
            self.renaming = None;
        }
        // Closing a split pane's Terminal removes its pane (the collapse
        // rule), and a parked split it was in shrinks or breaks up.
        self.panel.remove_terminal(id);
        self.panel.leave_groups(id);
        self.reshow_panes();
    }

    /// The panes were rearranged (a Terminal closed, an unsplit): every pane
    /// draws its Terminal's latest screen now. A Terminal that moved to
    /// another pane would otherwise show what that pane last drew until it
    /// next printed something. `sync` sends any new pane sizes.
    fn reshow_panes(&mut self) {
        for pane in &mut self.panes {
            pane.reset();
        }
        self.shown = self.panel.slots();
        self.refresh_frame();
    }

    /// Move `id` from another Tab into the Tab of `scope` (JRST-565). The
    /// Terminal stays Open: only its owner changes, so its name, folder,
    /// scrollback and program stay. It opens in the first empty pane, else
    /// the focused one, its Terminal going back to the strip on its own. The Tab it left removes its Pane (siblings grow) the next
    /// time that panel is shown (`reconcile` collapses it). Returns whether it
    /// moved.
    pub fn move_into(&mut self, id: TerminalId, scope: &Scope) -> bool {
        if !self.roster.reassign(id, scope.tab) {
            return false;
        }
        if let Some(key) = self.roster.key_of(id) {
            self.outgoing.push(HostOp::MoveToTab { key, tab: scope.tab.to_string() });
        }
        self.renaming = None;
        self.panel.visible = true;
        // The first empty Pane, else the focused one; the Terminal there goes
        // back to the strip on its own.
        let placed = self.panel.place_new(id);
        self.shown = self.panel.slots();
        self.panes[placed.pane].reset();
        self.focused = true;
        self.attention.remove(&id);
        true
    }

    /// Other Tabs' Terminals for the "Move in" list: for each of `tabs` (open
    /// Tabs in bar order, with their titles) that has any, its title and
    /// Terminals. The active Tab is never listed.
    pub fn movable(&self, active: TabId, tabs: &[(TabId, String)]) -> Vec<terminal_panel::MoveGroup> {
        tabs.iter()
            .filter(|(tab, _)| *tab != active)
            .filter_map(|(tab, title)| {
                let items: Vec<terminal_panel::MoveItem> = self
                    .roster
                    .of_tab(*tab)
                    .map(|r| terminal_panel::MoveItem {
                        id: r.id,
                        name: r.name.clone(),
                        busy: self.is_busy(r.id),
                        exited: self.is_exited(r.id),
                    })
                    .collect();
                (!items.is_empty()).then(|| terminal_panel::MoveGroup { title: title.clone(), items })
            })
            .collect()
    }

    /// A click on a sidebar row has just focused `tab`: show its panel if it
    /// has an open Terminal. The keyboard stays with the app.
    pub fn reveal_for_click(&mut self, tab: TabId) {
        let open = self.tab_open_count(tab);
        self.panel.visible = panel::visible_after_click(open, self.panel.visible);
    }

    /// How many of the Tab's Terminals have a live shell.
    pub fn tab_open_count(&self, tab: TabId) -> usize {
        self.roster
            .of_tab(tab)
            .filter(|r| self.is_open(r.id))
            .count()
    }

    /// Paste `text` into the focused pane's Terminal (no Enter) and give it the
    /// keyboard. False when the panel is hidden or the pane is empty or exited.
    pub fn type_into_focused(&mut self, text: String) -> bool {
        let Some(id) = self.focused_terminal().filter(|&id| self.panel.visible && self.is_open(id))
        else {
            return false;
        };
        self.paste_into(id, text);
        self.focused = true;
        true
    }

    /// Fold one attention signal from `id`'s program into its badge, and
    /// queue a banner when one is due.
    fn take_signal(&mut self, id: TerminalId, signal: &super::Signal) {
        let Some(name) = self.roster.get(id).map(|r| r.name.clone()) else { return };
        let prev = self.attention.get(&id).copied();
        let looked_at = self.on_screen && self.shown.contains(&Some(id));
        let next = attention::fold(prev, signal, self.watching(id));
        let alert = status::notify(prev, next, signal, &name, looked_at, self.window_focused);
        match next {
            Some(n) => self.attention.insert(id, n),
            None => self.attention.remove(&id),
        };
        if let Some(Notify { title, body }) = alert {
            self.alerts.push(TerminalAlert { id, title, body });
        }
    }

    /// Some Terminal is Open (a live shell), shown or not.
    pub fn any_open(&self) -> bool {
        self.host_facts.as_ref().is_some_and(|f| !f.is_empty())
    }

    /// One activity tick (see `ActivityProbe::sample`).
    fn sample_activity(&mut self, now: std::time::Instant) {
        let foregrounds = self.terminals.ids().into_iter().filter_map(|id| Some((id, self.terminals.foreground(id)?)));
        self.activity.sample(foregrounds, now);
    }

    /// The Terminals section's rows and counts, ordered, as of the last
    /// `refresh_list`. Every consumer (sidebar, Cmd+P, palette) reads this.
    pub fn list(&self) -> &crate::terminal_list::TerminalList {
        &self.list
    }

    /// Feed the list from the Host's roster (`None`: Host off or down).
    /// Returns whether it differs from what was held.
    pub fn set_host_facts(&mut self, facts: Option<std::collections::HashMap<String, crate::terminal_list::HostFact>>) -> bool {
        if self.host_facts == facts {
            return false;
        }
        self.host_facts = facts;
        true
    }

    /// JRST-825: which Host Terminals another device holds input of (badge
    /// text by Host id). Redraws the shown Panes when it changed.
    pub fn set_held_away(&mut self, held: std::collections::HashMap<String, String>) -> bool {
        if self.held_away == held {
            return false;
        }
        self.held_away = held;
        self.refresh_frame();
        true
    }

    /// JRST-845: the Host Terminals the roster marks as ended by a crash.
    /// Redraws the shown Panes when the set changed.
    pub fn set_host_ended(&mut self, marked: std::collections::HashSet<String>) -> bool {
        self.host_released.retain(|k| marked.contains(k));
        let ended: std::collections::HashSet<String> = marked.difference(&self.host_released).cloned().collect();
        if self.host_ended == ended {
            return false;
        }
        self.host_ended = ended;
        self.refresh_frame();
        true
    }

    /// JRST-869: the Host Terminals whose shell exited by itself. Redraws the
    /// shown Panes when the set changed.
    pub fn set_host_exited(&mut self, marked: std::collections::HashSet<String>) -> bool {
        if self.host_exited == marked {
            return false;
        }
        self.host_exited = marked;
        self.refresh_frame();
        true
    }

    /// Restart on a Pane of a Terminal whose shell exited by itself: the Host
    /// starts it again (in its working directory) and sends the new screen, so
    /// the mirror starts over, already attached. False if it is not such a Terminal.
    fn host_restart_exited(&mut self, id: TerminalId) -> bool {
        let Some(key) = self.roster.key_of(id) else { return false };
        if !self.host_exited.remove(&key) {
            return false;
        }
        self.mirrors.restart(&key);
        self.outgoing.push(HostOp::Restart { key });
        self.refresh_frame();
        true
    }

    /// Restart on a Pane of a Terminal a crash ended: let it attach (the Host
    /// starts it in its working directory). False if it is not such a Terminal.
    fn host_restart_ended(&mut self, id: TerminalId) -> bool {
        let Some(key) = self.roster.key_of(id) else { return false };
        if !self.host_ended.remove(&key) {
            return false;
        }
        self.host_released.insert(key);
        self.refresh_frame();
        true
    }

    /// The badge for a Terminal another device holds input of.
    fn held_badge(&self, id: TerminalId) -> Option<&String> {
        if self.held_away.is_empty() {
            return None;
        }
        self.held_away.get(&self.roster.key_of(id)?)
    }

    /// Rebuild `list` from every Open Terminal in every open Tab. `tabs` is
    /// each open Tab's id and title (Terminals of other Tabs are left out),
    /// `active` the Tab on screen. A Terminal that stopped, closed or lost its
    /// Tab drops its per-Terminal list state here.
    pub fn refresh_list(&mut self, tabs: &[(TabId, String)], active: Option<TabId>, now: std::time::Instant) {
        let snaps = self.list_snapshots(tabs, active);
        // A Terminal that left the snapshot (closed, stopped, its Tab closed)
        // loses its reading now, not on the next tick.
        self.activity.retain_terminals(|id| snaps.iter().any(|s| s.id == id));
        self.list = self.list_state.build(&snaps, now);
    }

    /// One snapshot per Open Terminal (live shell, not exited) in an open
    /// Tab, in Tab bar order then strip order.
    fn list_snapshots(
        &self,
        tabs: &[(TabId, String)],
        active: Option<TabId>,
    ) -> Vec<crate::terminal_list::TerminalSnapshot> {
        use crate::terminal_list as tl;
        let focused = self.focused_terminal().filter(|_| self.on_screen);
        let mut snaps = Vec::new();
        for (tab, title) in tabs {
            let mut records: Vec<&super::roster::Record> = self.roster.of_tab(*tab).collect();
            // A Tab of Host Terminals only is ordered by the Host's position.
            if let Some(facts) = &self.host_facts {
                let all_hosted = !records.is_empty() && records.iter().all(|r| !r.shell && facts.contains_key(&r.key));
                if all_hosted {
                    records.sort_by_key(|r| facts[&r.key].position);
                }
            }
            for r in records {
                if !r.shell {
                    let Some(fact) = self.host_facts.as_ref().and_then(|f| f.get(&r.key)).filter(|_| self.hosted.contains(&r.key))
                    else {
                        continue;
                    };
                    snaps.push(tl::TerminalSnapshot {
                        id: r.id,
                        tab_id: *tab,
                        tab_title: title.clone(),
                        name: fact.name.clone(),
                        current: Some(*tab) == active && focused == Some(r.id),
                        need: fact.need,
                        busy: fact.busy,
                        fg_pgid: None,
                        report: None,
                        cpu_active: false,
                        cpu_active_at: None,
                        program_title: String::new(),
                        branch_issue: None,
                        program_name: String::new(),
                        kind: ProgramKind::Generic,
                        fixed: Some(fact.bucket),
                    });
                    continue;
                }
                // One read of the foreground per Terminal: group, busy and
                // report validity come from the same `tcgetpgrp`.
                let Some(fg) = self.terminals.foreground(r.id) else { continue };
                let report = fg.report;
                let act = self.activity.get(r.id);
                let branch_issue = self
                    .git
                    .get(&r.id)
                    .and_then(|w| w.status.as_ref())
                    .and_then(|s| match s.head.as_ref() {
                        Some(super::git::Head::Branch(b)) => super::git::branch_issue(b, &self.team_labels),
                        _ => None,
                    })
                    .map(|i| i.label);
                snaps.push(tl::TerminalSnapshot {
                    id: r.id,
                    tab_id: *tab,
                    tab_title: title.clone(),
                    name: r.name.clone(),
                    current: Some(*tab) == active && focused == Some(r.id),
                    need: self.attention.get(&r.id).copied(),
                    busy: fg.busy,
                    fg_pgid: fg.pgid,
                    report: report.as_ref().map(|p| tl::ReportedState { state: p.state, pgid: p.pgid }),
                    cpu_active: act.is_some_and(|a| a.cpu_active),
                    cpu_active_at: act.and_then(|a| a.cpu_active_at),
                    kind: act.map_or(ProgramKind::Generic, |a| a.kind),
                    program_title: report.as_ref().map(|p| p.title.clone()).unwrap_or_default(),
                    program_name: act
                        .and_then(|a| a.name.clone())
                        .or_else(|| report.map(|p| p.app))
                        .unwrap_or_default(),
                    branch_issue,
                    fixed: None,
                });
            }
        }
        snaps
    }

    /// The program's last status report in `id`, with its foreground pgid.
    pub fn program_report(&self, id: TerminalId) -> Option<super::ProgramReport> {
        self.terminals.program_report(id)
    }

    /// The person can see `id` now: it is in a pane of the panel on screen
    /// and the window has focus.
    fn watching(&self, id: TerminalId) -> bool {
        self.window_focused && self.on_screen && self.shown.contains(&Some(id))
    }

    /// The app window gained or lost focus.
    pub fn set_window_focused(&mut self, focused: bool) {
        self.window_focused = focused;
        if !focused {
            self.cancel_grip(None);
            self.cancel_chip(None);
        }
    }

    /// The Host sent a `notify` for its Terminal `key`: queue the banner it
    /// decided. A key with no local record is dropped (click can't reveal it).
    pub fn host_notify(&mut self, key: &str, title: String, body: String) -> bool {
        let Some(id) = self.id_of_key(key) else { return false };
        self.alerts.push(TerminalAlert { id, title, body });
        true
    }

    /// Banners queued since the last call, oldest first.
    pub fn take_alerts(&mut self) -> Vec<TerminalAlert> {
        std::mem::take(&mut self.alerts)
    }

    /// The most pressing need among one Tab's Terminals.
    pub fn tab_need(&self, tab: TabId) -> Option<Need> {
        attention::strongest(self.roster.of_tab(tab).filter_map(|r| self.need_of(r.id)))
    }

    /// What `id` waits on the person for: local attention for a local
    /// Terminal, the Host roster's need for a hosted one (JRST-868).
    fn need_of(&self, id: TerminalId) -> Option<Need> {
        if let Some(need) = self.attention.get(&id) {
            return Some(*need);
        }
        let key = &self.roster.get(id)?.key;
        if !self.hosted.contains(key) {
            return None;
        }
        self.host_facts.as_ref()?.get(key)?.need
    }

    /// The Tab `id` belongs to, for the app to focus it.
    pub fn tab_of(&self, id: TerminalId) -> Option<TabId> {
        self.roster.get(id).map(|r| r.tab)
    }

    /// Bring `id` to the person: show the panel, give it the keyboard and
    /// clear its Need. A Terminal already in a Pane just takes focus there.
    /// One in the strip but in no Pane brings back the split it was last
    /// part of (or shows alone), and the split on screen is put away to come
    /// back later; it never takes over the focused Pane. Every way of
    /// picking a Terminal (banner, Terminals section, Cmd+K, Cmd+P) ends
    /// here once its Tab is open. Nothing happens unless the Tab of `scope`
    /// has it.
    pub fn reveal(&mut self, id: TerminalId, scope: Option<&Scope>) {
        if !scope.is_some_and(|s| self.owned_by(s).contains(&id)) {
            return;
        }
        self.renaming = None;
        self.panel.visible = true;
        if !self.shown.contains(&Some(id)) {
            self.panel.show(id);
            self.reshow_panes();
        } else {
            self.panel.show(id);
        }
        self.focused = true;
        self.attention.remove(&id);
    }

    fn focused_terminal(&self) -> Option<TerminalId> {
        self.shown[self.panel.focused_pane.min(MAX_PANES - 1)]
    }

    fn focus_slot(&mut self, slot: usize) {
        self.panel.focus(slot);
    }

    /// Put `id` in `slot` of the panel (moving it out of any other pane).
    fn place(&mut self, slot: usize, id: TerminalId) {
        self.panel.assign(slot, id);
        self.shown = self.panel.slots();
        self.panes[slot].reset();
    }

    /// The panel body (every pane, strip excluded) in pixels.
    fn body(&self) -> (f32, f32) {
        match self.dock {
            Dock::Bottom => panel::panes_beside_claude(panel::pane_pixels(&self.shown_arrangement()), self.claude_column()),
            // Measured with the Claude column already beside it.
            Dock::Left | Dock::Right => match self.body {
                Some(b) => (b.width, b.height),
                None => panel::panes_beside_claude(panel::pane_pixels(&self.shown_arrangement()), self.claude_column()),
            },
        }
    }

    /// Width of the Claude column beside the Panes; 0 while the panel is closed.
    fn claude_column(&self) -> f32 {
        if self.panel.claude.open {
            panel::claude_column_width(self.panel.claude.width, self.panel_width())
        } else {
            0.0
        }
    }

    /// Size in cells of the pane in `slot`.
    fn grid(&self, cell: (f32, f32), slot: usize) -> (u16, u16) {
        let size = self.panel.pane_size(self.body(), self.dock, slot);
        let (w, h) = panel::pane_content(size);
        let bar = if self.has_bar(slot) { terminal_panel::GIT_BAR_HEIGHT } else { 0.0 };
        panel::grid_for(w, (h - bar).max(0.0), cell.0, cell.1)
    }

    /// What the bar under this slot draws, and the file list behind its counts
    /// (local reads only: the Host sends counts, JRST-832).
    fn git_summary(&self, slot: usize) -> (Option<terminal_panel::GitSummary>, Option<Arc<super::git::GitStatus>>) {
        if let Some(bar) = self.host_bar(slot) {
            return (Some(terminal_panel::GitSummary::from_host(bar)), None);
        }
        match self.git_status(slot) {
            Some(s) => (Some(terminal_panel::GitSummary::from_status(s)), Some(s.clone())),
            None => (None, None),
        }
    }

    /// The Host's git bar for the Terminal in this slot, when it is a Host Terminal.
    fn host_bar(&self, slot: usize) -> Option<&Arc<jait_proto::control::GitBar>> {
        let id = self.shown.get(slot).copied().flatten()?;
        self.host_git.get(&self.host_key(id)?)
    }

    /// JRST-832: the Host's git bars changed (an event, or the link dropped).
    pub fn set_host_bars(&mut self, bars: HashMap<String, Arc<jait_proto::control::GitBar>>) {
        self.host_git = bars;
    }

    /// What git said about the folder of the Terminal in this slot, when it is in a work tree.
    fn git_status(&self, slot: usize) -> Option<&Arc<super::git::GitStatus>> {
        let id = self.shown.get(slot).copied().flatten()?;
        if self.host_key(id).is_some() {
            return None;
        }
        let w = self.git.get(&id)?;
        w.root.as_ref()?;
        w.status.as_ref()
    }

    /// The folder the bar under this slot's Terminal names: the work tree
    /// it is in, else the shell's own folder. `None` (no bar) until the
    /// shell's folder has been read once.
    fn bar_folder(&self, slot: usize) -> Option<std::path::PathBuf> {
        let id = self.shown.get(slot).copied().flatten()?;
        if self.host_key(id).is_some() {
            // A Host Terminal: the Host's repo root, no bar outside a repo.
            return self.host_bar(slot).map(|b| std::path::PathBuf::from(&b.root));
        }
        let w = self.git.get(&id)?;
        w.root.clone().or_else(|| w.cwd.clone())
    }

    fn has_bar(&self, slot: usize) -> bool {
        self.bar_folder(slot).is_some()
    }

    /// Follow each shown shell's folder and start the git reads that are
    /// due: the shell moved to another work tree, a program just gave the
    /// prompt back, or `GIT_POLL` passed. One read per Terminal at a time.
    fn git_tick(&mut self) -> Task<Message> {
        let live = self.terminals.ids();
        self.git.retain(|id, _| live.contains(id));
        let now = std::time::Instant::now();
        let mut tasks = Vec::new();
        // Every live Terminal is followed; those in no Pane read slowly.
        for id in live {
            let shown = self.on_screen && self.shown.contains(&Some(id));
            // A Host Terminal's bar comes from the Host: no git runs here (JRST-832).
            if self.host_key(id).is_some() {
                continue;
            }
            if self.terminals.is_exited(id) {
                continue;
            }
            let Some(pid) = self.terminals.pid(id) else { continue };
            let busy = self.terminals.is_busy(id);
            let w = self.git.entry(id).or_default();
            let finished = w.busy && !busy;
            w.busy = busy;
            // A Terminal in no shown Pane is only looked at when its slow
            // interval is up or a program just gave the prompt back: the
            // 1 s tick costs it no folder or git work otherwise.
            let interval_due = git_read_due(shown, w.read_at, now);
            if !shown && !interval_due && !finished {
                continue;
            }
            // A folder that can't be read keeps the last one.
            let root = match super::git::live_cwd(pid) {
                Some(cwd) => {
                    let root = super::git::repo_root(&cwd);
                    w.cwd = Some(cwd);
                    root
                }
                None => w.root.clone(),
            };
            let moved = root != w.root;
            if moved {
                w.root = root.clone();
                w.status = None;
            }
            let Some(root) = root else {
                // Nothing to read here; look again after the interval.
                w.read_at = Some(now);
                continue;
            };
            let due = moved || finished || interval_due;
            if !due || w.in_flight {
                continue;
            }
            w.in_flight = true;
            w.read_at = Some(now);
            let key = root.clone();
            tasks.push(Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || super::git::read(&root)).await.ok().flatten()
                },
                move |status| Message::Terminal(TerminalMessage::GitLoaded(id, key.clone(), status.map(Arc::new))),
            ));
        }
        Task::batch(tasks)
    }

    /// JRST-826: what a New Terminal asks of the Host: the `Create` call and
    /// the Pane it will take. Opens the panel like a local New does.
    pub fn host_create(&mut self, message: &TerminalMessage, scope: &Scope) -> Option<(jait_proto::control::Call, usize)> {
        let slot = match message {
            TerminalMessage::New => self.panel.slot_for_new(),
            TerminalMessage::NewIn(slot) => *slot,
            _ => return None,
        };
        self.panel.visible = true;
        self.focused = true;
        let label = self.team_labels.get(&scope.team).map(String::as_str);
        let name = {
            let taken: Vec<&str> = self.roster.of_tab(scope.tab).map(|r| r.name.as_str()).collect();
            super::roster::default_name(label, &taken)
        };
        if let Some(note) = self.dir_for(scope).and_then(|d| unusable_dir_notice(d)) {
            if !self.notices.contains(&note) {
                self.notices.push(note);
            }
        }
        let cwd = self.dir_for(scope).map(|d| d.to_string_lossy().into_owned());
        let has_team = scope.team != Scope::NO_TEAM;
        let call = jait_proto::control::Call::Create {
            tab_id: scope.tab.to_string(),
            name,
            cwd,
            team_id: has_team.then(|| scope.team.clone()),
            project_id: scope.project.clone(),
        };
        Some((call, slot))
    }

    /// JRST-826: the Host made this Terminal for `scope`; show it in `slot`
    /// as soon as it is in the strip (`host_adopt`, from the roster delta).
    pub fn host_expect(&mut self, key: String, scope: Scope, slot: usize) {
        self.roster.set_start(&key, &scope.team, scope.project.as_deref());
        self.expected.push((key, scope, slot));
    }

    /// JRST-826: put a Host Terminal in the strip. Its team and project come
    /// from the Tab's other Terminals (or the ask that made it).
    pub fn host_adopt(&mut self, key: &str, name: &str, tab: TabId) {
        if self.roster.id_of_key(key).is_some() {
            return;
        }
        let (team, project) = match self.expected.iter().find(|(k, ..)| k == key) {
            Some((_, scope, _)) => (scope.team.clone(), scope.project.clone()),
            None => self
                .roster
                .of_tab(tab)
                .next()
                .map(|r| (r.team.clone(), r.project.clone()))
                .unwrap_or_else(|| (Scope::NO_TEAM.to_string(), None)),
        };
        self.roster.adopt(key.to_string(), tab, team, project, name.to_string());
        self.hosted.insert(key.to_string());
    }

    /// JRST-826: show the Terminals asked of the Host that are now in the
    /// strip. Returns whether any was placed.
    pub fn host_place_expected(&mut self) -> bool {
        let mut placed = false;
        let mut waiting = Vec::new();
        for (key, scope, slot) in std::mem::take(&mut self.expected) {
            match self.roster.id_of_key(&key) {
                Some(id) => {
                    self.panel.visible = true;
                    self.focused = true;
                    self.focus_slot(slot);
                    self.place(self.panel.focused_pane, id);
                    placed = true;
                }
                None => waiting.push((key, scope, slot)),
            }
        }
        self.expected = waiting;
        placed
    }

    /// JRST-826: the Host closed (or no longer has) this Terminal: drop it
    /// from the strip and its Pane.
    pub fn host_closed(&mut self, key: &str) {
        self.hosted.remove(key);
        self.expected.retain(|(k, ..)| k != key);
        if let Some(id) = self.roster.id_of_key(key) {
            self.close(id);
        }
    }

    /// JRST-826: a name the Host has changed.
    pub fn host_renamed(&mut self, key: &str, name: &str) {
        if let Some(id) = self.roster.id_of_key(key) {
            self.roster.rename(id, name);
        }
    }

    /// The (key, name) of every record, for reconciling with the Host.
    pub fn record_names(&self) -> Vec<(String, String, String)> {
        self.roster.records().iter().map(|r| (r.key.clone(), r.name.clone(), r.tab.to_string())).collect()
    }

    pub fn key_of(&self, id: TerminalId) -> Option<String> {
        self.roster.key_of(id)
    }

    pub fn id_of_key(&self, key: &str) -> Option<TerminalId> {
        self.roster.id_of_key(key)
    }

    /// JRST-827: move `id` to place `index` within its Tab (clamped). The
    /// Host hears of it through `take_outgoing`.
    pub fn reorder(&mut self, id: TerminalId, index: usize) -> bool {
        if !self.roster.move_to_index(id, index) {
            return false;
        }
        if let Some(key) = self.roster.key_of(id) {
            let index = self.tab_index_of(id).unwrap_or(index) as u32;
            self.outgoing.push(HostOp::Reorder { key, index });
        }
        true
    }

    fn tab_index_of(&self, id: TerminalId) -> Option<usize> {
        let tab = self.roster.get(id)?.tab;
        self.roster.of_tab(tab).position(|r| r.id == id)
    }

    /// JRST-827: the Host moved this Terminal to `tab`. Returns whether it moved.
    pub fn host_retab(&mut self, key: &str, tab: TabId) -> bool {
        self.roster.retab_from_host(key, tab)
    }

    /// JRST-827: lay out a Tab's strip in the Host's order.
    pub fn host_order(&mut self, tab: TabId, keys: &[String]) -> bool {
        self.roster.set_tab_order(tab, keys)
    }

    /// Host calls the strip's changes call for since the last take.
    pub fn take_outgoing(&mut self) -> Vec<HostOp> {
        std::mem::take(&mut self.outgoing)
    }

    fn refresh_frame(&mut self) {
        let ids: Vec<TerminalId> = self.shown.iter().flatten().copied().collect();
        for id in ids {
            self.refresh_frame_of(id);
        }
    }

    fn refresh_frame_of(&mut self, id: TerminalId) {
        let Some(slot) = self.shown.iter().position(|p| *p == Some(id)) else {
            return;
        };
        // Panes draw only from the Host mirrors (JRST-820).
        let mirrored = self.roster.key_of(id).and_then(|key| self.mirrors.frame(&key));
        if let Some(frame) = mirrored {
            // JRST-825: held by another device, the mirror is at that
            // device's size: draw it letterboxed.
            let held = self.held_badge(id).is_some();
            self.panes[slot].set_letterbox(held);
            self.panes[slot].show(frame);
        }
    }

    /// Binary messages from the Host. Redraws the shown Panes only when a
    /// mirror got new bytes; returns whether it did.
    pub fn host_binary(&mut self, messages: &[Vec<u8>]) -> bool {
        if self.mirrors.is_empty() || !self.mirrors.on_binary(messages, &active_term_theme()) {
            return false;
        }
        self.refresh_frame();
        true
    }

    /// The calls that attach only the shown Panes' Host Terminals (the active
    /// Tab's, ADR 0011) and detach the rest. `state_of` gives `Some(open)` for
    /// a key the Host lists, `None` otherwise. Mirrors of Terminals the Host
    /// dropped are forgotten.
    pub fn host_attach_plan(&mut self, state_of: impl Fn(&str) -> Option<bool>) -> Vec<crate::host_client::attach::Op> {
        if self.mirrors.is_empty() && self.shown.iter().all(Option::is_none) {
            return Vec::new();
        }
        self.mirrors.retain(|key| state_of(key).is_some());
        let wanted: Vec<(String, bool)> = self
            .shown
            .iter()
            .flatten()
            .filter_map(|id| self.roster.key_of(*id))
            .filter(|key| !self.host_ended.contains(key))
            .filter_map(|key| state_of(&key).map(|open| (key, open)))
            .collect();
        self.mirrors.plan(&wanted)
    }

    /// A Resume answered NotFound: the mirror starts over (the caller attaches).
    pub fn host_restart(&mut self, key: &str) -> bool {
        self.mirrors.restart(key)
    }

    /// With the full roster in: hello-resumed mirrors the Host skipped plan again.
    pub fn host_settle(&mut self, is_open: impl Fn(&str) -> bool) {
        if self.mirrors.has_hello_pending() {
            self.mirrors.settle_hello(is_open);
        }
    }

    /// The connection ended. Mirrors keep their pictures; the shown ones'
    /// resume points go into the next hello (`host_client::resume`).
    pub fn host_link_lost(&mut self) {
        if self.mirrors.is_empty() {
            return;
        }
        let wanted: Vec<String> = self.shown.iter().flatten().filter_map(|id| self.roster.key_of(*id)).collect();
        crate::host_client::resume::publish(self.mirrors.link_lost(&wanted));
    }

    /// A connection was accepted: mirrors named in its hello are attached.
    pub fn host_link_up(&mut self) {
        let points = crate::host_client::resume::current();
        if !points.is_empty() {
            self.mirrors.link_up(&points);
            crate::host_client::resume::publish(Default::default());
        }
    }

    /// JRST-824: what the Host should be told about the shown Panes whose
    /// Terminal `in_host` knows: each Pane's grid (not while the cell is
    /// unmeasured or the Pane is too small, as for a local PTY), and the
    /// focused Pane's Terminal when the person is looking at it.
    pub fn host_wants(&self, in_host: impl Fn(&str) -> bool) -> crate::host_client::report::Wanted {
        let mut want = crate::host_client::report::Wanted { holding: self.is_dragging(), ..Default::default() };
        if !self.on_screen {
            return want;
        }
        if let Some(cell) = self.cell {
            let round = |v: f32| v.round().clamp(1.0, f32::from(u16::MAX)) as u16;
            for (slot, id) in self.shown.iter().enumerate() {
                let Some(key) = id.and_then(|id| self.roster.key_of(id)).filter(|k| in_host(k)) else { continue };
                let (cols, rows) = self.grid(cell, slot);
                if !panel::too_small(cols, rows) {
                    want.sizes.push((key, (cols, rows, round(cell.0), round(cell.1))));
                }
            }
        }
        if self.window_focused && !self.claude_focused {
            want.focus = self.shown[self.panel.focused_pane.min(MAX_PANES - 1)]
                .and_then(|id| self.roster.key_of(id))
                .filter(|k| in_host(k));
        }
        want
    }

    /// The Host's key for `id`: every Terminal is a Host Terminal. `None`
    /// only for an id with no record.
    fn host_key(&self, id: TerminalId) -> Option<String> {
        self.roster.key_of(id)
    }

    fn paste_into(&mut self, id: TerminalId, text: String) {
        if let Some(terminal_id) = self.host_key(id) {
            self.host_input.push(Call::Paste { terminal_id, text });
        }
    }

    /// A wheel over a Host Terminal: to the Host while the program owns it
    /// (mouse tracking or a full-screen program), else it scrolls the
    /// mirror's own history.
    fn host_wheel(&mut self, id: TerminalId, key: String, w: WheelInput) {
        if self.mirrors.wheel_to_host(&key) {
            self.host_input.push(Call::Wheel { terminal_id: key, wheel: input::host_wheel(w) });
        } else if self.mirrors.scroll_local(&key, w) {
            self.refresh_frame_of(id);
        }
    }

    /// Input for Host Terminals since the last call, oldest first. The app
    /// sends each as an untracked call.
    pub fn host_input(&mut self) -> std::vec::Drain<'_, Call> {
        self.host_input.drain(..)
    }

    /// A pointer event over a Host Terminal. Selection stays on the mirror and
    /// is never sent to the Host (JRST-822); only a program that tracks the
    /// mouse hears it (JRST-823).
    fn host_mouse(&mut self, id: TerminalId, key: String, m: MouseInput) {
        match self.mirrors.mouse(&key, m) {
            Some(jait_term::pointer::PointerTarget::Program) => {
                self.host_input.push(Call::Mouse { terminal_id: key, mouse: input::host_mouse(m) });
            }
            Some(jait_term::pointer::PointerTarget::Selection) => self.refresh_frame_of(id),
            None => {}
        }
    }

    /// The selected text of a Host Terminal's mirror, `None` when it has none
    /// (or the Terminal is not mirrored: the local engine answers then).
    pub fn host_selection_text(&self, id: TerminalId) -> Option<String> {
        if self.mirrors.is_empty() {
            return None;
        }
        self.mirrors.selection_text(&self.roster.key_of(id)?)
    }

    /// A drag held past a mirror's edge scrolls it a row. `Some(wait)` while
    /// one is autoscrolling, so the app runs a timer only then.
    pub fn host_autoscroll_wait(&self) -> Option<std::time::Duration> {
        self.mirrors.autoscroll_wait()
    }

    /// The autoscroll timer fired.
    pub fn host_autoscroll_tick(&mut self) {
        if self.mirrors.tick_autoscroll() {
            self.refresh_frame();
        }
    }
}

/// The notice for a shell whose folder can't be used: the engine starts it in
/// home instead (`engine::spawn`). `None` when the folder is fine. A folder in
/// Documents, Desktop or Downloads can look missing when macOS has not let
/// JAIT read it.
fn unusable_dir_notice(dir: &std::path::Path) -> Option<String> {
    if dir.is_dir() {
        return None;
    }
    Some(format!(
        "Can't open {}, so the Terminal started in your home folder. If the folder exists, \
         allow JAIT under System Settings > Privacy & Security > Files and Folders.",
        crate::terminal::display_path(dir)
    ))
}

// --- chip drops ---
impl TerminalState {
    /// Window point of the panel body's top-left corner (the origin of the
    /// Pane rects): the strip sits above it, and the panel's gaps beside it.
    fn body_origin(&self) -> (f32, f32) {
        self.shown_arrangement().panel_body.map_or((0.0, 0.0), |b| (b.x, b.y))
    }

    /// What releasing the dragged chip here would do: the Pane under the
    /// pointer, the zone and whether the drop works. `None` while no chip is
    /// dragged, outside the window, or outside every Pane.
    fn chip_target(&self) -> Option<DropTarget> {
        let c = self.chip.as_ref().filter(|c| c.moving && c.inside)?;
        let (ox, oy) = self.body_origin();
        self.panel.tree.hit_test(self.body(), self.dock, (c.pos.0 - ox, c.pos.1 - oy), c.id)
    }

    /// The preview to draw over the Pane the dragged chip is over, in window
    /// pixels (`None` when it is over none).
    pub fn chip_preview(&self) -> Option<terminal_panel::DropPreview> {
        let target = self.chip_target()?;
        let layout = self.panel.tree.layout(self.body(), self.dock);
        let r = layout.panes.get(target.pane)?.rect;
        let (ox, oy) = self.body_origin();
        Some(terminal_panel::DropPreview {
            rect: crate::window_arrangement::Rect::new(r.x + ox, r.y + oy, r.w, r.h),
            zone: target.zone,
            verdict: target.verdict,
        })
    }

    /// Drop Terminal `id` on the Pane at tree position `target`, as releasing
    /// a dragged chip there does (and as "Show here" from the palette can).
    /// A refused drop changes nothing and says why. A centre drop swaps with
    /// the Terminal showing there or shows `id` in its place (the displaced
    /// Terminal goes back to the strip on its own); the dropped Terminal
    /// leaves any parked group, takes the Pane's focus, and the Terminals the
    /// new arrangement resizes get one resize at the next `sync`.
    pub fn apply_drop(&mut self, id: TerminalId, target: usize, zone: DropZone) -> Result<DropKind, DropRefusal> {
        let kind = self.panel.tree.drop_verdict(id, target, zone, self.dock)?;
        let focus = match zone {
            DropZone::Centre => self.panel.tree.drop_on_centre(id, target).map(|_| Some(target))?,
            DropZone::Edge(edge) => {
                let along_horizontal =
                    screen_axis(SplitAxis::Along, self.dock) == ScreenAxis::Horizontal;
                match self.panel.tree.drop_on_edge(id, target, edge, along_horizontal)? {
                    EdgeDrop::Applied { focused } => Some(focused),
                    EdgeDrop::Unchanged => None,
                }
            }
        };
        if let Some(focus) = focus {
            self.panel.leave_groups(id);
            self.panel.focused_pane = focus;
            self.reshow_panes();
        }
        Ok(kind)
    }
}

// --- what the gesture tests in `terminal/tests` read ---
#[cfg(test)]
impl TerminalState {
    /// The Terminal of the record `key`.
    pub fn id_for(&self, key: &str) -> Option<TerminalId> {
        self.roster.id_of_key(key)
    }

    /// The record key in each Pane, in tree order.
    pub fn pane_keys(&self) -> Vec<Option<String>> {
        self.panel.tree.panes().into_iter().map(|id| id.and_then(|id| self.roster.key_of(id))).collect()
    }

    /// The record key in the focused Pane.
    pub fn focused_key(&self) -> Option<String> {
        self.panel.focused_terminal().and_then(|id| self.roster.key_of(id))
    }

    /// The grid (cols, rows) the Pane showing `id` works out to; `None` when
    /// it is in no Pane or the cell is unmeasured.
    pub fn grid_of(&self, id: TerminalId) -> Option<(u16, u16)> {
        let slot = self.shown.iter().position(|p| *p == Some(id))?;
        Some(self.grid(self.cell?, slot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::activity::Activity;
    use crate::db::terminal_records::Stored;

    #[test]
    fn git_reads_are_due_on_the_interval_for_the_pane_that_shows_them() {
        let t0 = std::time::Instant::now();
        let secs = std::time::Duration::from_secs;
        assert!(git_read_due(true, None, t0));
        assert!(!git_read_due(true, Some(t0), t0 + secs(4)));
        assert!(git_read_due(true, Some(t0), t0 + secs(5)));
        // Off screen (or in no Pane) every Terminal waits the slow interval.
        assert!(!git_read_due(false, Some(t0), t0 + secs(29)));
        assert!(git_read_due(false, Some(t0), t0 + secs(30)));
    }

    #[test]
    fn hidden_terminals_read_git_slower_than_shown_ones() {
        assert_eq!(git_poll_interval(true), GIT_POLL);
        assert!(git_poll_interval(false) > GIT_POLL);
    }

    fn record(key: &str, team: &str) -> Stored {
        Stored {
            key: key.into(),
            tab_id: Scope::tab_n(1),
            team_id: team.into(),
            project_id: None,
            name: key.into(),
            cwd: None,
        }
    }

    fn project_record(key: &str, team: &str, project: &str) -> Stored {
        Stored { project_id: Some(project.into()), ..record(key, team) }
    }

    fn a() -> Scope {
        Scope::team("a")
    }

    fn panel(shape: &str, panes: [Option<&str>; 4]) -> StoredPanel {
        StoredPanel {
            visible: true,
            height: Some(250.0),
            tree: Some(crate::terminal::pane_tree::fixtures::shape_json(shape, panes)),
            ..StoredPanel::default()
        }
    }

    #[test]
    fn a_host_terminal_joins_the_strip_without_a_local_shell_and_takes_its_pane() {
        use jait_proto::control::Call;
        let mut t = TerminalState::new();
        let scope = a();
        let (call, slot) = t.host_create(&TerminalMessage::New, &scope).expect("a call");
        match call {
            Call::Create { tab_id, team_id, .. } => {
                assert_eq!(tab_id, scope.tab.to_string());
                assert_eq!(team_id.as_deref(), Some("a"));
            }
            other => panic!("{other:?}"),
        }
        t.host_expect("h1".into(), scope.clone(), slot);
        // Not in the strip yet: nothing is placed.
        assert!(!t.host_place_expected());
        t.host_adopt("h1", "Terminal 1", scope.tab);
        assert!(t.host_place_expected());
        let id = t.id_of_key("h1").expect("in the strip");
        assert!(t.roster.get(id).is_some_and(|r| !r.shell));
        assert_eq!(t.shown[slot], Some(id));
        // Showing it never starts a local shell.
        t.sync(Some(&scope));
        assert!(t.terminals.ids().is_empty());
        // The Host closing it removes it from strip and pane.
        t.host_closed("h1");
        assert!(t.id_of_key("h1").is_none());
        assert_eq!(t.shown[slot], None);
    }

    #[test]
    fn a_host_terminals_need_drives_the_tab_badge_and_chip_until_it_clears() {
        use crate::terminal_list::HostFact;
        let mut t = TerminalState::new();
        let scope = a();
        t.host_adopt("h1", "Terminal 1", scope.tab);
        let id = t.id_of_key("h1").expect("in the strip");
        let facts = |need| {
            Some(std::collections::HashMap::from([(
                "h1".to_string(),
                HostFact { bucket: crate::terminal_list::Bucket::NeedsYou, busy: false, name: "Terminal 1".into(), position: 0, need },
            )]))
        };
        assert_eq!(t.tab_need(scope.tab), None);
        assert!(t.set_host_facts(facts(Some(Need::Error))));
        assert_eq!(t.tab_need(scope.tab), Some(Need::Error));
        assert_eq!(t.need_of(id), Some(Need::Error));
        // Clearing the need on the Host clears the badge; losing the link does too.
        assert!(t.set_host_facts(facts(None)));
        assert_eq!(t.tab_need(scope.tab), None);
        assert!(t.set_host_facts(facts(Some(Need::Done))));
        assert!(t.set_host_facts(None));
        assert_eq!(t.tab_need(scope.tab), None);
    }

    #[test]
    fn a_crash_ended_host_terminal_is_not_attached_until_restart() {
        let mut t = TerminalState::new();
        let scope = a();
        let (_, slot) = t.host_create(&TerminalMessage::New, &scope).expect("a call");
        t.host_expect("h1".into(), scope.clone(), slot);
        t.host_adopt("h1", "Terminal 1", scope.tab);
        assert!(t.host_place_expected());
        let id = t.id_of_key("h1").expect("in the strip");
        let marked = || std::collections::HashSet::from(["h1".to_string()]);
        // Stopped by a crash: shown, but nothing is attached (nothing starts it).
        assert!(t.set_host_ended(marked()));
        assert!(t.host_attach_plan(|_| Some(false)).is_empty());
        // Restart lets it attach, and stays released while the roster still marks it.
        let _ = t.update(TerminalMessage::Restart(id), None);
        assert_eq!(t.host_attach_plan(|_| Some(false)), vec![crate::host_client::attach::Op::Attach("h1".into())]);
        assert!(!t.set_host_ended(marked()));
        // The Host cleared the mark on start; a later crash marks it afresh.
        assert!(!t.set_host_ended(Default::default()));
        assert!(t.set_host_ended(marked()));
    }

    #[test]
    fn restart_on_a_host_terminal_whose_shell_exited_asks_the_host_to_restart_it() {
        let mut t = TerminalState::new();
        let scope = a();
        let (_, slot) = t.host_create(&TerminalMessage::New, &scope).expect("a call");
        t.host_expect("h1".into(), scope.clone(), slot);
        t.host_adopt("h1", "Terminal 1", scope.tab);
        assert!(t.host_place_expected());
        let id = t.id_of_key("h1").expect("in the strip");
        let marked = || std::collections::HashSet::from(["h1".to_string()]);
        assert!(t.set_host_exited(marked()));
        assert!(!t.set_host_exited(marked()));
        // Still attached: the Host keeps its last screen.
        assert_eq!(t.host_attach_plan(|_| Some(false)), vec![crate::host_client::attach::Op::Attach("h1".into())]);
        let _ = t.take_outgoing();
        let _ = t.update(TerminalMessage::Restart(id), None);
        let ops = t.take_outgoing();
        assert!(matches!(ops.as_slice(), [HostOp::Restart { key }] if key == "h1"));
        // Not again until the roster says it exited anew.
        let _ = t.update(TerminalMessage::Restart(id), None);
        assert!(t.take_outgoing().is_empty());
    }

    #[test]
    fn paste_into_a_host_terminal_is_queued_for_the_host_not_the_local_engine() {
        use jait_proto::control::Call;
        let mut t = TerminalState::new();
        let scope = a();
        let (_, slot) = t.host_create(&TerminalMessage::New, &scope).expect("a call");
        t.host_expect("h1".into(), scope.clone(), slot);
        t.host_adopt("h1", "Terminal 1", scope.tab);
        assert!(t.host_place_expected());
        let id = t.id_of_key("h1").unwrap();
        t.focus_slot(slot);
        assert_eq!(t.focused_terminal(), Some(id));
        let _ = t.update(TerminalMessage::Pasted(Some("hello".into())), Some(&scope));
        // Mouse and wheel with no tracking program (no mirror yet) send nothing.
        let m = MouseInput { action: MouseAction::Move, col: 1, row: 1, mods: Default::default() };
        let _ = t.update(TerminalMessage::Mouse(slot, m), Some(&scope));
        let calls: Vec<Call> = t.host_input().collect();
        assert_eq!(calls, vec![Call::Paste { terminal_id: "h1".into(), text: "hello".into() }]);
        assert_eq!(t.host_input().count(), 0);
    }

    #[test]
    fn input_for_any_terminal_goes_to_the_host_even_before_it_is_adopted() {
        use jait_proto::control::Call;
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let id = t.id_of_key("k1").unwrap();
        t.focus_slot(0);
        t.shown[0] = Some(id);
        assert_eq!(t.focused_terminal(), Some(id));
        let _ = t.update(TerminalMessage::Pasted(Some("hi".into())), Some(&a()));
        let calls: Vec<Call> = t.host_input().collect();
        assert_eq!(calls, vec![Call::Paste { terminal_id: "k1".into(), text: "hi".into() }]);
    }

    #[test]
    fn a_rename_is_queued_for_the_host() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let id = t.id_of_key("k1").unwrap();
        let _ = t.update(TerminalMessage::RenameStart(id), Some(&a()));
        let _ = t.update(TerminalMessage::RenameInput("changed".into()), Some(&a()));
        let _ = t.update(TerminalMessage::RenameSubmit, Some(&a()));
        assert_eq!(t.take_outgoing(), vec![HostOp::Rename { key: "k1".into(), name: "changed".into() }]);
        assert!(t.take_outgoing().is_empty());
    }

    #[test]
    fn moving_and_reordering_tell_the_host() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a"), record("k3", "a")]);
        let (k1, k3) = (t.id_of_key("k1").unwrap(), t.id_of_key("k3").unwrap());
        assert!(t.reorder(k3, 0));
        assert!(!t.reorder(k3, 0), "already first");
        assert_eq!(t.take_outgoing(), vec![HostOp::Reorder { key: "k3".into(), index: 0 }]);
        let b = Scope::new(Scope::tab_n(2), "a", None);
        assert!(t.move_into(k1, &b));
        assert_eq!(
            t.take_outgoing(),
            vec![HostOp::MoveToTab { key: "k1".into(), tab: Scope::tab_n(2).to_string() }]
        );
    }

    #[test]
    fn a_stored_panel_comes_back_by_key_and_drops_terminals_that_are_gone() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        t.restore_panel(&panel("columns", [Some("k2"), Some("closed"), None, None]));
        let back = t.stored_panel();
        let tree = back.tree.clone().expect("saved as a tree");
        assert!(tree.contains("k2") && !tree.contains("closed"), "{tree}");
        assert_eq!(t.panel.slots(), [t.roster.id_of_key("k2"), None, None, None]);
        assert_eq!(t.panel.pane_count(), 1, "the pane of a gone Terminal collapses");
        assert_eq!((back.visible, back.height), (true, Some(250.0)));
    }

    #[test]
    fn two_tabs_keep_separate_panels_over_one_shared_terminal() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let team_tab = panel("grid", [Some("k1"), None, None, None]);
        let project_tab = StoredPanel { visible: false, height: Some(180.0), ..panel("single", [Some("k1"), None, None, None]) };
        // Park the team Tab's panel, show the project Tab's, switch back.
        t.restore_panel(&team_tab);
        let parked_team = t.stored_panel();
        assert_eq!(t.panel.pane_count(), 4);
        t.restore_panel(&project_tab);
        let parked_project = t.stored_panel();
        assert_eq!(t.panel.pane_count(), 1);
        t.restore_panel(&parked_team);
        assert_eq!(t.stored_panel(), parked_team);
        assert_eq!((parked_team.visible, parked_project.visible), (true, false));
        assert_eq!(t.panel.slots()[0], t.roster.id_of_key("k1"), "one Terminal, two Tabs");
    }

    #[test]
    fn a_parked_panel_follows_a_terminal_whose_id_changed() {
        // Restart and a restored shell starting both give a record a new id.
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let parked = panel("single", [Some("k1"), None, None, None]);
        let old = t.roster.id_of_key("k1").unwrap();
        t.roster.replace_id(old, TerminalId(42));
        t.restore_panel(&parked);
        assert_eq!(t.panel.slots()[0], Some(TerminalId(42)));
    }

    #[test]
    fn cancelling_a_rename_keeps_the_old_name_and_closes_the_field() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let id = t.roster.id_of_key("k1").unwrap();
        let _ = t.update(TerminalMessage::RenameStart(id), Some(&a()));
        let _ = t.update(TerminalMessage::RenameInput("changed".into()), Some(&a()));
        assert!(t.is_renaming());
        let _ = t.update(TerminalMessage::RenameCancel, Some(&a()));
        assert!(!t.is_renaming());
        assert_eq!(t.roster.get(id).unwrap().name, "k1");
        assert!(t.focused, "the keyboard goes back to the shell");
    }

    #[test]
    fn clearing_a_teams_folder_sends_new_shells_home_and_leaves_other_teams() {
        let mut t = TerminalState::new();
        t.set_dir(&a(), Some("/tmp".into()));
        t.set_dir(&Scope::team("b"), Some("/var".into()));
        t.set_dir(&a(), None);
        assert!(!t.team_dirs.contains_key("a"));
        assert!(t.team_dirs.contains_key("b"));
        // Clearing is its own message, so a cancelled picker never clears.
        let _ = t.update(TerminalMessage::DirPicked(None), Some(&Scope::team("b")));
        assert!(t.team_dirs.contains_key("b"));
    }

    #[test]
    fn record_changes_wait_while_the_open_tabs_are_not_saved() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let _ = t.take_record_changes();
        t.set_dir(&a(), Some("/work".into()));
        // The open_tabs write failed: records must not name a Tab the store
        // doesn't have, so the changes stay queued.
        assert!(t.take_record_changes_if_tabs_saved(false).is_empty());
        assert_eq!(t.take_record_changes_if_tabs_saved(true).len(), 1, "stored once the Tabs are");
        assert!(t.take_record_changes_if_tabs_saved(true).is_empty());
    }

    #[test]
    fn a_new_folder_is_reported_to_the_host_per_start() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), project_record("k2", "a", "p")]);
        let _ = t.take_outgoing();
        t.set_dir(&a(), Some("/work".into()));
        let ops = t.take_outgoing();
        assert_eq!(ops.len(), 2);
        assert!(ops.contains(&HostOp::Retarget { team: "a".into(), project: None, old: None, new: Some("/work".into()) }));
        assert!(ops.contains(&HostOp::Retarget {
            team: "a".into(),
            project: Some("p".into()),
            old: None,
            new: Some("/work".into())
        }));
        t.set_dir(&a(), Some("/work".into()));
        assert!(t.take_outgoing().is_empty(), "no change, no call");
    }

    #[test]
    fn a_new_folder_moves_the_records_that_followed_the_old_one() {
        let mut t = TerminalState::new();
        let p = Scope::project("a", "p");
        t.restore_records(vec![record("k1", "a"), project_record("k2", "a", "p"), record("k3", "b")]);
        let _ = t.take_record_changes();
        t.set_dir(&a(), Some("/work".into()));
        let cwd = |t: &TerminalState, k: &str| t.roster.get(t.roster.id_of_key(k).unwrap()).unwrap().cwd.clone();
        assert_eq!(cwd(&t, "k1"), Some("/work".into()));
        assert_eq!(cwd(&t, "k2"), Some("/work".into()), "the project used the team's folder");
        assert_eq!(cwd(&t, "k3"), None, "another team is untouched");
        t.set_dir(&p, Some("/work/api".into()));
        assert_eq!(cwd(&t, "k1"), Some("/work".into()));
        assert_eq!(cwd(&t, "k2"), Some("/work/api".into()));
        t.set_dir(&a(), None);
        assert_eq!(cwd(&t, "k1"), None);
        assert_eq!(cwd(&t, "k2"), Some("/work/api".into()), "the project keeps its own");
        assert_eq!(t.take_record_changes().len(), 4, "each move is stored");
    }

    #[test]
    fn the_folder_label_says_whose_folder_it_is() {
        let mut t = TerminalState::new();
        let p = Scope::project("a", "p");
        assert_eq!(t.dir_is_own(&p), None);
        t.set_dir(&a(), Some("/work".into()));
        assert_eq!((t.dir_is_own(&a()), t.dir_is_own(&p)), (Some(true), Some(false)));
        t.set_dir(&p, Some("/work/api".into()));
        assert_eq!(t.dir_is_own(&p), Some(true));
    }

    #[test]
    fn a_folder_that_is_gone_gets_a_notice() {
        assert!(unusable_dir_notice(&std::env::temp_dir()).is_none());
        let note = unusable_dir_notice(std::path::Path::new("/no/such/mtasks-dir")).unwrap();
        assert!(note.contains("/no/such/mtasks-dir"), "{note}");
    }

    #[test]
    fn a_projects_folder_overrides_its_teams_and_clearing_it_falls_back() {
        let mut t = TerminalState::new();
        let p = Scope::project("a", "p");
        t.set_dir(&a(), Some("/work".into()));
        assert_eq!(t.dir_for(&p), Some(&"/work".into()), "the team's until the project has one");
        t.set_dir(&p, Some("/work/api".into()));
        assert_eq!(t.dir_for(&p), Some(&"/work/api".into()));
        assert_eq!(t.dir_for(&a()), Some(&"/work".into()), "the team's own is untouched");
        t.set_dir(&p, None);
        assert_eq!(t.dir_for(&p), Some(&"/work".into()));
    }

    #[test]
    fn submitting_a_rename_still_changes_the_name() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let id = t.roster.id_of_key("k1").unwrap();
        let _ = t.update(TerminalMessage::RenameStart(id), Some(&a()));
        let _ = t.update(TerminalMessage::RenameInput("changed".into()), Some(&a()));
        let _ = t.update(TerminalMessage::RenameSubmit, Some(&a()));
        assert_eq!(t.roster.get(id).unwrap().name, "changed");
    }

    #[test]
    fn toggling_the_panel_with_no_terminal_asks_the_host_not_a_local_shell() {
        let mut t = TerminalState::new();
        // The returned task carries `NewIn` for the App to send to the Host.
        let _ask = t.update(TerminalMessage::ToggleFocus, Some(&a()));
        assert!(t.stored_panel().visible, "the panel opens");
        assert!(t.owned_by(&a()).is_empty(), "no local Terminal was created");
        assert!(!t.any_open(), "no shell was started");
    }

    #[test]
    fn cmd_j_on_a_page_without_a_panel_does_nothing() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let _ = t.update(TerminalMessage::ToggleFocus, None);
        assert!(!t.stored_panel().visible);
        assert!(!t.takes_keys(false));
        assert_eq!(t.roster.ids_of_team("a").len(), 1, "no Terminal was created");
    }

    #[test]
    fn a_page_without_a_panel_shows_none_and_hides_every_terminal() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        t.restore_panel(&panel("single", [Some("k1"), None, None, None]));
        t.sync(None);
        assert!(!t.panel_showing(None));
        assert!(t.panel_view(None, &[], crate::claude::panel::Feed { live: &[], ui: &Default::default(), now_ms: 0, home: None, gauges: &Default::default(), transcripts: &Default::default() }).is_none());
        assert!(!t.takes_keys(false));
    }

    #[test]
    fn a_tab_lists_its_own_terminals_whatever_team_or_project_it_is_on() {
        let mut t = TerminalState::new();
        t.restore_records(vec![
            record("k1", "a"),
            project_record("k2", "a", "p"),
            record("k3", "b"),
            Stored { tab_id: Scope::tab_n(2), ..record("k4", "a") },
        ]);
        let keys = |s: &Scope| -> Vec<String> {
            t.owned_by(s).into_iter().filter_map(|id| t.roster.key_of(id)).collect()
        };
        // The Tab goes from the team's Board to a project, an issue, another team.
        assert_eq!(keys(&a()), ["k1", "k2", "k3"]);
        assert_eq!(keys(&Scope::project("a", "q")), ["k1", "k2", "k3"]);
        assert_eq!(keys(&Scope::team("z")), ["k1", "k2", "k3"]);
        assert_eq!(keys(&Scope::new(Scope::tab_n(2), "a", None)), ["k4"]);
    }

    #[test]
    fn a_moved_terminal_leaves_its_tab_joins_the_active_one_and_is_stored() {
        let mut t = TerminalState::new();
        t.restore_records(vec![
            record("k1", "a"),
            Stored { tab_id: Scope::tab_n(2), name: "claude".into(), ..record("k2", "a") },
        ]);
        let b = Scope::new(Scope::tab_n(2), "a", None);
        let k1 = t.roster.id_of_key("k1").unwrap();
        // Tab 2 sees Tab 1's Terminal in its list, not its own.
        let titles = [(Scope::tab_n(1), "A".to_string()), (Scope::tab_n(2), "B".to_string())];
        let groups = t.movable(Scope::tab_n(2), &titles);
        assert_eq!((groups.len(), groups[0].title.as_str(), groups[0].items[0].id), (1, "A", k1));
        t.restore_panel(&StoredPanel::default());
        let _ = t.take_record_changes();
        assert!(t.move_into(k1, &b));
        assert_eq!(t.owned_by(&a()), Vec::<TerminalId>::new());
        assert_eq!(t.owned_by(&b).len(), 2);
        assert_eq!(t.panel.slots()[0], Some(k1), "opens in a pane here");
        assert!(t.panel.visible);
        assert_eq!(
            t.take_record_changes(),
            vec![crate::db::terminal_records::Change::Retabbed { key: "k1".into(), tab_id: Scope::tab_n(2) }]
        );
        assert!(!t.move_into(k1, &b), "already here");
        // The Tab it left drops it from a parked panel on its next sync.
        t.restore_panel(&panel("single", [Some("k1"), None, None, None]));
        t.sync(Some(&a()));
        assert_eq!(t.panel.slots()[0], None);
    }

    #[test]
    fn a_moved_terminals_pane_collapses_in_the_tab_it_left() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        let b = Scope::new(Scope::tab_n(2), "a", None);
        let k1 = t.roster.id_of_key("k1").unwrap();
        // Tab 1's panel is parked with both Terminals side by side.
        let parked = panel("columns", [Some("k1"), Some("k2"), None, None]);
        t.restore_panel(&StoredPanel::default());
        assert!(t.move_into(k1, &b));
        // Back on Tab 1: k1 is gone and k2's Pane took the room.
        t.restore_panel(&parked);
        t.sync(Some(&a()));
        let showing = t.panel.slots()[0].and_then(|id| t.roster.key_of(id));
        assert_eq!((t.panel.pane_count(), showing.as_deref()), (1, Some("k2")));
        // A Terminal that no longer exists collapses the same way.
        t.restore_panel(&panel("columns", [Some("gone"), Some("k2"), None, None]));
        t.sync(Some(&a()));
        assert_eq!(t.panel.pane_count(), 1);
    }

    #[test]
    fn a_new_terminal_belongs_to_the_tab_and_keeps_where_it_started() {
        let mut t = TerminalState::new();
        let p = Scope::project("a", "p");
        t.roster.add(TerminalId(1), &p, None);
        assert_eq!(t.owned_by(&a()), [TerminalId(1)], "still the Tab's on the team's own page");
        let r = t.roster.get(TerminalId(1)).unwrap();
        assert_eq!((r.team.as_str(), r.project.as_deref()), ("a", Some("p")));
        assert!(t.owned_by(&Scope::new(Scope::tab_n(2), "a", Some("p".into()))).is_empty());
    }

    #[test]
    fn closing_a_tab_keeps_its_records_stopped_until_it_is_forgotten() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        let tab = Scope::tab_n(1);
        t.stop_tab(tab);
        let kept: Vec<_> = t.roster.of_tab(tab).map(|r| (r.key.clone(), r.shell)).collect();
        assert_eq!(kept, vec![("k1".to_string(), false), ("k2".to_string(), false)]);
        assert!(t.take_record_changes().is_empty());
        t.forget_tab(tab);
        assert_eq!(t.roster.of_tab(tab).count(), 0);
        assert_eq!(t.take_record_changes().len(), 2);
    }

    #[test]
    fn a_closed_tabs_panel_layout_comes_back_onto_its_stopped_terminals() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        t.restore_panel(&panel("columns", [Some("k2"), Some("k1"), None, None]));
        let layout = t.stored_panel();
        t.stop_tab(Scope::tab_n(1));
        t.restore_panel(&StoredPanel::default());
        t.restore_panel(&layout);
        let (k1, k2) = (t.roster.id_of_key("k1").unwrap(), t.roster.id_of_key("k2").unwrap());
        assert_eq!((t.panel.slots()[0], t.panel.slots()[1]), (Some(k2), Some(k1)));
        assert_eq!(t.stored_panel(), layout);
    }

    #[test]
    fn a_click_on_a_team_with_no_open_terminals_leaves_the_panel_alone() {
        let mut t = TerminalState::new();
        // Restored and not started: in the strip, but not open.
        t.restore_records(vec![record("k1", "a")]);
        t.reveal_for_click(Scope::tab_n(1));
        assert!(!t.stored_panel().visible);
    }

    fn status(state: super::super::ProgramState) -> super::super::Signal {
        super::super::Signal::Status { state, app: String::new(), title: String::new(), message: String::new() }
    }

    #[test]
    fn a_hidden_terminal_that_needs_the_person_is_flagged_until_seen() {
        use super::super::{BlockKind, ProgramState};
        let mut t = TerminalState::new();
        let id = TerminalId(1);
        t.roster.add(id, &a(), None);
        // The panel is hidden: the person can't see the prompt.
        t.take_signal(id, &status(ProgramState::Blocked(BlockKind::Permission)));
        let blocked = Some(Need::Blocked(BlockKind::Permission));
        assert_eq!(t.tab_need(Scope::tab_n(1)), blocked);
        assert!(t.tab_need(Scope::tab_n(2)).is_none(), "another Tab is not flagged");
        let alerts = t.take_alerts();
        assert_eq!(alerts.len(), 1);
        assert_eq!((alerts[0].id, alerts[0].body.as_str()), (id, "Needs your permission"));
        // A banner click shows it, focused, and the flag goes.
        t.reveal(id, Some(&a()));
        t.sync(Some(&a()));
        assert!(t.stored_panel().visible && t.focused);
        assert_eq!(t.focused_terminal(), Some(id));
        assert!(t.tab_need(Scope::tab_n(1)).is_none());
    }

    #[test]
    fn switching_docks_keeps_the_sizes_and_a_left_drag_grows_toward_the_page() {
        let mut t = TerminalState::new();
        t.set_width(Some(500.0));
        t.panel.height = Some(300.0);
        let width = |t: &TerminalState| t.panel_width();
        t.set_dock(Dock::Left);
        assert_eq!(width(&t), 500.0);
        t.set_dock(Dock::Right);
        assert_eq!(width(&t), 500.0);
        t.set_dock(Dock::Bottom);
        t.set_dock(Dock::Left);
        assert_eq!((t.width(), t.panel.height), (Some(500.0), Some(300.0)));
        // The sash is on the right edge: moving it right widens the panel.
        let _ = t.update(TerminalMessage::DragStart, None);
        let _ = t.update(TerminalMessage::DragMove(700.0, 100.0), None);
        let _ = t.update(TerminalMessage::DragMove(750.0, 100.0), None);
        assert_eq!(t.width(), Some(550.0));
        let _ = t.update(TerminalMessage::DragEnd, None);
        assert_eq!(t.panel.height, Some(300.0));
    }

    #[test]
    fn dragging_the_claude_divider_sets_the_width_and_a_double_click_resets_it() {
        let mut t = TerminalState::new();
        let _ = t.update(TerminalMessage::Window(Size::new(1400.0, 900.0)), None);
        t.set_dock(Dock::Bottom);
        t.panel.claude.open();
        let _ = t.update(TerminalMessage::ClaudeDragStart, None);
        assert!(t.dragging());
        let _ = t.update(TerminalMessage::DragMove(900.0, 100.0), None);
        let _ = t.update(TerminalMessage::DragMove(850.0, 100.0), None);
        assert_eq!(t.panel.claude.width, Some(420.0 + 50.0));
        let _ = t.update(TerminalMessage::DragEnd, None);
        assert!(!t.dragging());
        let _ = t.update(TerminalMessage::ResetClaudeWidth, None);
        assert_eq!(t.panel.claude.width, None);
    }

    #[test]
    fn a_drag_past_the_limit_is_stored_as_asked_and_the_panel_grows_back_with_the_window() {
        let mut t = TerminalState::new();
        let _ = t.update(TerminalMessage::Window(Size::new(1100.0, 500.0)), None);
        t.panel.height = Some(166.0);
        let _ = t.update(TerminalMessage::DragStart, None);
        let _ = t.update(TerminalMessage::DragMove(500.0, 300.0), None);
        let _ = t.update(TerminalMessage::DragMove(500.0, 0.0), None);
        let _ = t.update(TerminalMessage::DragEnd, None);
        let asked = t.panel.height.unwrap();
        assert!(asked > t.height(), "stored {asked}, drawn {}", t.height());
        let _ = t.update(TerminalMessage::Window(Size::new(1100.0, 1200.0)), None);
        assert_eq!(t.height(), asked, "the window is big enough again");
    }

    #[test]
    fn a_side_panel_takes_width_from_the_page_only_while_it_is_showing() {
        let mut t = TerminalState::new();
        t.set_dock(Dock::Right);
        t.panel.visible = false;
        assert_eq!(t.side_panel_width(Some(&a())), 0.0, "hidden: the page keeps its column");
        t.panel.visible = true;
        assert!(t.side_panel_width(Some(&a())) > 0.0);
        t.set_dock(Dock::Bottom);
        assert_eq!(t.side_panel_width(Some(&a())), 0.0);
    }

    #[test]
    fn an_open_properties_column_counts_in_the_arrangement_unless_a_side_panel_makes_it_inline() {
        let mut t = TerminalState::new();
        t.set_sidebar_width(220.0);
        let _ = t.update(TerminalMessage::Window(Size::new(700.0, 800.0)), None);
        t.panel.visible = true;
        let sidebar = |t: &TerminalState| t.arrangement(Some(&a())).sidebar.w;
        assert_eq!(sidebar(&t), 220.0, "no column, no squeeze");
        t.set_properties_open(true);
        assert!(sidebar(&t) < 220.0, "the 321px column takes room before the sidebar does");
        t.set_dock(Dock::Right);
        let with = t.arrangement(Some(&a()));
        t.set_properties_open(false);
        assert_eq!(t.arrangement(Some(&a())), with, "inline beside a side panel: no column");
    }

    #[test]
    fn a_press_during_a_held_drag_means_the_release_was_lost_and_cancels() {
        use iced::mouse::{Button, Event as M};
        let press = iced::Event::Mouse(M::ButtonPressed(Button::Left));
        assert!(matches!(chip_event(&press), Some(Message::Terminal(TerminalMessage::ChipCancel))));
        assert!(matches!(grip_event(&press), Some(Message::Terminal(TerminalMessage::GripCancel))));
        let release = iced::Event::Mouse(M::ButtonReleased(Button::Left));
        assert!(matches!(chip_event(&release), Some(Message::Terminal(TerminalMessage::ChipEnd))));
        assert!(matches!(grip_event(&release), Some(Message::Terminal(TerminalMessage::GripEnd))));
        // A moving panel whose release never came reverts when that cancel arrives.
        let mut t = TerminalState::new();
        let _ = t.update(TerminalMessage::Window(Size::new(1100.0, 700.0)), None);
        let _ = t.update(TerminalMessage::GripPress, None);
        let _ = t.update(TerminalMessage::GripMove(50.0, 350.0), None);
        let _ = t.update(TerminalMessage::GripMove(5.0, 350.0), None);
        assert_eq!(t.dock(), Dock::Left);
        let _ = t.update(TerminalMessage::GripLeft, None);
        let _ = t.update(TerminalMessage::GripCancel, None);
        assert_eq!((t.dock(), t.grip_held(), t.take_dock_to_save()), (Dock::Bottom, false, None));
    }

    #[test]
    fn a_host_notify_queues_one_banner_for_the_matching_terminal() {
        let mut t = TerminalState::new();
        let id = TerminalId(1);
        t.roster.add(id, &a(), None);
        let key = t.key_of(id).expect("record key");
        assert!(t.host_notify(&key, "T".into(), "done".into()));
        assert!(!t.host_notify("nope", "T".into(), "x".into()));
        let alerts = t.take_alerts();
        assert_eq!(alerts, vec![TerminalAlert { id, title: "T".into(), body: "done".into() }]);
        // The app never decides for a Host Terminal: no local badge appears.
        assert!(t.tab_need(Scope::tab_n(1)).is_none());
    }

    #[test]
    fn a_terminal_on_screen_is_flagged_only_while_the_window_is_in_the_background() {
        use super::super::ProgramState;
        let mut t = TerminalState::new();
        let id = TerminalId(1);
        t.roster.add(id, &a(), None);
        t.reveal(id, Some(&a()));
        t.sync(Some(&a()));
        t.take_signal(id, &status(ProgramState::Done));
        assert!(t.tab_need(Scope::tab_n(1)).is_none(), "the person is looking at it");
        assert!(t.take_alerts().is_empty());
        t.set_window_focused(false);
        t.take_signal(id, &status(ProgramState::Done));
        assert_eq!(t.tab_need(Scope::tab_n(1)), Some(Need::Done));
        assert_eq!(t.take_alerts().len(), 1);
        // Back to the window: on screen, so seen.
        t.set_window_focused(true);
        t.sync(Some(&a()));
        assert!(t.tab_need(Scope::tab_n(1)).is_none());
    }

    #[test]
    fn closing_a_flagged_terminal_drops_its_flag() {
        let mut t = TerminalState::new();
        let id = TerminalId(1);
        t.roster.add(id, &a(), None);
        t.take_signal(id, &super::super::Signal::Bell);
        assert_eq!(t.tab_need(Scope::tab_n(1)), Some(Need::Bell));
        let _ = t.update(TerminalMessage::CloseConfirmed(id), Some(&a()));
        assert!(t.tab_need(Scope::tab_n(1)).is_none());
    }

    #[test]
    fn only_the_split_group_shows_split() {
        // Three groups: k1|k2 split, k3 alone, k4 alone.
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a"), record("k3", "a"), record("k4", "a")]);
        let id = |t: &TerminalState, k: &str| t.roster.id_of_key(k).unwrap();
        t.restore_panel(&panel("columns", [Some("k1"), Some("k2"), None, None]));
        t.sync(Some(&a()));
        for k in ["k3", "k4"] {
            let _ = t.update(TerminalMessage::Select(id(&t, k)), Some(&a()));
            t.sync(Some(&a()));
            assert_eq!(t.panel.pane_count(), 1, "{k} is alone");
            assert_eq!(t.focused_terminal(), Some(id(&t, k)));
        }
        let _ = t.update(TerminalMessage::Select(id(&t, "k2")), Some(&a()));
        t.sync(Some(&a()));
        assert_eq!(t.panel.pane_count(), 2);
        assert_eq!(&t.shown[..2], &[Some(id(&t, "k1")), Some(id(&t, "k2"))], "same order as before");
        assert_eq!(t.focused_terminal(), Some(id(&t, "k2")));
        // Parked across a Tab switch, the split still belongs to its group.
        let _ = t.update(TerminalMessage::Select(id(&t, "k3")), Some(&a()));
        let parked = t.stored_panel();
        t.restore_panel(&StoredPanel::default());
        t.restore_panel(&parked);
        t.sync(Some(&a()));
        assert_eq!(t.panel.pane_count(), 1);
        let _ = t.update(TerminalMessage::Select(id(&t, "k1")), Some(&a()));
        t.sync(Some(&a()));
        assert_eq!(t.panel.pane_count(), 2);
    }

    /// Four Terminals k1..k4 in a stored 2x2 grid, synced.
    fn grid_of_four() -> TerminalState {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a"), record("k3", "a"), record("k4", "a")]);
        t.restore_panel(&panel("grid", [Some("k1"), Some("k2"), Some("k3"), Some("k4")]));
        t.sync(Some(&a()));
        t
    }

    /// One Terminal k1 showing alone, synced.
    fn single_k1() -> TerminalState {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        t.restore_panel(&panel("single", [Some("k1"), None, None, None]));
        t.sync(Some(&a()));
        t
    }

    #[test]
    fn show_claude_panel_opens_the_panel_without_touching_the_panes() {
        use crate::terminal::claude_panel::ClaudeMode;
        let mut t = single_k1();
        let k1 = t.roster.id_of_key("k1").unwrap();
        let before = t.panel.tree.clone();
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        assert_eq!((t.panel.claude.open, t.panel.claude.mode.clone()), (true, ClaudeMode::Following));
        assert_eq!((&t.panel.tree, t.panel.slots()[0]), (&before, Some(k1)), "the panel is not a Pane");
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        assert!(t.panel.claude.open, "a second run keeps it open");
        assert_eq!(t.owned_by(&a()).len(), 1, "no Terminal was opened");
    }

    #[test]
    fn a_claude_panel_stays_open_when_the_tabs_last_terminal_closes() {
        let mut t = single_k1();
        let k1 = t.roster.id_of_key("k1").unwrap();
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        let _ = t.update(TerminalMessage::CloseConfirmed(k1), Some(&a()));
        t.sync(Some(&a()));
        assert!(t.owned_by(&a()).is_empty());
        assert!(t.panel.claude.open);
        // And it is what gets stored for the Tab.
        let stored = t.stored_panel();
        let reloaded = PanelState::from_stored(&stored, |_| None);
        assert!(reloaded.claude.open);
    }

    #[test]
    fn a_click_in_the_claude_panel_focuses_it_and_a_terminal_click_clears_it() {
        let mut t = single_k1();
        let _ = t.update(TerminalMessage::FocusClaudePanel, Some(&a()));
        assert!(!t.claude_has_focus(), "a closed panel takes no focus");
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        assert!(!t.claude_has_focus(), "opening it does not focus it");
        let _ = t.update(TerminalMessage::FocusClaudePanel, Some(&a()));
        assert!(t.claude_has_focus());
        assert!(!t.takes_keys(false), "the shell no longer gets the keys");
        let _ = t.update(TerminalMessage::FocusPane(0), Some(&a()));
        assert!(!t.claude_has_focus());
    }

    #[test]
    fn claude_focus_ends_on_app_focus_close_and_hide() {
        let mut t = single_k1();
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        for end in [TerminalMessage::FocusApp, TerminalMessage::CloseClaudePanel, TerminalMessage::Focus(0)] {
            let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
            let _ = t.update(TerminalMessage::FocusClaudePanel, Some(&a()));
            assert!(t.claude_has_focus());
            let _ = t.update(end, Some(&a()));
            assert!(!t.claude_has_focus());
        }
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        let _ = t.update(TerminalMessage::FocusClaudePanel, Some(&a()));
        t.sync(None);
        assert!(!t.claude_has_focus(), "no scope, no focus");
    }

    #[test]
    fn closing_the_claude_panel_closes_only_the_panel() {
        let mut t = single_k1();
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        let _ = t.update(TerminalMessage::CloseClaudePanel, Some(&a()));
        assert!(!t.panel.claude.open);
        assert_eq!(t.panel.slots()[0], t.roster.id_of_key("k1"), "the Terminal still shows");
        assert_eq!(t.owned_by(&a()).len(), 1, "and is still open");
    }

    #[test]
    fn pinning_following_and_opening_a_pinned_session_move_the_panel_mode() {
        use crate::terminal::claude_panel::ClaudeMode;
        let mut t = single_k1();
        let _ = t.update(TerminalMessage::OpenPinnedClaudePanel("s1".into()), Some(&a()));
        assert_eq!((t.panel.claude.open, t.panel.claude.mode.clone()), (true, ClaudeMode::Pinned("s1".into())));
        let _ = t.update(TerminalMessage::PinClaudePanel("s2".into()), Some(&a()));
        assert_eq!(t.panel.claude.mode, ClaudeMode::Pinned("s2".into()));
        let _ = t.update(TerminalMessage::FollowClaudePanel, Some(&a()));
        assert_eq!(t.panel.claude.mode, ClaudeMode::Following);
        assert!(t.panel.claude.open, "following again leaves it open");
    }

    #[test]
    fn choosing_another_terminal_keeps_the_claude_panel_where_it_is() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        t.restore_panel(&panel("single", [Some("k1"), None, None, None]));
        t.sync(Some(&a()));
        let (k1, k2) = (t.roster.id_of_key("k1").unwrap(), t.roster.id_of_key("k2").unwrap());
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        let _ = t.update(TerminalMessage::Select(k2), Some(&a()));
        assert!(t.panel.claude.open);
        let _ = t.update(TerminalMessage::Select(k1), Some(&a()));
        assert!(t.panel.claude.open);
        assert!(t.panel.groups.is_empty());
    }

    #[test]
    fn toggle_claude_panel_closes_then_restores_mode_and_shows_a_hidden_panel() {
        use crate::terminal::claude_panel::ClaudeMode;
        let mut t = single_k1();
        let _ = t.update(TerminalMessage::ToggleClaudePanel, Some(&a()));
        assert_eq!((t.panel.claude.open, t.panel.claude.mode.clone()), (true, ClaudeMode::Following));
        let _ = t.update(TerminalMessage::OpenPinnedClaudePanel("s1".into()), Some(&a()));
        let _ = t.update(TerminalMessage::ToggleClaudePanel, Some(&a()));
        assert!(!t.panel.claude.open);
        assert_eq!(
            t.palette_claude_panel(Some(&a())),
            crate::palette_results::ClaudePanelCommand::Show
        );
        // Hide the Terminal panel: toggling shows both, in the same mode.
        t.panel.visible = false;
        let _ = t.update(TerminalMessage::ToggleClaudePanel, Some(&a()));
        assert!(t.panel.claude.open && t.panel.visible);
        assert_eq!(t.panel.claude.mode, ClaudeMode::Pinned("s1".into()));
    }

    #[test]
    fn opening_the_claude_panel_with_no_terminal_gives_it_focus() {
        for msg in [
            TerminalMessage::ShowClaudePanel,
            TerminalMessage::ToggleClaudePanel,
            TerminalMessage::OpenPinnedClaudePanel("s1".into()),
        ] {
            let mut t = TerminalState::new();
            let _ = t.update(msg.clone(), Some(&a()));
            assert!(t.claude_has_focus(), "{msg:?}");
            assert!(!t.focused);
        }
    }

    #[test]
    fn opening_the_claude_panel_with_a_terminal_keeps_focus_on_it() {
        let mut t = single_k1();
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        assert!(t.focused && !t.claude_has_focus());
    }

    #[test]
    fn show_claude_panel_at_four_panes_still_opens() {
        let mut t = grid_of_four();
        let before = t.panel.tree.clone();
        let _ = t.update(TerminalMessage::ShowClaudePanel, Some(&a()));
        assert_eq!(t.panel.tree, before);
        assert!(t.panel.claude.open);
        assert_eq!(
            t.palette_claude_panel(Some(&a())),
            crate::palette_results::ClaudePanelCommand::Hide
        );
    }

    #[test]
    fn cycling_pane_focus_follows_tree_order_and_wraps() {
        let mut t = grid_of_four();
        let key = |t: &TerminalState| t.roster.key_of(t.focused_terminal().unwrap()).unwrap();
        assert_eq!(key(&t), "k1");
        let _ = t.update(TerminalMessage::CyclePane(1), Some(&a()));
        assert_eq!(key(&t), "k2");
        let _ = t.update(TerminalMessage::CyclePane(-1), Some(&a()));
        let _ = t.update(TerminalMessage::CyclePane(-1), Some(&a()));
        assert_eq!(key(&t), "k4");
    }

    #[test]
    fn closing_a_shown_terminal_removes_its_pane() {
        let mut t = grid_of_four();
        let id = |t: &TerminalState, k: &str| t.roster.id_of_key(k).unwrap();
        let k2 = id(&t, "k2");
        let _ = t.update(TerminalMessage::CloseConfirmed(k2), Some(&a()));
        t.sync(Some(&a()));
        assert_eq!(t.panel.pane_count(), 3);
        assert_eq!(t.shown[..3], [Some(id(&t, "k1")), Some(id(&t, "k3")), Some(id(&t, "k4"))]);
        for k in ["k1", "k3", "k4"] {
            let _ = t.update(TerminalMessage::CloseConfirmed(id(&t, k)), Some(&a()));
        }
        assert_eq!((t.panel.pane_count(), t.panel.slots()), (1, [None; MAX_PANES]));
    }

    #[test]
    fn close_pane_menu_targets_the_focused_terminal_and_is_a_no_op_otherwise() {
        let mut t = grid_of_four();
        let _ = t.update(TerminalMessage::Focus(2), Some(&a()));
        let want = t.panel.focused_terminal().unwrap();
        t.panel.visible = true;
        assert!(matches!(
            t.close_focused_pane_message(Some(&a())),
            Some(TerminalMessage::Close(id)) if id == want
        ));
        assert!(t.close_focused_pane_message(None).is_none());
        t.panel.visible = false;
        assert!(t.close_focused_pane_message(Some(&a())).is_none());
    }

    #[test]
    fn split_at_four_panes_and_unsplit_with_one_change_nothing() {
        let mut t = grid_of_four();
        let _ = t.update(TerminalMessage::Split, Some(&a()));
        assert_eq!(t.panel.pane_count(), 4);
        let _ = t.update(TerminalMessage::Unsplit, Some(&a()));
        let before = t.panel.pane_count();
        let _ = t.update(TerminalMessage::Unsplit, Some(&a()));
        assert_eq!(t.panel.pane_count(), before);
        assert_eq!(t.owned_by(&a()).len(), 4);
    }

    #[test]
    fn unsplit_goes_back_to_one_pane_and_the_others_stay_open() {
        let mut t = grid_of_four();
        let _ = t.update(TerminalMessage::Focus(2), Some(&a()));
        let _ = t.update(TerminalMessage::Unsplit, Some(&a()));
        t.sync(Some(&a()));
        assert_eq!(t.panel.pane_count(), 1);
        assert_eq!(t.roster.key_of(t.focused_terminal().unwrap()).as_deref(), Some("k3"));
        assert_eq!(t.owned_by(&a()).len(), 4);
    }

    /// k1, k2 in two columns, k3 on its own; the focus on k1.
    fn two_columns_and_a_spare() -> TerminalState {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a"), record("k3", "a")]);
        t.restore_panel(&panel("columns", [Some("k1"), Some("k2"), None, None]));
        t.sync(Some(&a()));
        t
    }

    #[test]
    fn show_here_replaces_the_focused_pane_and_leaves_the_displaced_on_its_own() {
        let mut t = two_columns_and_a_spare();
        let id = |t: &TerminalState, k: &str| t.roster.id_of_key(k).unwrap();
        let (k1, k2, k3) = (id(&t, "k1"), id(&t, "k2"), id(&t, "k3"));
        let names: Vec<_> = t.palette_terminals(Some(&a())).into_iter().map(|(i, _)| i).collect();
        assert_eq!(names, vec![k2, k3], "everything but the focused pane's Terminal");
        let _ = t.update(TerminalMessage::ShowOnFocusedPane(k3), Some(&a()));
        assert_eq!(t.panel.slots()[..2], [Some(k3), Some(k2)]);
        assert!(!t.panel.slots().contains(&Some(k1)));
        assert_eq!(t.owned_by(&a()).len(), 3, "k1 stays open");
    }

    #[test]
    fn a_new_terminal_with_every_pane_filled_takes_the_focused_pane() {
        let mut t = grid_of_four();
        let _ = t.update(TerminalMessage::CyclePane(1), Some(&a()));
        let displaced = t.focused_terminal().unwrap();
        // The Host makes it: the Create names the focused Pane, the adopt fills it.
        let (_, slot) = t.host_create(&TerminalMessage::New, &a()).expect("a call");
        assert_eq!(slot, 1);
        t.host_expect("h1".into(), a(), slot);
        t.host_adopt("h1", "Terminal 5", Scope::tab_n(1));
        assert!(t.host_place_expected());
        let new = t.focused_terminal().unwrap();
        assert_ne!(new, displaced);
        assert_eq!((t.panel.pane_count(), t.panel.focused_pane), (4, 1), "same split, same focus");
        assert!(t.panel.groups.is_empty(), "the split is not parked");
        assert!(!t.panel.slots().contains(&Some(displaced)));
        assert!(t.owned_by(&a()).contains(&displaced), "the displaced one is back in the strip on its own");
        assert_eq!(t.owned_by(&a()).len(), 5);
    }

    #[test]
    fn a_moved_in_terminal_with_every_pane_filled_takes_the_focused_pane() {
        let mut t = grid_of_four();
        t.restore_records(vec![record("k1", "a"), record("k2", "a"), record("k3", "a"), record("k4", "a"),
            Stored { tab_id: Scope::tab_n(2), ..record("k5", "a") }]);
        t.restore_panel(&panel("grid", [Some("k1"), Some("k2"), Some("k3"), Some("k4")]));
        t.sync(Some(&a()));
        let _ = t.update(TerminalMessage::CyclePane(1), Some(&a()));
        let _ = t.update(TerminalMessage::CyclePane(1), Some(&a()));
        let displaced = t.focused_terminal().unwrap();
        let k5 = t.roster.id_of_key("k5").unwrap();
        assert!(t.move_into(k5, &a()));
        assert_eq!((t.panel.pane_count(), t.panel.focused_pane), (4, 2));
        assert_eq!(t.panel.focused_terminal(), Some(k5));
        assert!(t.panel.groups.is_empty());
        assert!(!t.panel.slots().contains(&Some(displaced)));
        assert!(t.owned_by(&a()).contains(&displaced));
    }

    #[test]
    fn show_here_swaps_a_terminal_showing_in_another_pane() {
        let mut t = two_columns_and_a_spare();
        let id = |t: &TerminalState, k: &str| t.roster.id_of_key(k).unwrap();
        let (k1, k2) = (id(&t, "k1"), id(&t, "k2"));
        let _ = t.update(TerminalMessage::ShowOnFocusedPane(k2), Some(&a()));
        assert_eq!(t.panel.slots()[..2], [Some(k2), Some(k1)]);
        assert_eq!(t.panel.focused_terminal(), Some(k2));
    }

    #[test]
    fn show_here_pulls_the_terminal_out_of_a_parked_group() {
        let mut t = two_columns_and_a_spare();
        let id = |t: &TerminalState, k: &str| t.roster.id_of_key(k).unwrap();
        let (k1, k2, k3) = (id(&t, "k1"), id(&t, "k2"), id(&t, "k3"));
        // k1|k2 parked as a group, k3 showing alone.
        t.panel.show_new_group();
        t.panel.assign(0, k3);
        assert_eq!(t.panel.groups.len(), 1);
        let _ = t.update(TerminalMessage::ShowOnFocusedPane(k1), Some(&a()));
        assert_eq!(t.panel.slots()[0], Some(k1));
        assert!(t.panel.groups.is_empty(), "the group left with one Terminal dissolves");
        assert!(!t.panel.slots().contains(&Some(k2)) && !t.panel.slots().contains(&Some(k3)));
    }

    #[test]
    fn dragging_a_divider_moves_weight_and_a_double_click_evens_it() {
        let mut t = grid_of_four();
        let before = t.panel.tree.clone();
        let _ = t.update(
            TerminalMessage::SplitDragStart { path: vec![0], after: 0, horizontal: true },
            Some(&a()),
        );
        let _ = t.update(TerminalMessage::DragMove(400.0, 100.0), Some(&a()));
        let _ = t.update(TerminalMessage::DragMove(480.0, 100.0), Some(&a()));
        let _ = t.update(TerminalMessage::DragEnd, Some(&a()));
        assert_ne!(t.panel.tree, before, "the first row's divider moved");
        let _ = t.update(TerminalMessage::ResetSplit(vec![0]), Some(&a()));
        assert_eq!(t.panel.tree, before);
    }

    fn flag_done(t: &mut TerminalState, id: TerminalId) {
        t.set_window_focused(false);
        t.take_signal(id, &status(super::super::ProgramState::Done));
        assert_eq!(t.attention.get(&id).copied(), Some(Need::Done));
    }

    #[test]
    fn revealing_in_a_hidden_panel_shows_it_focuses_the_terminal_and_clears_its_need() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        let (k1, k2) = (t.roster.id_of_key("k1").unwrap(), t.roster.id_of_key("k2").unwrap());
        t.restore_panel(&StoredPanel { visible: false, ..panel("columns", [Some("k1"), Some("k2"), None, None]) });
        flag_done(&mut t, k2);
        t.reveal(k2, Some(&a()));
        assert!(t.stored_panel().visible && t.focused);
        assert_eq!(t.focused_terminal(), Some(k2));
        assert_eq!(t.panel.slots()[..2], [Some(k1), Some(k2)], "the arrangement is as it was");
        assert!(t.attention.get(&k2).is_none());
    }

    #[test]
    fn revealing_a_terminal_in_a_pane_only_focuses_that_pane() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a")]);
        let (k1, k2) = (t.roster.id_of_key("k1").unwrap(), t.roster.id_of_key("k2").unwrap());
        t.restore_panel(&panel("columns", [Some("k1"), Some("k2"), None, None]));
        t.panel.focus(0);
        flag_done(&mut t, k2);
        let (tree, groups) = (t.panel.tree.clone(), t.panel.groups.len());
        t.reveal(k2, Some(&a()));
        assert_eq!(t.focused_terminal(), Some(k2));
        assert_eq!(t.panel.slots()[..2], [Some(k1), Some(k2)]);
        assert_eq!((t.panel.tree.clone(), t.panel.groups.len()), (tree, groups), "nothing rearranged");
        assert!(t.attention.get(&k2).is_none());
    }

    #[test]
    fn revealing_a_strip_only_terminal_brings_back_its_own_split_without_taking_the_focused_pane() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a"), record("k2", "a"), record("k3", "a")]);
        let ids: Vec<_> = ["k1", "k2", "k3"].iter().map(|k| t.roster.id_of_key(k).unwrap()).collect();
        t.restore_panel(&panel("columns", [Some("k1"), Some("k2"), None, None]));
        // k3 shows alone; the k1 | k2 split is put away.
        t.reveal(ids[2], Some(&a()));
        assert_eq!(t.panel.slots(), [Some(ids[2]), None, None, None]);
        flag_done(&mut t, ids[1]);
        t.reveal(ids[1], Some(&a()));
        assert_eq!(t.panel.slots()[..2], [Some(ids[0]), Some(ids[1])], "its split is back");
        assert_eq!(t.focused_terminal(), Some(ids[1]));
        assert_eq!(t.shown[..2], [Some(ids[0]), Some(ids[1])], "the panes redraw with the split");
        assert!(!t.shown.contains(&Some(ids[2])), "k3 was put away, not overwritten");
        assert!(t.attention.get(&ids[1]).is_none());
        // k3 still has its own arrangement to come back to.
        t.reveal(ids[2], Some(&a()));
        assert_eq!(t.panel.slots(), [Some(ids[2]), None, None, None]);
    }

    #[test]
    fn revealing_clears_the_need_even_when_no_pane_could_draw_it() {
        let mut t = TerminalState::new();
        t.restore_records(vec![record("k1", "a")]);
        let id = t.roster.id_of_key("k1").unwrap();
        // No window size, no sync: nothing is laid out or drawn.
        flag_done(&mut t, id);
        t.reveal(id, Some(&a()));
        assert!(t.attention.get(&id).is_none());
        assert!(t.tab_need(Scope::tab_n(1)).is_none());
    }

    #[test]
    fn revealing_a_terminal_from_another_tab_does_nothing() {
        let mut t = TerminalState::new();
        let id = TerminalId(1);
        t.roster.add(id, &Scope::new(Scope::tab_n(2), "a", None), None);
        t.reveal(id, Some(&a()));
        assert!(!t.stored_panel().visible);
    }

    /// The Host's facts for hosted Terminals h1, h2: `waiting` need you.
    fn host_rows(waiting: &[&str]) -> Option<std::collections::HashMap<String, crate::terminal_list::HostFact>> {
        use crate::terminal_list::{Bucket, HostFact};
        Some(
            ["h1", "h2"]
                .iter()
                .enumerate()
                .map(|(i, k)| {
                    let need = waiting.contains(k);
                    let fact = HostFact {
                        bucket: if need { Bucket::NeedsYou } else { Bucket::Idle },
                        busy: false,
                        name: k.to_string(),
                        position: i as u32,
                        need: need.then_some(Need::Done),
                    };
                    (k.to_string(), fact)
                })
                .collect(),
        )
    }

    /// Facts for hosted Terminals: (key, busy), all Open.
    fn busy_facts(rows: &[(&str, bool)]) -> Option<std::collections::HashMap<String, crate::terminal_list::HostFact>> {
        use crate::terminal_list::{Bucket, HostFact};
        Some(
            rows.iter()
                .enumerate()
                .map(|(i, (k, busy))| {
                    let fact = HostFact {
                        bucket: if *busy { Bucket::Working } else { Bucket::Idle },
                        busy: *busy,
                        name: k.to_string(),
                        position: i as u32,
                        need: None,
                    };
                    (k.to_string(), fact)
                })
                .collect(),
        )
    }

    #[test]
    fn busy_open_and_movable_read_the_hosts_roster() {
        let mut t = TerminalState::new();
        t.host_adopt("h1", "one", Scope::tab_n(1));
        t.host_adopt("h2", "two", Scope::tab_n(1));
        t.host_adopt("h3", "three", Scope::tab_n(2));
        let (h1, h2, h3) = (t.id_of_key("h1").unwrap(), t.id_of_key("h2").unwrap(), t.id_of_key("h3").unwrap());
        // No roster (link down): nothing is Open or Busy.
        assert!(!t.any_busy() && !t.any_open());
        assert_eq!((t.tab_open_count(Scope::tab_n(1)), t.busy_names(Scope::tab_n(1))), (0, vec![]));
        // h2 is Stopped (no fact), h1 runs a program, h3 is idle.
        t.set_host_facts(busy_facts(&[("h1", true), ("h3", false)]));
        assert!(t.any_busy() && t.any_open());
        assert_eq!(t.busy_names(Scope::tab_n(1)), vec!["one".to_string()]);
        assert!(t.busy_names(Scope::tab_n(2)).is_empty());
        assert_eq!((t.tab_open_count(Scope::tab_n(1)), t.tab_open_count(Scope::tab_n(2))), (1, 1));
        assert!(t.close_needs_confirm(h1) && !t.close_needs_confirm(h2) && !t.close_needs_confirm(h3));
        let titles = [(Scope::tab_n(1), "A".to_string()), (Scope::tab_n(2), "B".to_string())];
        let groups = t.movable(Scope::tab_n(1), &titles);
        assert_eq!(groups.len(), 1);
        assert_eq!((groups[0].items[0].busy, groups[0].items[0].exited), (false, false));
        let groups = t.movable(Scope::tab_n(2), &titles);
        let busy: Vec<_> = groups[0].items.iter().map(|i| (i.id, i.busy)).collect();
        assert_eq!(busy, vec![(h1, true), (h2, false)]);
        // Nothing busy once the program ends.
        t.set_host_facts(busy_facts(&[("h1", false)]));
        assert!(!t.any_busy());
    }

    #[test]
    fn typing_into_the_focused_terminal_needs_an_open_host_terminal() {
        let mut t = TerminalState::new();
        t.host_adopt("h1", "one", Scope::tab_n(1));
        let id = t.id_of_key("h1").unwrap();
        t.panel.visible = true;
        t.place(0, id);
        assert!(!t.type_into_focused("hi".into()), "Stopped or link down: no");
        t.set_host_facts(busy_facts(&[("h1", false)]));
        assert!(t.type_into_focused("hi".into()));
    }

    /// What Cmd+P does: reveal the top Needs-you row of the list. The Host
    /// clears the need once the person looks (JRST-805); `still` is what it
    /// then reports as waiting.
    fn press_cmd_p(t: &mut TerminalState, tick: u64, still: &[&str]) -> Option<TerminalId> {
        let tabs = [(Scope::tab_n(1), "t".to_string())];
        let now = std::time::Instant::now() + std::time::Duration::from_secs(tick);
        t.refresh_list(&tabs, Some(Scope::tab_n(1)), now);
        let id = t.list().first_needing_you()?;
        t.reveal(id, Some(&a()));
        t.set_host_facts(host_rows(still));
        t.refresh_list(&tabs, Some(Scope::tab_n(1)), now + std::time::Duration::from_millis(1));
        Some(id)
    }

    #[test]
    fn cmd_p_walks_the_terminals_that_need_you_in_list_order_then_does_nothing() {
        let mut t = TerminalState::new();
        t.host_adopt("h1", "h1", Scope::tab_n(1));
        t.host_adopt("h2", "h2", Scope::tab_n(1));
        let h1 = t.id_of_key("h1").unwrap();
        t.set_host_facts(host_rows(&["h1", "h2"]));
        let tabs = [(Scope::tab_n(1), "t".to_string())];
        t.refresh_list(&tabs, Some(Scope::tab_n(1)), std::time::Instant::now());
        let needing = crate::terminal_list::Bucket::NeedsYou;
        let order: Vec<_> = t.list().rows.iter().filter(|r| r.bucket == needing).map(|r| r.id).collect();
        assert_eq!(order.len(), 2);
        let other = if order[0] == h1 { "h2" } else { "h1" };
        assert_eq!(press_cmd_p(&mut t, 1, &[other]), Some(order[0]));
        assert_eq!(t.focused_terminal(), Some(order[0]));
        assert_eq!(press_cmd_p(&mut t, 2, &[]), Some(order[1]));
        assert_eq!(t.focused_terminal(), Some(order[1]));
        assert_eq!(press_cmd_p(&mut t, 3, &[]), None, "nothing is waiting any more");
        assert_eq!(t.focused_terminal(), Some(order[1]), "a no-op leaves the focus alone");
    }

    // The Terminals section's list (JRST-639), over real /bin/sh shells.

    fn open_sh(t: &mut TerminalState, tab: u128) -> TerminalId {
        let config = crate::terminal::SpawnConfig {
            team: "a".into(),
            cols: 80,
            rows: 24,
            theme: active_term_theme(),
            cwd: None,
            program: Some(("/bin/sh".into(), vec![])),
        };
        let id = t.terminals.spawn(config).unwrap();
        t.roster.add(id, &Scope::new(Scope::tab_n(tab), "a", None), None);
        id
    }

    fn tabs(ns: &[u128]) -> Vec<(TabId, String)> {
        ns.iter().map(|n| (Scope::tab_n(*n), format!("Tab {n}"))).collect()
    }

    fn rows(t: &TerminalState) -> Vec<TerminalId> {
        t.list().rows.iter().map(|r| r.id).collect()
    }

    fn finish(t: &mut TerminalState) {
        for c in t.terminals.close_all() {
            let _ = c.wait();
        }
    }

    #[test]
    fn the_list_has_open_terminals_of_open_tabs_including_the_active_one() {
        let mut t = TerminalState::new();
        let (one, two, closed) = (open_sh(&mut t, 1), open_sh(&mut t, 2), open_sh(&mut t, 3));
        t.refresh_list(&tabs(&[1, 2]), Some(Scope::tab_n(1)), std::time::Instant::now());
        let mut got = rows(&t);
        got.sort_by_key(|id| id.0);
        assert_eq!(got, vec![one, two], "the Tab that isn't open is left out");
        assert!(!got.contains(&closed));
        assert_eq!(t.list().counts.idle, 2);
        let row = t.list().rows.iter().find(|r| r.id == one).unwrap();
        assert_eq!((row.tab_id, row.tab_title.as_str()), (Scope::tab_n(1), "Tab 1"));
        finish(&mut t);
    }

    #[test]
    fn a_claude_panel_is_not_a_row_or_a_count_in_the_terminal_list() {
        let mut t = TerminalState::new();
        let one = open_sh(&mut t, 1);
        t.panel.show(one);
        t.panel.visible = true;
        t.panel.claude.open_following();
        t.refresh_list(&tabs(&[1]), Some(Scope::tab_n(1)), std::time::Instant::now());
        assert_eq!(rows(&t), vec![one]);
        assert_eq!(t.list().counts.idle, 1);
        assert_eq!(t.list().first_needing_you(), None);
        finish(&mut t);
    }

    #[test]
    fn a_terminal_that_needs_you_moves_in_and_out_of_needs_you() {
        let mut t = TerminalState::new();
        let (one, two) = (open_sh(&mut t, 1), open_sh(&mut t, 1));
        let tabs = tabs(&[1]);
        let now = std::time::Instant::now();
        t.set_window_focused(false);
        t.take_signal(two, &status(super::super::ProgramState::Done));
        t.refresh_list(&tabs, Some(Scope::tab_n(1)), now);
        assert_eq!(t.list().counts.needs_you, 1);
        assert_eq!(rows(&t), vec![one, two], "rows keep strip order, whatever their state");
        t.attention.remove(&two);
        t.refresh_list(&tabs, Some(Scope::tab_n(1)), now + std::time::Duration::from_secs(1));
        assert_eq!((t.list().counts.needs_you, t.list().counts.idle), (0, 2));
        finish(&mut t);
    }

    /// /bin/sh is bash on macOS.
    fn is_shell(name: &str) -> bool {
        matches!(name, "sh" | "bash")
    }

    #[test]
    fn the_activity_tick_reads_names_for_every_open_terminal_but_samples_only_busy_ones() {
        let mut t = TerminalState::new();
        assert!(t.terminals.ids().is_empty());
        let id = open_sh(&mut t, 1);
        assert!(!t.terminals.ids().is_empty());
        assert!(!t.terminals.is_busy(id), "a shell at its prompt is not Busy");
        let now = std::time::Instant::now();
        // The fresh shell may still be named for the process that forked it;
        // read again (with a fresh probe, as names are cached) until it is.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            t.activity = super::super::activity::ActivityProbe::new();
            t.sample_activity(now);
            t.sample_activity(now + std::time::Duration::from_secs(2));
            let named = t.activity.get(id).and_then(|a| a.name.as_deref()).is_some_and(is_shell);
            if named || !cfg!(target_os = "macos") || std::time::Instant::now() > deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let act = t.activity.get(id).expect("an idle shell is still read");
        assert!(!act.cpu_active && act.cpu_active_at.is_none(), "CPU is sampled only for Busy Terminals");
        t.refresh_list(&tabs(&[1]), Some(Scope::tab_n(1)), now);
        if cfg!(target_os = "macos") {
            assert!(is_shell(&t.list().rows[0].middle), "a shell at a prompt shows the shell's name: {:?}", t.list().rows[0].middle);
        }
        assert_eq!(t.list().counts.idle, 1);
        finish(&mut t);
    }

    #[test]
    fn rebuilding_the_list_for_twenty_terminals_is_cheap() {
        let mut t = TerminalState::new();
        for _ in 0..20 {
            open_sh(&mut t, 1);
        }
        let tabs = tabs(&[1]);
        let active = Some(Scope::tab_n(1));
        let now = std::time::Instant::now();
        t.sample_activity(now);
        t.refresh_list(&tabs, active, now);
        let runs = 20;
        let started = std::time::Instant::now();
        for i in 0..runs {
            t.refresh_list(&tabs, active, now + std::time::Duration::from_millis(i));
        }
        let each = started.elapsed() / runs as u32;
        eprintln!("20-Terminal list rebuild: {each:?}");
        assert_eq!(t.list().rows.len(), 20);
        // One foreground read per Terminal: well under a millisecond in
        // practice; the bound is loose so a busy machine does not flake.
        assert!(each < std::time::Duration::from_millis(5), "rebuild took {each:?}");
        finish(&mut t);
    }

    #[test]
    fn a_terminal_that_leaves_the_snapshot_loses_its_activity_at_once() {
        let mut t = TerminalState::new();
        let (one, two) = (open_sh(&mut t, 1), open_sh(&mut t, 2));
        let now = std::time::Instant::now();
        t.sample_activity(now);
        assert!(t.activity.get(one).is_some() && t.activity.get(two).is_some());
        // Tab 2 is closed: its Terminal is no longer in the snapshot.
        t.refresh_list(&tabs(&[1]), Some(Scope::tab_n(1)), now);
        assert!(t.activity.get(one).is_some());
        assert!(t.activity.get(two).is_none());
        finish(&mut t);
    }

    #[test]
    fn sampled_activity_reaches_the_snapshot() {
        let mut t = TerminalState::new();
        let id = open_sh(&mut t, 1);
        t.activity.insert(
            id,
            Activity { cpu_active: true, cpu_active_at: None, name: Some("vim".into()), kind: ProgramKind::Claude },
        );
        let snaps = t.list_snapshots(&tabs(&[1]), Some(Scope::tab_n(1)));
        assert_eq!(snaps.len(), 1);
        assert!(snaps[0].cpu_active);
        assert_eq!(snaps[0].program_name, "vim");
        assert_eq!(snaps[0].kind, ProgramKind::Claude);
        finish(&mut t);
    }

    #[test]
    fn stopped_and_closed_terminals_leave_the_list_and_their_state() {
        let mut t = TerminalState::new();
        let (one, _two, _three) = (open_sh(&mut t, 1), open_sh(&mut t, 2), open_sh(&mut t, 2));
        let now = std::time::Instant::now();
        t.refresh_list(&tabs(&[1, 2]), Some(Scope::tab_n(1)), now);
        assert_eq!((t.list().rows.len(), t.list_state.len()), (3, 3));
        // Tab 2 closes but may come back: its shells stop.
        t.stop_tab(Scope::tab_n(2));
        t.refresh_list(&tabs(&[1]), Some(Scope::tab_n(1)), now);
        assert_eq!(rows(&t), vec![one]);
        assert_eq!(t.list_state.len(), 1);
        // A Terminal closed from the strip goes at once.
        t.close(one);
        t.refresh_list(&tabs(&[1]), Some(Scope::tab_n(1)), now);
        assert!(t.list().rows.is_empty());
        assert_eq!(t.list_state.len(), 0);
        finish(&mut t);
    }
}


/// What the Claude panel shows (none while it is closed or the Terminal panel
/// it draws in is hidden).
fn claude_screen_of(
    panel_visible: bool,
    claude: &super::claude_panel::ClaudePanel,
) -> Option<super::claude_panel::ClaudeMode> {
    (panel_visible && claude.open).then(|| claude.mode.clone())
}

#[cfg(test)]
mod claude_screen_tests {
    use super::claude_screen_of;
    use crate::terminal::claude_panel::{ClaudeMode, ClaudePanel};

    fn open(mode: ClaudeMode) -> ClaudePanel {
        ClaudePanel { open: true, mode, width: None }
    }

    #[test]
    fn the_watcher_is_told_the_session_only_while_the_panel_is_open_and_visible() {
        let pinned = ClaudeMode::Pinned("s".into());
        assert_eq!(claude_screen_of(true, &open(pinned.clone())), Some(pinned.clone()));
        assert_eq!(claude_screen_of(true, &open(ClaudeMode::Following)), Some(ClaudeMode::Following));
        // Hidden Terminal panel: nothing on screen.
        assert_eq!(claude_screen_of(false, &open(pinned.clone())), None);
        // Closed Claude panel: nothing on screen, whatever it was pinned to.
        let closed = ClaudePanel { open: false, mode: pinned, width: None };
        assert_eq!(claude_screen_of(true, &closed), None);
    }
}
