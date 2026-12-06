//! Panel rules with no Iced and no engine: sizes, which Terminal a pane
//! shows, and what Cmd+J does. `PanelState` is the active Tab's panel state;
//! other Tabs park theirs as a `StoredPanel` (keys, not ids).
use super::pane_tree::{normalize, screen_axis, ClaudePane, PaneContent, PaneNode, PaneTree, ScreenAxis, SplitAxis, StoredTree};
use super::TerminalId;
use crate::db::panel_states::{StoredGroup, StoredPanel};
use crate::window_arrangement::{Arrangement, Dock as ArrangedDock};

pub const MIN_HEIGHT: f32 = 120.0;
/// The main area keeps at least this much.
pub const MAIN_MIN: f32 = 200.0;
/// Height of the strip above the panes.
pub const STRIP_HEIGHT: f32 = 28.0;
/// Default width of the sidebar while expanded, which the panel doesn't cover.
/// Collapsed (Cmd+B) it takes no width.
pub const SIDEBAR_WIDTH: f32 = 220.0;

/// Gap between panes, in pixels. It is also the divider a drag resizes
/// panes by, so it is wide enough to grab.
/// Panes float as panels of their own, so it matches the gap between panels.
pub const PANE_GAP: f32 = crate::views::panel_card::GUTTER;
/// Narrowest (or shortest) a pane gets from dragging a divider.
pub const MIN_TRACK: f32 = 60.0;
/// Most panes any layout has.
pub const MAX_PANES: usize = 4;

/// Where the panel sits: one enum shared with the window arrangement.
/// Device-wide, stored in the config as "bottom", "left" or "right".
pub use crate::window_arrangement::Dock;

/// The Terminal in each slot: the live tree's Panes in tree order (slot `n`
/// is the `n`th Pane), which the view and PTY sizing read.
pub type Panes = [Option<TerminalId>; MAX_PANES];

/// What one Tab remembers about its panel: whether it shows, how tall, the
/// Pane tree and which Pane has focus. Terminals themselves live outside.
/// Each Tab parks its own.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelState {
    pub visible: bool,
    /// `None` means the default, a third of the window.
    pub height: Option<f32>,
    /// The Panes showing and how they share the panel.
    pub tree: PaneTree,
    /// Position (tree order, see `PaneTree::panes`) of the Pane that has
    /// focus. Always inside the tree.
    pub focused_pane: usize,
    /// Split groups other than the one showing, as in VS Code: choosing one
    /// of their Terminals brings the whole split back. A Terminal in no
    /// group and not showing is alone, and shows in one pane.
    pub groups: Vec<Group>,
}

impl Default for PanelState {
    fn default() -> Self {
        PanelState { visible: false, height: None, tree: PaneTree::single_empty(), focused_pane: 0, groups: Vec::new() }
    }
}

/// What "Show Claude pane" did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowClaude {
    /// The Tab's following Claude pane was showing; it took focus.
    Focused(usize),
    /// It was in a parked split, which came back with it focused.
    Restored(usize),
    /// A new following pane was split off the focused pane (position).
    Opened(usize),
    /// Four panes are showing and the Tab has no following pane.
    FourPanes,
}

/// One entry of the strip: a group's Terminals, in pane order.
#[derive(Debug, Clone, PartialEq)]
pub struct StripGroup {
    /// The member the entry acts on: the focused pane's Terminal. Renaming
    /// and closing from the strip apply to it.
    pub focused: TerminalId,
    pub members: Vec<TerminalId>,
    /// The group is the one in the panes.
    pub showing: bool,
}

/// A split parked while the panel shows another group: two or more
/// Terminals with their tree and focus.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub tree: PaneTree,
    /// Tree-order position of the focused Pane.
    pub focused: usize,
}

impl Group {
    fn members(&self) -> impl Iterator<Item = TerminalId> {
        self.tree.panes().into_iter().flatten()
    }

    fn focused_terminal(&self) -> Option<TerminalId> {
        self.tree.panes().get(self.focused).copied().flatten()
    }

    fn to_stored(&self, key_of: &impl Fn(TerminalId) -> Option<String>) -> StoredGroup {
        StoredGroup { tree: serde_json::from_str(&self.tree.to_json(key_of)).ok(), focused: self.focused }
    }
}

/// Run `f` on every Pane's Terminal slot, in tree order, with its position.
fn for_each_pane(node: &mut PaneNode, seen: &mut usize, f: &mut impl FnMut(usize, &mut PaneContent)) {
    match node {
        PaneNode::Pane(t) => {
            f(*seen, t);
            *seen += 1;
        }
        PaneNode::Split { children, .. } => {
            for c in children {
                for_each_pane(&mut c.node, seen, f);
            }
        }
    }
}

impl PaneTree {
    fn each_pane(&mut self, mut f: impl FnMut(usize, &mut PaneContent)) {
        for_each_pane(&mut self.root, &mut 0, &mut f);
    }
}

impl PanelState {
    /// The Terminal in the focused pane.
    pub fn focused_terminal(&self) -> Option<TerminalId> {
        self.tree.panes().get(self.focused_pane).copied().flatten()
    }

    /// Panes showing, empty ones included.
    pub fn pane_count(&self) -> usize {
        self.tree.pane_count()
    }

    /// The Terminal in each pane, in tree order, padded with `None` to
    /// `MAX_PANES`.
    pub fn slots(&self) -> Panes {
        let mut out: Panes = [None; MAX_PANES];
        for (slot, id) in self.tree.panes().into_iter().take(MAX_PANES).enumerate() {
            out[slot] = id;
        }
        out
    }

    /// The state with each pane's Terminal as its record `key`, which outlives
    /// a restart or a relaunch (a `TerminalId` doesn't). `key_of` is `None` for
    /// a Terminal that no longer exists.
    pub fn to_stored(&self, key_of: impl Fn(TerminalId) -> Option<String>) -> StoredPanel {
        StoredPanel {
            visible: self.visible,
            height: self.height,
            focused_pane: self.focused_pane,
            groups: self.groups.iter().map(|g| g.to_stored(&key_of)).collect(),
            tree: Some(self.tree.to_json(&key_of)),
        }
    }

    /// The state stored panel `p` describes. Every tree goes through
    /// `normalize`, so damaged JSON loads repaired, a Pane whose key `id_of`
    /// can't find (the Terminal was closed) goes by the collapse rule, and a
    /// key in two panes keeps only the first. A row with no tree (saved before
    /// the Pane tree, and never converted) is one empty Pane, and a parked
    /// group with no tree is dropped: each of its Terminals is alone.
    pub fn from_stored(p: &StoredPanel, id_of: impl Fn(&str) -> Option<TerminalId>) -> PanelState {
        let empty;
        let (showing_json, showing_focus) = match &p.tree {
            Some(json) => (json.as_str(), p.focused_pane),
            None => {
                empty = PaneTree::single_empty().to_json(|_| None);
                (empty.as_str(), 0)
            }
        };
        let group_json: Vec<(String, usize)> =
            p.groups.iter().filter_map(|g| Some((g.tree.as_ref()?.to_string(), g.focused))).collect();
        let groups: Vec<StoredTree<'_>> =
            group_json.iter().map(|(json, focused)| StoredTree { json, focused: *focused }).collect();
        let n = normalize(StoredTree { json: showing_json, focused: showing_focus }, &groups, &id_of);
        let mut state = PanelState {
            visible: p.visible,
            height: p.height,
            tree: n.showing.tree,
            focused_pane: n.showing.focused,
            groups: n.groups.into_iter().map(|g| Group { tree: g.tree, focused: g.focused }).collect(),
        };
        state.tidy_groups(|_| true);
        state
    }

    /// The Terminals showing in the panel's panes.
    fn shown_members(&self) -> impl Iterator<Item = TerminalId> {
        self.tree.panes().into_iter().flatten()
    }

    /// Keep the groups consistent: members `keep` refuses (closed, or now
    /// another Tab's) and Terminals showing or already in an earlier group
    /// leave, with empty panes; a group of one or none goes (its Terminal is
    /// alone).
    pub fn tidy_groups(&mut self, keep: impl Fn(TerminalId) -> bool) {
        let mut seen: Vec<TerminalId> = self.shown_members().collect();
        let groups = std::mem::take(&mut self.groups);
        for mut g in groups {
            let focused = g.focused_terminal();
            // A Claude pane can't be found again by id: follow its position.
            let mut claude_focus = g.focused;
            let claude_focused = g.tree.contents().get(g.focused).is_some_and(PaneContent::is_claude);
            while let Some(at) = g.tree.contents().iter().position(|p| match p {
                PaneContent::Empty => true,
                PaneContent::Terminal(id) => !keep(*id) || seen.contains(id),
                PaneContent::Claude(_) => false,
            }) {
                claude_focus = g.tree.remove_pane_at(at, claude_focus);
            }
            // A split with no Terminal can't be reached from the strip.
            if g.tree.pane_count() < 2 || g.members().next().is_none() {
                continue;
            }
            seen.extend(g.members());
            g.focused = if claude_focused {
                claude_focus
            } else {
                focused.and_then(|f| g.tree.position_of_terminal(f)).unwrap_or(0)
            };
            self.groups.push(g);
        }
    }

    /// Park the group showing when it is a split, so it can come back.
    /// A single pane is a Terminal alone and needs no group. A Claude pane
    /// counts as a pane here, so it parks and returns with its split; a split
    /// with no Terminal has no way back and isn't parked.
    fn park_shown(&mut self) {
        let filled = self.tree.contents().iter().filter(|c| !c.is_empty()).count();
        if filled < 2 || self.shown_members().next().is_none() {
            return;
        }
        self.groups.push(Group { tree: self.tree.clone(), focused: self.focused_pane });
    }

    /// Show the group `id` belongs to, focused on `id`'s pane: the split it
    /// is part of, or `id` alone in one pane. The group showing is parked
    /// when it is a split. A Terminal already showing just takes focus.
    pub fn show(&mut self, id: TerminalId) {
        if let Some(at) = self.tree.position_of_terminal(id) {
            self.focused_pane = at;
            return;
        }
        let from = self.groups.iter().position(|g| g.members().any(|m| m == id));
        self.park_shown();
        match from.map(|i| self.groups.remove(i)) {
            Some(g) => {
                self.focused_pane = g.tree.position_of_terminal(id).unwrap_or(0);
                self.tree = g.tree;
            }
            None => self.show_alone(Some(id)),
        }
    }

    /// One pane showing `id` (or nothing, for a new Terminal to fill). The
    /// split showing is parked first.
    #[cfg(test)]
    pub fn show_new_group(&mut self) {
        self.park_shown();
        self.show_alone(None);
    }

    fn show_alone(&mut self, id: Option<TerminalId>) {
        self.tree = PaneTree { root: PaneNode::Pane(PaneContent::from_terminal(id)) };
        self.focused_pane = 0;
    }

    /// Back to one pane showing the focused Terminal (or, with none focused,
    /// the first one showing). The other Terminals stay open, on their own.
    pub fn unsplit(&mut self) {
        let keep = self.focused_terminal().or_else(|| self.shown_members().next());
        self.show_alone(keep);
    }

    /// The strip's entries: one per group, in the order of each group's
    /// first Terminal in `order` (the Tab's Terminals). A split is one
    /// entry; a Terminal in no split is an entry of its own.
    pub fn strip_groups(&self, order: &[TerminalId]) -> Vec<StripGroup> {
        let shown: Vec<TerminalId> = self.shown_members().collect();
        let mut out: Vec<StripGroup> = Vec::new();
        let mut done: Vec<TerminalId> = Vec::new();
        for &id in order {
            if done.contains(&id) {
                continue;
            }
            let group = if shown.contains(&id) {
                let focused = self.focused_terminal().filter(|f| shown.contains(f)).unwrap_or(id);
                StripGroup { focused, members: shown.clone(), showing: true }
            } else if let Some(g) = self.groups.iter().find(|g| g.members().any(|m| m == id)) {
                let members: Vec<TerminalId> = g.members().collect();
                StripGroup { focused: g.focused_terminal().unwrap_or(id), members, showing: false }
            } else {
                StripGroup { focused: id, members: vec![id], showing: false }
            };
            done.extend(group.members.iter().copied());
            out.push(group);
        }
        out
    }

    /// `old` got a new id (a restart, a restored shell starting): every pane
    /// and group showing it follows.
    pub fn replace_id(&mut self, old: TerminalId, new: TerminalId) {
        let trees = std::iter::once(&mut self.tree).chain(self.groups.iter_mut().map(|g| &mut g.tree));
        for tree in trees {
            tree.each_pane(|_, p| {
                if p.terminal() == Some(old) {
                    *p = PaneContent::Terminal(new);
                }
            });
        }
    }

    /// `id` joins the group showing (an empty pane picked it): it leaves
    /// any parked group.
    pub fn leave_groups(&mut self, id: TerminalId) {
        self.tidy_groups(|m| m != id);
    }

    /// Close the Claude pane at `slot` (the session is untouched: a pane is
    /// only a view of it), by the collapse rule. Returns whether `slot` held
    /// one; any other pane is left alone.
    pub fn close_claude(&mut self, slot: usize) -> bool {
        if !self.tree.contents().get(slot).is_some_and(PaneContent::is_claude) {
            return false;
        }
        self.focused_pane = self.tree.remove_pane_at(slot, self.focused_pane);
        true
    }

    /// Whether the focused pane is a Claude pane.
    pub fn focused_is_claude(&self) -> bool {
        self.tree.contents().get(self.focused_pane).is_some_and(PaneContent::is_claude)
    }

    /// Whether the Tab has a following Claude pane, showing or parked.
    pub fn has_following(&self) -> bool {
        self.tree.following_position().is_some()
            || self.groups.iter().any(|g| g.tree.following_position().is_some())
    }

    /// Pins the Claude pane at `slot` to `session_id`. False when `slot`
    /// isn't a Claude pane.
    pub fn pin_claude(&mut self, slot: usize, session_id: &str) -> bool {
        if !self.tree.contents().get(slot).is_some_and(PaneContent::is_claude) {
            return false;
        }
        self.tree.set_pane(slot, PaneContent::Claude(ClaudePane::Pinned(session_id.to_string())));
        true
    }

    /// Switches the pinned Claude pane at `slot` back to following. Refused
    /// (false) when the Tab already has a following pane, showing or parked,
    /// or `slot` isn't a pinned Claude pane: a Tab has at most one.
    pub fn follow_claude(&mut self, slot: usize) -> bool {
        let pinned = matches!(
            self.tree.contents().get(slot),
            Some(PaneContent::Claude(ClaudePane::Pinned(_)))
        );
        if !pinned || self.has_following() {
            return false;
        }
        self.tree.set_pane(slot, PaneContent::Claude(ClaudePane::Following));
        true
    }

    /// Opens a Claude pane pinned to `session_id`, split off the focused pane
    /// as Split does; or focuses the pane already pinned to it (showing).
    /// `None` at four panes with none pinned to it.
    pub fn open_pinned_claude(&mut self, session_id: &str, body: (f32, f32), dock: Dock) -> Option<ShowClaude> {
        let existing = self.tree.claude_panes().into_iter().find(|(_, c)| matches!(c, ClaudePane::Pinned(id) if id == session_id));
        if let Some((at, _)) = existing {
            self.focused_pane = at;
            return Some(ShowClaude::Focused(at));
        }
        let at = self.split(body, dock)?;
        self.tree.set_pane(at, PaneContent::Claude(ClaudePane::Pinned(session_id.to_string())));
        Some(ShowClaude::Opened(at))
    }

    /// "Show Claude pane": focus the Tab's following Claude pane (bringing
    /// its split back when it is parked), else split the focused pane the way
    /// `split` does and put a following Claude pane in the new Pane. Four
    /// panes with none following is `FourPanes` and changes nothing.
    pub fn show_claude(&mut self, body: (f32, f32), dock: Dock) -> ShowClaude {
        if let Some(at) = self.tree.following_position() {
            self.focused_pane = at;
            return ShowClaude::Focused(at);
        }
        if let Some(from) = self.groups.iter().position(|g| g.tree.following_position().is_some()) {
            self.park_shown();
            // `park_shown` pushed at the end, so `from` is still its index.
            let g = self.groups.remove(from);
            let at = g.tree.following_position().unwrap_or(0);
            self.tree = g.tree;
            self.focused_pane = at;
            return ShowClaude::Restored(at);
        }
        let Some(at) = self.split(body, dock) else { return ShowClaude::FourPanes };
        self.tree.set_pane(at, PaneContent::Claude(ClaudePane::Following));
        ShowClaude::Opened(at)
    }

    /// Move focus to the next (`1`) or previous (`-1`) pane in tree order,
    /// wrapping. This is what Cmd+Shift+] and Cmd+Shift+[ call. Empty panes
    /// are skipped.
    pub fn cycle_focus(&mut self, delta: i32) {
        if let Some(to) = self.tree.cycle_focus(self.focused_pane, delta >= 0) {
            self.focused_pane = to;
        }
    }

    /// Focus the pane at `slot` (clamped into the tree).
    pub fn focus(&mut self, slot: usize) {
        self.focused_pane = slot.min(self.pane_count() - 1);
    }

    /// Put `id` in the pane at `slot`. A Terminal fills one pane per Tab, so
    /// it leaves any pane it was in, which is left empty.
    pub fn assign(&mut self, slot: usize, id: TerminalId) {
        self.tree.each_pane(|at, p| {
            if at == slot {
                *p = PaneContent::Terminal(id);
            } else if p.terminal() == Some(id) {
                *p = PaneContent::Empty;
            }
        });
    }

    /// Where "New Terminal" puts its shell: the first empty pane, else the
    /// focused one.
    pub fn slot_for_new(&self) -> usize {
        self.tree.slot_for_new(self.focused_pane)
    }

    /// Show `id` in the first empty Pane, else the focused one, and focus that
    /// Pane. The Terminal it displaces is in no Pane afterwards.
    pub fn place_new(&mut self, id: TerminalId) -> super::pane_tree::Placement {
        let placed = self.tree.place_new(id, self.focused_pane);
        self.focused_pane = placed.pane;
        placed
    }

    /// Whether every pane holds something (a new Terminal would displace one).
    pub fn is_full(&self) -> bool {
        self.tree.contents().iter().all(|c| !c.is_empty())
    }

    /// The panes after the team's Terminals changed: a Pane whose Terminal
    /// the team no longer owns (closed, or moved to another Tab) or that
    /// appears twice is removed by the collapse rule, so its siblings grow.
    /// A panel with every pane empty shows the team's first Terminal in the
    /// first pane.
    pub fn reconcile(&mut self, owned_by_team: &[TerminalId]) {
        let mut seen: Vec<TerminalId> = Vec::new();
        let mut at = 0;
        while at < self.tree.pane_count() {
            match self.tree.contents()[at].terminal() {
                Some(id) if !owned_by_team.contains(&id) || seen.contains(&id) => {
                    self.focused_pane = self.tree.remove_pane_at(at, self.focused_pane);
                }
                Some(id) => {
                    seen.push(id);
                    at += 1;
                }
                None => at += 1,
            }
        }
        if seen.is_empty() {
            if let Some(first) = owned_by_team.first() {
                self.assign(0, *first);
            }
        }
    }

    /// The team's Terminals no pane shows: what an empty pane offers.
    pub fn unshown(&self, owned_by_team: &[TerminalId]) -> Vec<TerminalId> {
        let shown = self.tree.panes();
        owned_by_team.iter().copied().filter(|id| !shown.contains(&Some(*id))).collect()
    }

    /// Remove the pane showing `id` (closed, or moved to another Tab) by the
    /// collapse rule. Focus stays on the same Terminal when it survives.
    pub fn remove_terminal(&mut self, id: TerminalId) {
        if let Some(focus) = self.tree.remove_terminal(id, self.focused_pane) {
            self.focused_pane = focus;
        }
    }

    /// Split the focused pane along its longer side, given the panel body's
    /// pixels. The new pane is empty and takes focus. `None` at four panes.
    pub fn split(&mut self, body: (f32, f32), dock: Dock) -> Option<usize> {
        let size = self.pane_size(body, dock, self.focused_pane);
        let along_horizontal = screen_axis(SplitAxis::Along, dock) == ScreenAxis::Horizontal;
        let at = self.tree.split_focused(self.focused_pane, size, along_horizontal)?;
        self.focused_pane = at;
        Some(at)
    }

    /// Size in pixels of the pane at `slot` in a body of `body` on `dock`;
    /// (0, 0) past the last pane.
    pub fn pane_size(&self, body: (f32, f32), dock: Dock, slot: usize) -> (f32, f32) {
        self.tree
            .layout(body, dock)
            .panes
            .iter()
            .find(|p| p.index == slot)
            .map_or((0.0, 0.0), |p| (p.rect.w, p.rect.h))
    }
}

/// Narrowest a right-docked panel gets.
pub const MIN_WIDTH: f32 = 320.0;
/// Width of the grab handle on a right-docked panel's left edge.
/// It doubles as the gap between the page's panel and this one.
pub const HANDLE_WIDTH: f32 = crate::window_arrangement::SASH_WIDTH;

/// Approximate height of the status bar under the panel. Only clicks within a
/// few pixels of the panel's bottom edge depend on it being exact.
pub const STATUS_HEIGHT: f32 = 28.0;

/// The size to keep for a requested `size`: finite and at least `min`. Never
/// clamped to the window; `arrange` does that when it draws.
fn sane(size: f32, min: f32, fallback: f32) -> f32 {
    if size.is_finite() {
        size.max(min)
    } else {
        fallback
    }
}

/// Bottom height requested while dragging the panel's strip: it grows as the
/// pointer moves up (`y` shrinks). The size asked for, only kept sane (finite,
/// at least `MIN_HEIGHT`); the window's limits apply when drawing.
pub fn drag_height(start_height: f32, start_y: f32, y: f32) -> f32 {
    sane(start_height + (start_y - y), MIN_HEIGHT, start_height)
}

/// Side width requested while dragging the panel's sash, which sits on the
/// page-facing edge: the panel grows as the pointer moves toward the page
/// (`x` shrinks for a right-docked panel, grows for a left-docked one). The
/// size asked for, only kept sane (finite, at least `MIN_WIDTH`); the window's
/// limits apply when drawing.
pub fn drag_width(dock: ArrangedDock, start_width: f32, start_x: f32, x: f32) -> f32 {
    let moved = if dock == ArrangedDock::Left { x - start_x } else { start_x - x };
    sane(start_width + moved, MIN_WIDTH, start_width)
}

/// Whether a left press at window point (`x`, `y`) lands outside the panel,
/// so keyboard focus belongs to the app. A press inside it is the pane's or
/// strip's own business.
pub fn press_leaves_panel(a: &Arrangement, x: f32, y: f32) -> bool {
    !a.panel.is_some_and(|p| p.contains(x, y))
}

/// Pixels available to the whole panel body (every pane): the arrangement's
/// panel body rect.
pub fn pane_pixels(a: &Arrangement) -> (f32, f32) {
    a.panel_body.map_or((0.0, 0.0), |b| (b.w, b.h))
}

/// Pixels available to the first pane of a fixture `shape` docked at the
/// bottom, even weights.
#[cfg(test)]
fn pane_size(window_w: f32, sidebar_w: f32, window_h: f32, requested: Option<f32>, shape: &str) -> (f32, f32) {
    use crate::window_arrangement::{arrange, Inputs, SidebarSide};
    let body = pane_pixels(&arrange(&Inputs {
        window: (window_w, window_h),
        sidebar_side: SidebarSide::Left,
        sidebar_width: sidebar_w,
        sidebar_collapsed: sidebar_w == 0.0,
        dock: ArrangedDock::Bottom,
        panel_shown: true,
        side_width: None,
        bottom_height: requested,
        properties_column: false,
    }));
    let tree = super::pane_tree::fixtures::shape(shape, [None; MAX_PANES], [1.0; 2], [1.0; 2]);
    PanelState { tree, ..PanelState::default() }.pane_size(body, Dock::Bottom, 0)
}

/// Inset of a Terminal inside its pane's rounded panel, so text clears the
/// corners.
pub const PANE_PADDING: f32 = 6.0;

/// The pixels a Terminal draws in, for a pane of `(w, h)`.
pub fn pane_content((w, h): (f32, f32)) -> (f32, f32) {
    ((w - 2.0 * PANE_PADDING).max(0.0), (h - 2.0 * PANE_PADDING).max(0.0))
}

/// A pane smaller than this many columns by rows says "too small".
pub const MIN_COLS: u16 = 20;
pub const MIN_ROWS: u16 = 4;

/// Whether a pane of `cols` x `rows` cells is too small to use. Its PTY then
/// keeps its last size, so the shell doesn't reflow into something unusable.
pub fn too_small(cols: u16, rows: u16) -> bool {
    cols < MIN_COLS || rows < MIN_ROWS
}

/// The size a new shell starts at: the pane's, or the smallest usable one.
pub fn spawn_grid((cols, rows): (u16, u16)) -> (u16, u16) {
    (cols.max(MIN_COLS), rows.max(MIN_ROWS))
}

/// Whole cells that fit, never below 1x1.
pub fn grid_for(width: f32, height: f32, cell_w: f32, cell_h: f32) -> (u16, u16) {
    let cols = (width / cell_w).floor().clamp(1.0, u16::MAX as f32) as u16;
    let rows = (height / cell_h).floor().clamp(1.0, u16::MAX as f32) as u16;
    (cols, rows)
}

/// Whether the keyboard belongs to the Terminal. A modal takes it while open;
/// focus itself is kept, so closing the modal hands the keyboard back.
pub fn keys_go_to_terminal(focused: bool, panel_visible: bool, modal_open: bool) -> bool {
    focused && panel_visible && !modal_open
}

/// Whether a click on a team's sidebar row shows its panel: it does when the
/// team has an open Terminal, and otherwise leaves the panel as it was.
pub fn visible_after_click(open_terminals: usize, visible: bool) -> bool {
    visible || open_terminals > 0
}

/// What a pane says over its last screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneNotice {
    /// The shell exited: Restart or Close.
    Exited,
    /// The Terminal's owner thread panicked: Close only.
    Dead,
}

/// The notice for the Terminal a pane shows, from its latest frame.
pub fn pane_notice(exited: bool, dead: bool) -> Option<PaneNotice> {
    if dead {
        Some(PaneNotice::Dead)
    } else {
        exited.then_some(PaneNotice::Exited)
    }
}

/// What a quit request does about Terminals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitPlan {
    /// A Terminal is busy: ask first.
    Ask,
    /// Close every Terminal, then exit.
    Shutdown,
    /// A shutdown is already under way.
    Ignore,
}

pub fn quit_plan(any_busy: bool, confirmed: bool, shutting_down: bool) -> QuitPlan {
    if shutting_down {
        QuitPlan::Ignore
    } else if any_busy && !confirmed {
        QuitPlan::Ask
    } else {
        QuitPlan::Shutdown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    /// Nothing to do (a cross-team page).
    Ignore,
    /// Show the panel and focus it, starting a first Terminal if the team has none.
    Show { create: bool },
    SetFocus(bool),
}

/// Cmd+J.
pub fn toggle(on_team: bool, panel_visible: bool, has_terminal: bool, focused: bool) -> Toggle {
    if !on_team {
        Toggle::Ignore
    } else if !panel_visible || !has_terminal {
        Toggle::Show { create: !has_terminal }
    } else {
        Toggle::SetFocus(!focused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_arrangement::{arrange, Inputs, SidebarSide};

    /// A window with the sidebar `sidebar_w` wide (collapsed at 0) and the panel showing.
    fn window(w: f32, h: f32, sidebar_w: f32, dock: ArrangedDock) -> Inputs {
        Inputs {
            window: (w, h),
            sidebar_side: SidebarSide::Left,
            sidebar_width: sidebar_w,
            sidebar_collapsed: sidebar_w == 0.0,
            dock,
            panel_shown: true,
            side_width: None,
            bottom_height: None,
            properties_column: false,
        }
    }

    #[test]
    fn dragging_up_asks_for_a_taller_panel_kept_as_asked() {
        assert_eq!(drag_height(300.0, 600.0, 500.0), 400.0);
        assert_eq!(drag_height(300.0, 600.0, 650.0), 250.0);
        assert_eq!(drag_height(300.0, 600.0, 900.0), MIN_HEIGHT);
        // Past what the window could ever show: still what was asked for.
        assert_eq!(drag_height(300.0, 600.0, 0.0), 900.0);
        assert_eq!(drag_height(300.0, 600.0, f32::NAN), 300.0);
    }

    #[test]
    fn a_requested_size_past_the_limit_is_drawn_clamped_and_grows_back_with_the_window() {
        let mut small = window(1100.0, 500.0, SIDEBAR_WIDTH, ArrangedDock::Bottom);
        small.bottom_height = Some(drag_height(166.0, 300.0, 0.0));
        let drawn = |i: &Inputs| arrange(i).panel.unwrap().h;
        assert_eq!(small.bottom_height, Some(466.0));
        assert!(drawn(&small) < 466.0, "limited while the window is small");
        let tall = Inputs { window: (1100.0, 900.0), ..small };
        assert_eq!(drawn(&tall), 466.0, "back to what was asked for");
        let mut narrow = window(800.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Right);
        narrow.side_width = Some(drag_width(ArrangedDock::Right, 450.0, 770.0, 0.0));
        let wide = Inputs { window: (2000.0, 900.0), ..narrow };
        assert!(arrange(&narrow).panel.unwrap().w < 1220.0);
        assert_eq!(arrange(&wide).panel.unwrap().w, 1220.0);
    }

    #[test]
    fn a_press_outside_the_panel_moves_focus_to_the_app() {
        // 1100x900 window: panel is 300 high, above a 28 high status bar.
        let a = arrange(&window(1100.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Bottom));
        let outside = |x, y| press_leaves_panel(&a, x, y);
        assert!(!outside(600.0, 700.0), "on the pane");
        assert!(!outside(600.0, 575.0), "on the strip");
        assert!(outside(600.0, 300.0), "on the board");
        assert!(outside(100.0, 700.0), "on the sidebar");
        let collapsed = arrange(&window(1100.0, 900.0, 0.0, ArrangedDock::Bottom));
        assert!(!press_leaves_panel(&collapsed, 100.0, 700.0), "sidebar collapsed");
        assert!(outside(600.0, 895.0), "on the status bar");
        // A dragged height moves the top edge.
        let mut tall = window(1100.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Bottom);
        tall.bottom_height = Some(500.0);
        assert!(!press_leaves_panel(&arrange(&tall), 600.0, 400.0));
        // A hidden panel is never pressed.
        tall.panel_shown = false;
        assert!(press_leaves_panel(&arrange(&tall), 600.0, 700.0));
    }

    #[test]
    fn dragging_left_widens_the_right_panel() {
        let right = ArrangedDock::Right;
        assert_eq!(drag_width(right, 450.0, 770.0, 670.0), 550.0);
        assert_eq!(drag_width(right, 450.0, 770.0, 1200.0), MIN_WIDTH);
        assert_eq!(drag_width(right, 450.0, 770.0, 0.0), 1220.0, "kept as asked");
    }

    #[test]
    fn a_press_outside_the_right_panel_moves_focus_to_the_app() {
        // 1220x900, 450 wide: the panel's own rect says where it is, no measuring.
        let mut i = window(1220.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Right);
        i.side_width = Some(450.0);
        let a = arrange(&i);
        let outside = |x, y| press_leaves_panel(&a, x, y);
        assert!(!outside(1000.0, 400.0), "on a pane");
        assert!(outside(400.0, 400.0), "on the page");
        assert!(outside(1000.0, 895.0), "on the status bar");
        assert!(outside(1000.0, 30.0), "on the tab bar");
    }

    #[test]
    fn dragging_right_widens_the_left_panel() {
        let left = ArrangedDock::Left;
        assert_eq!(drag_width(left, 450.0, 670.0, 770.0), 550.0);
        assert_eq!(drag_width(left, 450.0, 770.0, 0.0), MIN_WIDTH);
        assert_eq!(drag_width(left, 450.0, 770.0, 1200.0), 880.0);
    }

    #[test]
    fn a_left_panel_sits_right_of_the_sidebar_and_leaves_the_same_body() {
        let mut i = window(1220.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Left);
        i.side_width = Some(450.0);
        let a = arrange(&i);
        assert_eq!(a.panel.unwrap().x, SIDEBAR_WIDTH);
        assert_eq!(a.panel_sash.unwrap().right(), a.panel.unwrap().right());
        assert_eq!(a.page.x, SIDEBAR_WIDTH + 450.0);
        assert_eq!(pane_pixels(&a), (450.0 - HANDLE_WIDTH, 900.0 - 36.0 - STATUS_HEIGHT - STRIP_HEIGHT));
        // A press in the panel stays its own; one on the page leaves it.
        assert!(!press_leaves_panel(&a, SIDEBAR_WIDTH + 10.0, 300.0));
        assert!(press_leaves_panel(&a, SIDEBAR_WIDTH + 460.0, 300.0));
    }

    #[test]
    fn a_right_panel_on_a_narrow_window_never_squeezes_the_page_below_200() {
        let mut i = window(800.0, 600.0, SIDEBAR_WIDTH, ArrangedDock::Right);
        i.side_width = Some(700.0);
        let a = arrange(&i);
        assert_eq!(a.page.w, MAIN_MIN);
        assert_eq!(a.panel.unwrap().w, 380.0);
    }

    #[test]
    fn the_grid_counts_whole_cells_and_never_hits_zero() {
        assert_eq!(grid_for(800.0, 240.0, 8.0, 17.0), (100, 14));
        assert_eq!(grid_for(7.0, 3.0, 8.0, 17.0), (1, 1));
    }

    #[test]
    fn the_pane_leaves_the_sidebar_gutters_and_strip_out() {
        let body = |i: Inputs| pane_pixels(&arrange(&i));
        assert_eq!(body(window(1100.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Bottom)), (872.0, 272.0));
        assert_eq!(body(window(1100.0, 900.0, 0.0, ArrangedDock::Bottom)), (1084.0, 272.0));
        // Docked right: the sash leads the panel; the strip tops it.
        let mut right = window(1220.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Right);
        right.side_width = Some(450.0);
        assert_eq!(body(right), (450.0 - HANDLE_WIDTH, 900.0 - 36.0 - STATUS_HEIGHT - STRIP_HEIGHT));
        right.panel_shown = false;
        assert_eq!(body(right), (0.0, 0.0));
    }

    #[test]
    fn a_right_sidebar_leaves_the_same_body_as_a_left_one() {
        let body = |side, dock, collapsed_w: f32| {
            let mut i = window(1220.0, 900.0, collapsed_w, dock);
            i.sidebar_side = side;
            i.side_width = Some(450.0);
            pane_pixels(&arrange(&i))
        };
        for dock in [ArrangedDock::Bottom, ArrangedDock::Left, ArrangedDock::Right] {
            for w in [SIDEBAR_WIDTH, 0.0] {
                assert_eq!(body(SidebarSide::Left, dock, w), body(SidebarSide::Right, dock, w), "{dock:?} {w}");
            }
        }
    }

    fn ids() -> (TerminalId, TerminalId, TerminalId) {
        (TerminalId(1), TerminalId(2), TerminalId(3))
    }

    /// A state showing `panes` in a fixture `shape` tree.
    fn state(shape: &str, panes: Panes) -> PanelState {
        let tree = crate::terminal::pane_tree::fixtures::shape(shape, panes, [1.0; 2], [1.0; 2]);
        PanelState { tree, ..PanelState::default() }
    }

    #[test]
    fn picking_a_terminal_shown_in_another_pane_moves_it() {
        let (a, b, _) = ids();
        let mut p = state("columns", [Some(a), Some(b), None, None]);
        p.assign(1, a);
        assert_eq!(p.slots(), [None, Some(a), None, None]);
    }

    #[test]
    fn picking_into_a_filled_pane_replaces_it_without_losing_the_terminal() {
        let (a, b, c) = ids();
        let mut p = state("columns", [Some(a), Some(b), None, None]);
        p.assign(0, c);
        assert_eq!(p.slots(), [Some(c), Some(b), None, None]);
        assert_eq!(p.unshown(&[a, b, c]), vec![a]);
    }

    #[test]
    fn a_pane_keeps_only_terminals_the_team_owns_and_none_twice() {
        let (a, b, c) = ids();
        // A Terminal the team no longer owns loses its Pane: siblings grow.
        let mut p = state("columns", [Some(c), Some(b), None, None]);
        p.focused_pane = 1;
        p.reconcile(&[a, b]);
        assert_eq!((p.slots(), p.pane_count(), p.focused_pane), ([Some(b), None, None, None], 1, 0));
        let mut twice = state("columns", [Some(a), Some(a), None, None]);
        twice.reconcile(&[a]);
        assert_eq!(twice.slots(), [Some(a), None, None, None]);
        assert_eq!(twice.pane_count(), 1);
        // A genuinely empty Pane stays.
        let mut empty = state("columns", [Some(a), None, None, None]);
        empty.reconcile(&[a]);
        assert_eq!(empty.pane_count(), 2);
    }

    #[test]
    fn an_empty_panel_shows_the_teams_first_terminal_in_the_first_pane() {
        let (a, b, _) = ids();
        let mut p = state("columns", [None; MAX_PANES]);
        p.reconcile(&[a, b]);
        assert_eq!(p.slots(), [Some(a), None, None, None]);
        // An empty pane 0 stays: pane 1 is still filled.
        let mut p = state("columns", [None, Some(a), None, None]);
        p.reconcile(&[a, b]);
        assert_eq!(p.slots(), [None, Some(a), None, None]);
    }

    #[test]
    fn an_empty_pane_offers_the_terminals_no_pane_shows() {
        let (a, b, c) = ids();
        let p = state("columns", [Some(a), None, None, None]);
        assert_eq!(p.unshown(&[a, b, c]), vec![b, c]);
    }

    fn key_of(id: TerminalId) -> Option<String> {
        Some(format!("key{}", id.0))
    }

    fn id_of(key: &str) -> Option<TerminalId> {
        key.strip_prefix("key")?.parse().ok().map(TerminalId)
    }

    fn load(stored: &StoredPanel) -> PanelState {
        PanelState::from_stored(stored, id_of)
    }

    #[test]
    fn panel_state_round_trips_through_keys_as_a_tree() {
        let mut p = state("grid", [Some(TerminalId(7)), Some(TerminalId(2)), Some(TerminalId(3)), None]);
        p.visible = true;
        p.height = Some(333.0);
        p.focused_pane = 2;
        let stored = p.to_stored(key_of);
        assert!(stored.tree.is_some());
        assert_eq!(load(&stored), p);
    }

    #[test]
    fn a_row_with_no_tree_loads_as_one_empty_pane_keeping_visible_and_height() {
        let old = StoredPanel { visible: true, height: Some(280.0), focused_pane: 3, ..StoredPanel::default() };
        let p = load(&old);
        assert_eq!((p.pane_count(), p.focused_pane, p.slots()), (1, 0, [None; MAX_PANES]));
        assert_eq!((p.visible, p.height), (true, Some(280.0)));
        assert!(p.groups.is_empty());
    }

    #[test]
    fn damaged_tree_json_loads_repaired() {
        for bad in ["not json", "{\"split\":\"along\"}", ""] {
            let stored = StoredPanel { tree: Some(bad.into()), focused_pane: 9, ..StoredPanel::default() };
            let p = load(&stored);
            assert_eq!((p.pane_count(), p.focused_pane), (1, 0), "{bad}");
        }
    }

    #[test]
    fn a_pane_whose_terminal_is_gone_goes_by_the_collapse_rule() {
        let mut stored = state("columns", [Some(TerminalId(1)), Some(TerminalId(2)), None, None]).to_stored(key_of);
        stored.tree = stored.tree.map(|t| t.replace("key2", "closed-long-ago"));
        let back = load(&stored);
        assert_eq!(back.slots(), [Some(TerminalId(1)), None, None, None]);
        assert_eq!(back.pane_count(), 1);
    }

    #[test]
    fn a_terminal_stored_in_two_panes_fills_only_the_first() {
        let tree = r#"{"split":"along","children":[{"weight":1,"node":{"pane":"key5"}},{"weight":1,"node":{"pane":"key5"}}]}"#;
        let back = load(&StoredPanel { tree: Some(tree.into()), ..StoredPanel::default() });
        assert_eq!(back.slots(), [Some(TerminalId(5)), None, None, None]);
    }

    #[test]
    fn a_click_shows_the_panel_only_for_a_team_with_open_terminals() {
        assert!(visible_after_click(2, false), "hidden panel is shown");
        assert!(visible_after_click(1, true));
        assert!(!visible_after_click(0, false), "nothing open: unchanged");
        assert!(visible_after_click(0, true), "and never hidden");
    }

    #[test]
    fn panes_cycle_both_ways_and_wrap() {
        let (a, b, _) = ids();
        let mut p = state("columns", [Some(a), Some(b), None, None]);
        p.cycle_focus(1);
        assert_eq!(p.focused_pane, 1);
        p.cycle_focus(1);
        assert_eq!(p.focused_pane, 0);
        p.cycle_focus(-1);
        assert_eq!(p.focused_pane, 1);
    }

    #[test]
    fn cycling_with_one_pane_stays_put() {
        let mut p = state("single", [Some(TerminalId(1)), None, None, None]);
        p.cycle_focus(1);
        p.cycle_focus(-1);
        assert_eq!(p.focused_pane, 0);
    }

    #[test]
    fn cycling_skips_empty_panes_and_stays_when_none_other_has_a_terminal() {
        let a = Some(TerminalId(1));
        let b = Some(TerminalId(2));
        let mut p = state("grid", [a, None, None, b]);
        p.cycle_focus(1);
        assert_eq!(p.focused_pane, 3);
        p.cycle_focus(1);
        assert_eq!(p.focused_pane, 0);
        p.cycle_focus(-1);
        assert_eq!(p.focused_pane, 3);
        let mut lone = state("grid", [None, a, None, None]);
        lone.focused_pane = 1;
        lone.cycle_focus(1);
        assert_eq!(lone.focused_pane, 1);
        let mut none = state("columns", [None; MAX_PANES]);
        none.cycle_focus(1);
        assert_eq!(none.focused_pane, 0);
    }

    #[test]
    fn two_columns_split_the_width_and_leave_a_gap() {
        assert_eq!(pane_size(1100.0, SIDEBAR_WIDTH, 900.0, None, "single"), (872.0, 272.0));
        assert_eq!(pane_size(1100.0, SIDEBAR_WIDTH, 900.0, None, "columns"), (432.0, 272.0));
    }

    #[test]
    fn a_grid_shares_its_column_split_across_both_rows() {
        let tree = crate::terminal::pane_tree::fixtures::shape("grid", [None; MAX_PANES], [3.0, 1.0], [1.0, 1.0]);
        let p = PanelState { tree, ..PanelState::default() };
        let sizes: Vec<_> = (0..4).map(|i| p.pane_size((808.0, 408.0), Dock::Bottom, i)).collect();
        assert_eq!(sizes, [(600.0, 200.0), (200.0, 200.0), (600.0, 200.0), (200.0, 200.0)]);
    }

    #[test]
    fn docked_at_a_side_a_grid_is_a_sideways_two_by_two() {
        let p = state("grid", [None; MAX_PANES]);
        // Along runs top to bottom on a side Dock: two columns of two stacked.
        for dock in [Dock::Left, Dock::Right] {
            let sizes: Vec<_> = (0..4).map(|i| p.pane_size((508.0, 408.0), dock, i)).collect();
            assert_eq!(sizes, [(250.0, 200.0); 4]);
        }
        let l = p.tree.layout((508.0, 408.0), Dock::Right);
        assert!(l.panes[0].rect.y < l.panes[1].rect.y, "pane 1 is below pane 0, not beside it");
    }

    #[test]
    fn an_unknown_dock_is_bottom() {
        assert_eq!(Dock::from_name("right"), Dock::Right);
        assert_eq!(Dock::from_name("left"), Dock::Left);
        assert_eq!(Dock::from_name("top"), Dock::Bottom);
        assert_eq!(Dock::from_name(Dock::Left.name()), Dock::Left);
        assert_eq!(Dock::from_name(Dock::Bottom.name()), Dock::Bottom);
        assert_eq!(Dock::from_name(Dock::Right.name()), Dock::Right);
    }

    #[test]
    fn a_new_terminal_takes_an_empty_pane_before_replacing_the_focused_one() {
        let (a, b, _) = ids();
        assert_eq!(state("columns", [Some(a), None, None, None]).slot_for_new(), 1);
        let mut full = state("columns", [Some(a), Some(b), None, None]);
        full.focused_pane = 1;
        assert_eq!(full.slot_for_new(), 1);
        assert!(full.is_full());
        assert_eq!(state("columns", [None, Some(b), None, None]).slot_for_new(), 0);
    }

    #[test]
    fn a_pick_in_a_four_pane_layout_moves_between_any_two_panes() {
        let (a, b, _) = ids();
        let mut p = state("grid", [Some(a), None, None, Some(b)]);
        p.assign(2, b);
        assert_eq!(p.slots(), [Some(a), None, Some(b), None]);
    }

    fn split(a: TerminalId, b: TerminalId) -> PanelState {
        state("columns", [Some(a), Some(b), None, None])
    }

    #[test]
    fn choosing_a_lone_terminal_shows_it_alone_and_the_split_comes_back() {
        let (a, b, c) = ids();
        let mut p = split(a, b);
        p.focused_pane = 1;
        p.show(c);
        assert_eq!((p.pane_count(), p.slots()), (1, [Some(c), None, None, None]));
        // Either member brings the whole split back, focused on that member.
        p.show(a);
        assert_eq!((p.slots(), p.focused_pane), ([Some(a), Some(b), None, None], 0));
        assert!(p.groups.is_empty(), "c was alone, so nothing is parked for it");
        p.show(c);
        p.show(b);
        assert_eq!((p.slots(), p.focused_pane), ([Some(a), Some(b), None, None], 1));
    }

    #[test]
    fn choosing_a_terminal_already_showing_only_moves_focus() {
        let (a, b, _) = ids();
        let mut p = split(a, b);
        p.show(b);
        assert_eq!((p.slots(), p.focused_pane), ([Some(a), Some(b), None, None], 1));
        assert!(p.groups.is_empty());
    }

    #[test]
    fn a_parked_split_that_loses_a_member_breaks_up_and_survives_storage() {
        let (a, b, c) = ids();
        let mut p = split(a, b);
        p.show(c);
        let key = |id: TerminalId| Some(id.0.to_string());
        let id_of = |k: &str| k.parse().ok().map(TerminalId);
        assert_eq!(PanelState::from_stored(&p.to_stored(key), id_of), p);
        p.tidy_groups(|id| id != b);
        assert!(p.groups.is_empty(), "a is alone now");
        p.show(a);
        assert_eq!((p.pane_count(), p.slots()), (1, [Some(a), None, None, None]));
    }

    /// An L: `a` on one side (weight 3), `b` over `c` on the other (weight 1).
    fn l_tree(a: TerminalId, b: TerminalId, c: TerminalId) -> PaneTree {
        use super::super::pane_tree::Child;
        let pane = |id| Child { weight: 1.0, node: PaneNode::filled(id) };
        PaneTree {
            root: PaneNode::Split {
                axis: SplitAxis::Along,
                children: vec![
                    Child { weight: 3.0, node: PaneNode::filled(a) },
                    Child {
                        weight: 1.0,
                        node: PaneNode::Split { axis: SplitAxis::Across, children: vec![pane(b), pane(c)] },
                    },
                ],
            },
        }
    }

    #[test]
    fn a_parked_l_comes_back_with_its_weights_and_focus() {
        let (a, b, c) = ids();
        let (d, e) = (TerminalId(4), TerminalId(5));
        let mut p = PanelState { tree: l_tree(a, b, c), focused_pane: 2, ..PanelState::default() };
        let before = p.tree.clone();
        p.show(d); // parks the L
        p.tree = split(d, e).tree;
        p.focused_pane = 1;
        p.show(a); // parks d|e, brings the L back focused on a
        assert_eq!(p.tree, before, "same arrangement and weights");
        assert_eq!(p.focused_pane, 0);
        p.show(c);
        assert_eq!(p.focused_pane, 2);
        assert_eq!(p.groups.len(), 1);
    }

    const BODY: (f32, f32) = (800.0, 200.0);

    #[test]
    fn show_claude_splits_the_focused_pane_and_focuses_the_new_following_pane() {
        let (a, _, _) = ids();
        let mut p = state("single", [Some(a), None, None, None]);
        assert_eq!(p.show_claude(BODY, Dock::Bottom), ShowClaude::Opened(1));
        assert_eq!(
            p.tree.contents(),
            vec![PaneContent::Terminal(a), PaneContent::Claude(ClaudePane::Following)]
        );
        assert_eq!(p.focused_pane, 1);
    }

    #[test]
    fn show_claude_again_focuses_the_existing_pane_without_a_duplicate() {
        let (a, _, _) = ids();
        let mut p = state("single", [Some(a), None, None, None]);
        p.show_claude(BODY, Dock::Bottom);
        p.focus(0);
        assert_eq!(p.show_claude(BODY, Dock::Bottom), ShowClaude::Focused(1));
        assert_eq!((p.pane_count(), p.focused_pane), (2, 1));
    }

    #[test]
    fn show_claude_at_four_panes_changes_nothing_unless_one_follows() {
        let (a, b, c) = ids();
        let mut p = state("grid", [Some(a), Some(b), Some(c), Some(TerminalId(4))]);
        let before = p.clone();
        assert_eq!(p.show_claude(BODY, Dock::Bottom), ShowClaude::FourPanes);
        assert_eq!(p, before);
        p.tree.set_pane(3, PaneContent::Claude(ClaudePane::Following));
        p.focus(0);
        assert_eq!(p.show_claude(BODY, Dock::Bottom), ShowClaude::Focused(3));
    }

    #[test]
    fn show_claude_brings_back_a_parked_split_that_holds_the_following_pane() {
        let (a, b, c) = ids();
        let mut p = state("single", [Some(a), None, None, None]);
        p.show_claude(BODY, Dock::Bottom);
        p.show(b);
        assert_eq!(p.slots(), [Some(b), None, None, None]);
        assert_eq!(p.groups.len(), 1, "a with its Claude pane is parked");
        assert!(p.has_following());
        assert_eq!(p.show_claude(BODY, Dock::Bottom), ShowClaude::Restored(1));
        assert_eq!(p.tree.following_position(), Some(1));
        assert_eq!(p.slots(), [Some(a), None, None, None]);
        assert!(p.groups.is_empty(), "b is alone, so nothing is parked for it");
        let _ = c;
    }

    #[test]
    fn claude_panes_survive_storing_and_loading_in_the_tree_and_in_parked_groups() {
        let (a, b, c) = ids();
        let key = |id: TerminalId| Some(format!("key{}", id.0));
        let id_of = |k: &str| k.strip_prefix("key")?.parse().ok().map(TerminalId);
        let mut p = state("columns", [Some(a), Some(b), None, None]);
        p.tree.set_pane(1, PaneContent::Claude(ClaudePane::Pinned("sess".into())));
        p.show_claude(BODY, Dock::Bottom);
        p.show(c);
        // a's split (with the pinned pane) is parked; c shows alone.
        p.tree.set_pane(0, PaneContent::Terminal(c));
        let back = PanelState::from_stored(&p.to_stored(key), id_of);
        assert_eq!(back.tree, p.tree);
        assert_eq!(back.groups, p.groups);
        assert_eq!(back.groups.len(), 1);
        assert_eq!(
            back.groups[0].tree.claude_panes().len() + back.tree.claude_panes().len(),
            p.groups[0].tree.claude_panes().len() + p.tree.claude_panes().len()
        );
    }

    #[test]
    fn a_stored_panel_of_only_a_claude_pane_loads_with_its_pane() {
        let id_of = |_: &str| None;
        let showing = PanelState { tree: PaneTree { root: PaneNode::claude(ClaudePane::Following) }, ..PanelState::default() };
        let back = PanelState::from_stored(&showing.to_stored(|_| None), id_of);
        assert_eq!(back.tree.following_position(), Some(0));
    }

    #[test]
    fn a_claude_pane_parks_and_restores_with_its_split() {
        let (a, b, _) = ids();
        let mut p = state("single", [Some(a), None, None, None]);
        p.show_claude(BODY, Dock::Bottom);
        let split = p.tree.clone();
        p.show(b);
        assert_eq!(p.tree.pane_count(), 1);
        p.show(a);
        assert_eq!(p.tree, split, "the same split, Claude pane in the same place");
        assert_eq!(p.focused_pane, 0, "focus is on a's Pane");
    }

    #[test]
    fn parking_and_restoring_a_terminal_beside_a_claude_pane_leaves_it_in_place() {
        let (a, b, _) = ids();
        let mut p = state("columns", [Some(a), Some(b), None, None]);
        p.tree.set_pane(1, PaneContent::Claude(ClaudePane::Following));
        let before = p.tree.clone();
        let c = TerminalId(9);
        p.show(c);
        p.show(a);
        assert_eq!(p.tree, before);
        assert!(p.groups.is_empty());
    }

    #[test]
    fn a_split_of_only_claude_panes_is_not_parked() {
        let (a, _, _) = ids();
        let mut p = state("columns", [None, None, None, None]);
        p.tree.set_pane(0, PaneContent::Claude(ClaudePane::Pinned("s".into())));
        p.tree.set_pane(1, PaneContent::Claude(ClaudePane::Following));
        p.show(a);
        assert!(p.groups.is_empty(), "no Terminal could bring it back");
    }

    #[test]
    fn pinning_and_following_keep_at_most_one_following_pane() {
        let mut p = state("columns", [None, None, None, None]);
        p.tree.set_pane(0, PaneContent::Claude(ClaudePane::Following));
        p.tree.set_pane(1, PaneContent::Claude(ClaudePane::Pinned("s".into())));
        // The tab already follows in pane 0: pane 1 can't also follow.
        assert!(!p.follow_claude(1));
        assert_eq!(p.tree.contents()[1], PaneContent::Claude(ClaudePane::Pinned("s".into())));
        // Pin pane 0, and pane 1 may follow.
        assert!(p.pin_claude(0, "t"));
        assert_eq!(p.tree.contents()[0], PaneContent::Claude(ClaudePane::Pinned("t".into())));
        assert!(p.follow_claude(1));
        assert!(!p.pin_claude(5, "x"));
    }

    #[test]
    fn a_pinned_pane_opens_next_to_the_focused_pane_and_is_reused() {
        let (a, _, _) = ids();
        let mut p = state("single", [Some(a), None, None, None]);
        let body = (800.0, 600.0);
        assert_eq!(p.open_pinned_claude("s", body, Dock::Bottom), Some(ShowClaude::Opened(1)));
        assert_eq!(p.tree.contents()[1], PaneContent::Claude(ClaudePane::Pinned("s".into())));
        p.focused_pane = 0;
        assert_eq!(p.open_pinned_claude("s", body, Dock::Bottom), Some(ShowClaude::Focused(1)));
        assert_eq!(p.tree.pane_count(), 2);
    }

    #[test]
    fn tidy_keeps_claude_panes_in_a_parked_group() {
        let (a, b, c) = ids();
        let mut p = state("columns", [Some(a), Some(b), None, None]);
        p.tree.set_pane(1, PaneContent::Claude(ClaudePane::Following));
        p.show(c);
        p.tidy_groups(|_| true);
        assert_eq!(p.groups.len(), 1);
        assert_eq!(p.groups[0].tree.pane_count(), 2);
    }

    #[test]
    fn a_new_terminal_fills_an_empty_pane_before_displacing_a_claude_pane() {
        let (a, _, _) = ids();
        let mut p = state("columns", [None, None, None, None]);
        p.tree.set_pane(0, PaneContent::Claude(ClaudePane::Following));
        assert_eq!(p.slot_for_new(), 1);
        p.assign(1, a);
        assert!(p.is_full());
        assert_eq!(p.slot_for_new(), 1, "the Terminal's Pane, not the focused Claude pane's");
    }

    #[test]
    fn a_parked_group_collapses_as_members_leave_then_dissolves() {
        let (a, b, c) = ids();
        let d = TerminalId(4);
        let mut p = PanelState { tree: l_tree(a, b, c), ..PanelState::default() };
        p.show(d);
        p.tidy_groups(|id| id != b);
        assert_eq!(p.groups.len(), 1);
        assert_eq!(p.groups[0].tree.panes(), vec![Some(a), Some(c)], "b's Pane collapsed away");
        assert_eq!(p.groups[0].tree.pane_count(), 2);
        p.tidy_groups(|id| id != a);
        assert!(p.groups.is_empty(), "one member left: a chip");
        let strip = p.strip_groups(&[a, c, d]);
        assert_eq!(strip.iter().map(|g| g.members.len()).collect::<Vec<_>>(), vec![1, 1, 1]);
    }

    #[test]
    fn a_parked_group_with_no_tree_is_dropped_and_its_terminals_are_alone() {
        let (a, b, c) = ids();
        let showing = PanelState { tree: PaneTree { root: PaneNode::filled(a) }, ..PanelState::default() };
        let mut stored = showing.to_stored(key_of);
        // A group record from before the Pane tree: no "tree" key.
        let old: StoredGroup = serde_json::from_str(
            r#"{"layout":"columns","panes":["key2","key3",null,null],"focused_pane":1,"splits":[[1,1,1,1],[1,1,1,1]]}"#,
        )
        .unwrap();
        stored.groups = vec![old];
        let p = load(&stored);
        assert!(p.groups.is_empty());
        assert_eq!(p.strip_groups(&[a, b, c]).len(), 3, "each Terminal alone");
    }

    #[test]
    fn group_trees_round_trip_through_the_database_without_syncing() {
        let (a, b, c) = ids();
        let d = TerminalId(4);
        let mut p = PanelState { tree: l_tree(a, b, c), focused_pane: 1, ..PanelState::default() };
        p.show(d);
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        crate::db::panel_states::save(&conn, &[(None, p.to_stored(key_of))]).unwrap();
        let rows = crate::db::panel_states::load(&conn).unwrap();
        assert_eq!(load(&rows[0].1), p);
        let queued: i64 = conn.query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(queued, 0);
    }

    #[test]
    fn a_split_is_one_strip_entry_and_lone_terminals_are_one_each() {
        let (a, b, c) = ids();
        let d = TerminalId(4);
        // a and b alone, then c|d split and showing, focused on d.
        let mut p = split(c, d);
        p.focused_pane = 1;
        let strip = p.strip_groups(&[a, b, c, d]);
        assert_eq!(strip.len(), 3);
        assert_eq!(strip[2], StripGroup { focused: d, members: vec![c, d], showing: true });
        // Parked, it is still one entry.
        p.show(a);
        let strip = p.strip_groups(&[a, b, c, d]);
        assert_eq!(strip.iter().map(|g| g.members.clone()).collect::<Vec<_>>(), vec![vec![a], vec![b], vec![c, d]]);
        assert_eq!((strip[0].showing, strip[2].showing, strip[2].focused), (true, false, d));
    }

    #[test]
    fn a_new_group_parks_the_split_showing() {
        let (a, b, _) = ids();
        let mut p = split(a, b);
        p.show_new_group();
        assert_eq!((p.pane_count(), p.slots()), (1, [None; MAX_PANES]));
        p.show(b);
        assert_eq!(p.pane_count(), 2);
    }

    #[test]
    fn splitting_halves_the_focused_pane_along_its_longer_side_up_to_four() {
        let (a, _, _) = ids();
        let mut p = state("single", [Some(a), None, None, None]);
        // A wide body splits side by side, a tall one top and bottom.
        assert_eq!(p.split((800.0, 200.0), Dock::Bottom), Some(1));
        assert_eq!((p.pane_count(), p.focused_pane), (2, 1));
        let mut tall = state("single", [Some(a), None, None, None]);
        tall.split((200.0, 800.0), Dock::Bottom);
        let l = tall.tree.layout((200.0, 800.0), Dock::Bottom);
        assert!(l.panes[1].rect.y > l.panes[0].rect.y);
        p.split((800.0, 200.0), Dock::Bottom);
        p.split((800.0, 200.0), Dock::Bottom);
        assert_eq!(p.pane_count(), 4);
        assert_eq!(p.split((800.0, 200.0), Dock::Bottom), None, "four is the most");
        assert_eq!(p.pane_count(), 4);
    }

    #[test]
    fn closing_a_split_pane_removes_it_by_the_collapse_rule() {
        let (a, b, c) = ids();
        let mut p = state("grid", [Some(a), Some(b), Some(c), None]);
        p.focused_pane = 2;
        p.remove_terminal(b);
        assert_eq!(p.slots(), [Some(a), Some(c), None, None]);
        assert_eq!(p.focused_pane, 1, "focus stays on c");
        p.remove_terminal(a);
        p.remove_terminal(c);
        assert_eq!((p.pane_count(), p.slots()), (1, [None; MAX_PANES]));
    }

    #[test]
    fn unsplit_keeps_only_the_focused_terminal_showing() {
        let (a, b, c) = ids();
        let mut p = state("grid", [Some(a), Some(b), Some(c), None]);
        p.focused_pane = 1;
        p.unsplit();
        assert_eq!((p.pane_count(), p.slots(), p.focused_pane), (1, [Some(b), None, None, None], 0));
        assert_eq!(p.unshown(&[a, b, c]), vec![a, c], "the others stay open");
    }

    #[test]
    fn a_pane_under_20_by_4_cells_is_too_small() {
        assert!(!too_small(20, 4));
        assert!(too_small(19, 4));
        assert!(too_small(20, 3));
        assert!(too_small(1, 1));
        assert!(!too_small(120, 30));
    }

    #[test]
    fn a_shell_started_in_a_small_pane_gets_the_smallest_usable_size() {
        assert_eq!(spawn_grid((12, 2)), (20, 4));
        assert_eq!(spawn_grid((80, 24)), (80, 24));
        assert_eq!(spawn_grid((19, 30)), (20, 30));
    }

    #[test]
    fn a_2x2_grid_in_the_minimum_window_is_too_small_until_the_panel_grows() {
        // The default panel there is 166 px; a pane in 2x2 is 68 px tall.
        let (w, h) = pane_size(800.0, SIDEBAR_WIDTH, 500.0, None, "grid");
        let (cols, rows) = grid_for(w, h, 8.0, 18.0);
        assert!(too_small(cols, rows));
        // A taller panel fits it again.
        let (w, h) = pane_size(800.0, SIDEBAR_WIDTH, 500.0, Some(300.0), "grid");
        let (cols, rows) = grid_for(w, h, 8.0, 18.0);
        assert!(!too_small(cols, rows));
    }

    #[test]
    fn a_modal_takes_the_keyboard_and_gives_it_back() {
        assert!(keys_go_to_terminal(true, true, false));
        assert!(!keys_go_to_terminal(true, true, true), "modal open: nothing to the shell");
        assert!(!keys_go_to_terminal(false, true, false));
        assert!(!keys_go_to_terminal(true, false, false));
    }

    #[test]
    fn an_exited_shell_gets_a_notice_and_a_live_one_none() {
        assert_eq!(pane_notice(true, false), Some(PaneNotice::Exited));
        assert_eq!(pane_notice(false, false), None);
    }

    #[test]
    fn a_dead_terminal_says_so_even_though_it_also_counts_as_exited() {
        assert_eq!(pane_notice(true, true), Some(PaneNotice::Dead));
    }

    #[test]
    fn quitting_asks_only_when_something_is_busy_and_never_twice() {
        assert_eq!(quit_plan(false, false, false), QuitPlan::Shutdown);
        assert_eq!(quit_plan(true, false, false), QuitPlan::Ask);
        assert_eq!(quit_plan(true, true, false), QuitPlan::Shutdown);
        assert_eq!(quit_plan(true, true, true), QuitPlan::Ignore);
        assert_eq!(quit_plan(false, false, true), QuitPlan::Ignore);
    }

    #[test]
    fn cmd_j_shows_creates_or_toggles_focus() {
        assert_eq!(toggle(false, true, true, true), Toggle::Ignore);
        assert_eq!(toggle(true, false, true, false), Toggle::Show { create: false });
        assert_eq!(toggle(true, true, false, false), Toggle::Show { create: true });
        assert_eq!(toggle(true, true, true, true), Toggle::SetFocus(false));
        assert_eq!(toggle(true, true, true, false), Toggle::SetFocus(true));
    }
}
