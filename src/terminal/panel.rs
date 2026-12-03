//! Panel rules with no Iced and no engine: sizes, which Terminal a pane
//! shows, and what Cmd+J does. `PanelState` is the active Tab's panel state;
//! other Tabs park theirs as a `StoredPanel` (keys, not ids).
use super::TerminalId;
use crate::db::panel_states::{StoredGroup, StoredPanel};
use crate::window_arrangement::{arrange, Arrangement, Dock as ArrangedDock, Inputs};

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

/// How the panel divides into panes. The dividers between them can be dragged
/// (`Splits`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Single,
    /// Two panes side by side.
    Columns,
    /// Two by two.
    Grid,
}

/// Where the panel sits: one enum shared with the window arrangement.
/// Device-wide, stored in the config as "bottom", "left" or "right".
pub use crate::window_arrangement::Dock;

impl Layout {
    /// Panes the layout shows.
    pub fn slots(self) -> usize {
        match self {
            Layout::Single => 1,
            Layout::Columns => 2,
            Layout::Grid => 4,
        }
    }

    /// Columns and rows of panes. Docked at a side, the panel is tall and
    /// narrow, so its panes stack in one column instead.
    pub fn grid(self, dock: Dock) -> (usize, usize) {
        match (dock, self) {
            (_, Layout::Single) => (1, 1),
            (Dock::Bottom, Layout::Columns) => (2, 1),
            (Dock::Bottom, Layout::Grid) => (2, 2),
            (Dock::Left | Dock::Right, l) => (1, l.slots()),
        }
    }

    /// The layout the strip's split button grows this one into, VS Code
    /// style: one pane becomes two, two become four. `None` at four.
    pub fn split(self) -> Option<Layout> {
        match self {
            Layout::Single => Some(Layout::Columns),
            Layout::Columns => Some(Layout::Grid),
            Layout::Grid => None,
        }
    }
}

impl Layout {
    /// The name stored for this layout.
    pub fn name(self) -> &'static str {
        match self {
            Layout::Single => "single",
            Layout::Columns => "columns",
            Layout::Grid => "grid",
        }
    }

    /// The layout stored under `name`; an unknown name is `Single`.
    pub fn from_name(name: &str) -> Layout {
        match name {
            "columns" => Layout::Columns,
            "grid" => Layout::Grid,
            _ => Layout::Single,
        }
    }
}

/// The Terminal in each pane, by slot. Slots past the layout are hidden: they
/// keep their Terminal so growing the layout again brings it back.
pub type Panes = [Option<TerminalId>; MAX_PANES];

/// What one Tab remembers about its panel: whether it shows, how tall, the
/// layout, which Terminal fills each pane and which pane has focus. Terminals
/// themselves live outside. Each Tab parks its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelState {
    pub visible: bool,
    /// `None` means the default, a third of the window.
    pub height: Option<f32>,
    pub layout: Layout,
    pub panes: Panes,
    /// Slot of the pane that has focus. Always inside the layout.
    pub focused_pane: usize,
    /// How the panes share the panel.
    pub splits: Splits,
    /// Split groups other than the one showing, as in VS Code: choosing one
    /// of their Terminals brings the whole split back. A Terminal in no
    /// group and not showing is alone, and shows in one pane.
    pub groups: Vec<Group>,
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
/// Terminals with their layout, focus and splits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    pub layout: Layout,
    pub panes: Panes,
    pub focused_pane: usize,
    pub splits: Splits,
}

impl Group {
    fn members(&self) -> impl Iterator<Item = TerminalId> + '_ {
        self.panes[..self.layout.slots()].iter().flatten().copied()
    }

    fn to_stored(self, key_of: &impl Fn(TerminalId) -> Option<String>) -> StoredGroup {
        StoredGroup {
            layout: self.layout.name().to_string(),
            panes: std::array::from_fn(|i| self.panes[i].and_then(key_of)),
            focused_pane: self.focused_pane,
            splits: self.splits.to_stored(),
            ..StoredGroup::default()
        }
    }

    fn from_stored(g: &StoredGroup, id_of: &impl Fn(&str) -> Option<TerminalId>) -> Group {
        let layout = Layout::from_name(&g.layout);
        let mut panes: Panes = [None; MAX_PANES];
        for (slot, key) in g.panes.iter().enumerate().take(layout.slots()) {
            panes[slot] = key.as_deref().and_then(id_of);
        }
        Group {
            layout,
            panes,
            focused_pane: g.focused_pane.min(layout.slots() - 1),
            splits: Splits::from_stored(g.splits),
        }
    }
}

/// A grid direction: the columns (dividers run up and down) or the rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Cols,
    Rows,
}

/// How the panes share the panel: a weight for each column and each row of
/// the layout's grid, of which only the first few count. Equal weights split
/// it evenly. A row's weights hold for every row (and a column's for every
/// column), so a 2x2 grid stays a grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Splits {
    pub cols: [f32; MAX_PANES],
    pub rows: [f32; MAX_PANES],
}

impl Default for Splits {
    fn default() -> Self {
        Splits { cols: [1.0; MAX_PANES], rows: [1.0; MAX_PANES] }
    }
}

impl Splits {
    /// Weights as stored; a missing, zero or damaged one is even (1).
    pub fn from_stored([cols, rows]: [[f32; MAX_PANES]; 2]) -> Splits {
        let clean = |w: [f32; MAX_PANES]| w.map(|w| if w.is_finite() && w > 0.0 { w } else { 1.0 });
        Splits { cols: clean(cols), rows: clean(rows) }
    }

    pub fn to_stored(self) -> [[f32; MAX_PANES]; 2] {
        [self.cols, self.rows]
    }

    fn weights(&self, axis: Axis) -> &[f32; MAX_PANES] {
        match axis {
            Axis::Cols => &self.cols,
            Axis::Rows => &self.rows,
        }
    }

    /// Pixels each of `n` tracks along `axis` gets from `total`, the gaps
    /// between them left out.
    pub fn tracks(&self, axis: Axis, n: usize, total: f32) -> Vec<f32> {
        let n = n.clamp(1, MAX_PANES);
        let room = (total - PANE_GAP * (n - 1) as f32).max(0.0);
        let w = &self.weights(axis)[..n];
        let sum: f32 = w.iter().sum();
        w.iter().map(|w| room * w / sum).collect()
    }

    /// The splits after the divider after track `index` moved `delta` pixels
    /// (right or down is positive) from where it was in `self`. Only the two
    /// tracks beside it change, and neither goes under `MIN_TRACK` (or half
    /// the pair, when the pair is smaller than two).
    pub fn dragged(&self, axis: Axis, n: usize, total: f32, index: usize, delta: f32) -> Splits {
        let mut out = *self;
        if index + 1 >= n.min(MAX_PANES) {
            return out;
        }
        let t = self.tracks(axis, n, total);
        let pair = t[index] + t[index + 1];
        if pair <= 0.0 {
            return out;
        }
        let min = MIN_TRACK.min(pair / 2.0);
        let first = (t[index] + delta).clamp(min, pair - min);
        let w = match axis {
            Axis::Cols => &mut out.cols,
            Axis::Rows => &mut out.rows,
        };
        let sum = w[index] + w[index + 1];
        w[index] = sum * first / pair;
        w[index + 1] = sum - w[index];
        out
    }
}

impl PanelState {
    /// The Terminal in the focused pane.
    pub fn focused_terminal(&self) -> Option<TerminalId> {
        self.panes[self.focused_pane.min(self.layout.slots() - 1)]
    }

    /// The state with each pane's Terminal as its record `key`, which outlives
    /// a restart or a relaunch (a `TerminalId` doesn't). `key_of` is `None` for
    /// a Terminal that no longer exists.
    pub fn to_stored(&self, key_of: impl Fn(TerminalId) -> Option<String>) -> StoredPanel {
        StoredPanel {
            visible: self.visible,
            height: self.height,
            layout: self.layout.name().to_string(),
            panes: std::array::from_fn(|i| self.panes[i].and_then(&key_of)),
            focused_pane: self.focused_pane,
            splits: self.splits.to_stored(),
            groups: self.groups.iter().map(|g| g.to_stored(&key_of)).collect(),
            tree: None,
        }
    }

    /// The state stored panel `p` describes. A pane whose key `id_of` can't
    /// find (the Terminal was closed) comes back empty, and a key in two
    /// panes keeps only the first.
    pub fn from_stored(p: &StoredPanel, id_of: impl Fn(&str) -> Option<TerminalId>) -> PanelState {
        let layout = Layout::from_name(&p.layout);
        let mut panes: Panes = [None; MAX_PANES];
        for (slot, key) in p.panes.iter().enumerate() {
            let id = key.as_deref().and_then(&id_of);
            if id.is_some() && !panes.contains(&id) {
                panes[slot] = id;
            }
        }
        let mut state = PanelState {
            visible: p.visible,
            height: p.height,
            layout,
            panes,
            focused_pane: p.focused_pane.min(layout.slots() - 1),
            splits: Splits::from_stored(p.splits),
            groups: p.groups.iter().map(|g| Group::from_stored(g, &id_of)).collect(),
        };
        state.tidy_groups(|_| true);
        state
    }

    /// The Terminals showing in the panel's panes.
    fn shown_members(&self) -> impl Iterator<Item = TerminalId> + '_ {
        self.panes[..self.layout.slots()].iter().flatten().copied()
    }

    /// Keep the groups consistent: members `keep` refuses (closed, or now
    /// another Tab's) and Terminals showing or already in an earlier group
    /// leave; what's left packs to the front of the smallest layout that
    /// holds it, and a group of one or none goes (its Terminal is alone).
    pub fn tidy_groups(&mut self, keep: impl Fn(TerminalId) -> bool) {
        let mut seen: Vec<TerminalId> = self.shown_members().collect();
        let groups = std::mem::take(&mut self.groups);
        for g in groups {
            let focused = g.panes[g.focused_pane];
            let mut panes = g.panes;
            for p in panes.iter_mut().skip(g.layout.slots()) {
                *p = None;
            }
            for p in &mut panes {
                if p.is_some_and(|id| !keep(id) || seen.contains(&id)) {
                    *p = None;
                }
            }
            let (panes, layout, splits) = match collapsed(&panes, g.layout) {
                Some((panes, layout)) => (panes, layout, Splits::default()),
                None => (panes, g.layout, g.splits),
            };
            if layout == Layout::Single {
                continue;
            }
            seen.extend(panes.iter().flatten());
            let focused_pane = focused.and_then(|f| panes.iter().position(|p| *p == Some(f))).unwrap_or(0);
            self.groups.push(Group { layout, panes, focused_pane, splits });
        }
    }

    /// Park the group showing when it is a split, so it can come back.
    /// A single pane is a Terminal alone and needs no group.
    fn park_shown(&mut self) {
        if self.shown_members().count() < 2 {
            return;
        }
        let mut panes = self.panes;
        for p in panes.iter_mut().skip(self.layout.slots()) {
            *p = None;
        }
        self.groups.push(Group { layout: self.layout, panes, focused_pane: self.focused_pane, splits: self.splits });
    }

    /// Show the group `id` belongs to, focused on `id`'s pane: the split it
    /// is part of, or `id` alone in one pane. The group showing is parked
    /// when it is a split. A Terminal already showing just takes focus.
    pub fn show(&mut self, id: TerminalId) {
        if let Some(slot) = self.panes[..self.layout.slots()].iter().position(|p| *p == Some(id)) {
            self.focused_pane = slot;
            return;
        }
        let from = self.groups.iter().position(|g| g.members().any(|m| m == id));
        self.park_shown();
        match from.map(|i| self.groups.remove(i)) {
            Some(g) => {
                self.layout = g.layout;
                self.panes = g.panes;
                self.splits = g.splits;
                self.focused_pane = g.panes.iter().position(|p| *p == Some(id)).unwrap_or(0);
            }
            None => self.show_alone(Some(id)),
        }
    }

    /// One pane showing `id` (or nothing, for a new Terminal to fill). The
    /// split showing is parked first.
    pub fn show_new_group(&mut self) {
        self.park_shown();
        self.show_alone(None);
    }

    fn show_alone(&mut self, id: Option<TerminalId>) {
        self.layout = Layout::Single;
        self.panes = [id, None, None, None];
        self.splits = Splits::default();
        self.focused_pane = 0;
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
                StripGroup { focused: g.panes[g.focused_pane].unwrap_or(id), members, showing: false }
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
        let panes = std::iter::once(&mut self.panes).chain(self.groups.iter_mut().map(|g| &mut g.panes));
        for p in panes.flatten().filter(|p| **p == Some(old)) {
            *p = Some(new);
        }
    }

    /// `id` joins the group showing (an empty pane picked it): it leaves
    /// any parked group.
    pub fn leave_groups(&mut self, id: TerminalId) {
        self.tidy_groups(|m| m != id);
    }

    /// Choose a layout. Its panes start out even.
    pub fn set_layout(&mut self, layout: Layout) {
        if layout != self.layout {
            self.layout = layout;
            self.splits = Splits::default();
        }
    }

    /// Move focus to the next (`1`) or previous (`-1`) pane, wrapping.
    /// This is what Cmd+Shift+] and Cmd+Shift+[ call. Empty panes are skipped.
    pub fn cycle_focus(&mut self, delta: i32) {
        self.focused_pane = next_pane(&self.panes, self.layout, self.focused_pane, delta);
    }
}

/// Put `id` in `slot`. A Terminal fills one pane per Tab, so it leaves any
/// pane it was in, which is left empty.
pub fn assign(panes: &mut Panes, slot: usize, id: TerminalId) {
    for p in panes.iter_mut() {
        if *p == Some(id) {
            *p = None;
        }
    }
    panes[slot] = Some(id);
}

/// The panes after the team's Terminals changed: Terminals it no longer owns
/// or that appear twice are dropped, and a panel with every visible pane
/// empty shows the team's first Terminal in the first pane.
pub fn reconcile(panes: &Panes, owned_by_team: &[TerminalId], layout: Layout) -> Panes {
    let mut out: Panes = [None; MAX_PANES];
    for (i, p) in panes.iter().enumerate() {
        let Some(id) = p.filter(|id| owned_by_team.contains(id)) else { continue };
        if !out.contains(&Some(id)) {
            out[i] = Some(id);
        }
    }
    if out[..layout.slots()].iter().all(Option::is_none) {
        if let Some(first) = owned_by_team.first() {
            assign(&mut out, 0, *first);
        }
    }
    out
}

/// After a Terminal shown in a pane closed: the panes packed to the front
/// and the smallest layout that still shows every one of them, when that is
/// smaller than `layout` (two left of four is two panes; one left is one).
/// `None` keeps the layout. Closing a split pane unsplits it, as in VS Code.
pub fn collapsed(panes: &Panes, layout: Layout) -> Option<(Panes, Layout)> {
    let filled: Vec<TerminalId> = panes[..layout.slots()].iter().flatten().copied().collect();
    let target = match filled.len() {
        0 | 1 => Layout::Single,
        2 => Layout::Columns,
        _ => Layout::Grid,
    };
    if target.slots() >= layout.slots() {
        return None;
    }
    let mut out: Panes = [None; MAX_PANES];
    for (slot, id) in filled.into_iter().enumerate() {
        out[slot] = Some(id);
    }
    Some((out, target))
}

/// The team's Terminals no visible pane shows: what an empty pane offers.
pub fn unshown(owned_by_team: &[TerminalId], panes: &Panes, layout: Layout) -> Vec<TerminalId> {
    let shown = &panes[..layout.slots()];
    owned_by_team.iter().copied().filter(|id| !shown.contains(&Some(*id))).collect()
}

/// The nearest pane holding a Terminal, `delta` steps (1 or -1) from
/// `current` and wrapping within the layout. With no other pane to go to,
/// focus stays where it is.
pub fn next_pane(panes: &Panes, layout: Layout, current: usize, delta: i32) -> usize {
    let mut slot = current.min(layout.slots() - 1);
    for _ in 0..layout.slots() {
        slot = next_slot(slot, layout, delta);
        if panes[slot].is_some() {
            return slot;
        }
    }
    current.min(layout.slots() - 1)
}

/// The pane `delta` steps from `current`, wrapping within the layout.
fn next_slot(current: usize, layout: Layout, delta: i32) -> usize {
    let n = layout.slots() as i32;
    ((current.min(layout.slots() - 1) as i32 + delta).rem_euclid(n)) as usize
}

/// Where "New Terminal" puts its shell: the first empty visible pane, else
/// the focused one.
pub fn slot_for_new(panes: &Panes, layout: Layout, focused: usize) -> usize {
    panes[..layout.slots()]
        .iter()
        .position(Option::is_none)
        .unwrap_or_else(|| focused.min(layout.slots() - 1))
}


/// Narrowest a right-docked panel gets.
pub const MIN_WIDTH: f32 = 320.0;
/// Width of the grab handle on a right-docked panel's left edge.
/// It doubles as the gap between the page's panel and this one.
pub const HANDLE_WIDTH: f32 = crate::window_arrangement::SASH_WIDTH;

/// Approximate height of the status bar under the panel. Only clicks within a
/// few pixels of the panel's bottom edge depend on it being exact.
pub const STATUS_HEIGHT: f32 = 28.0;

/// Bottom height the panel takes while dragging its strip: it grows as the
/// pointer moves up (`y` shrinks), kept within the arrangement's limits.
pub fn drag_height(at: &Inputs, start_height: f32, start_y: f32, y: f32) -> f32 {
    let wanted = Inputs { dock: ArrangedDock::Bottom, panel_shown: true, bottom_height: Some(start_height + (start_y - y)), ..*at };
    arrange(&wanted).panel.map_or(0.0, |p| p.h)
}

/// Side width the panel takes while dragging its sash, which sits on the
/// page-facing edge: the panel grows as the pointer moves toward the page
/// (`x` shrinks for a right-docked panel, grows for a left-docked one), kept
/// within the arrangement's limits.
pub fn drag_width(at: &Inputs, start_width: f32, start_x: f32, x: f32) -> f32 {
    let moved = if at.dock == ArrangedDock::Left { x - start_x } else { start_x - x };
    let wanted = Inputs { panel_shown: true, side_width: Some(start_width + moved), ..*at };
    arrange(&wanted).panel.map_or(0.0, |p| p.w)
}

/// Whether a left press at window point (`x`, `y`) lands outside the panel,
/// so keyboard focus belongs to the app. A press inside it is the pane's or
/// strip's own business.
pub fn press_leaves_panel(a: &Arrangement, x: f32, y: f32) -> bool {
    !a.panel.is_some_and(|p| p.contains(x, y))
}

/// Pixels available to the whole panel body (every pane): the panel less its
/// strip and, along the page, the sash that leads a side panel or the gutters
/// around a bottom one (a collapsed sidebar leaves its side's gutter to the panel).
pub fn pane_pixels(a: &Arrangement) -> (f32, f32) {
    let Some(panel) = a.panel else { return (0.0, 0.0) };
    let gutter = crate::views::panel_card::GUTTER;
    let across = match a.panel_sash {
        Some(sash) => sash.w,
        None if a.sidebar.w > 0.0 => gutter,
        None => 2.0 * gutter,
    };
    ((panel.w - across).max(0.0), (panel.h - STRIP_HEIGHT).max(0.0))
}

/// Pixels (w, h) each pane of `layout` gets from a panel body of `body`, by
/// slot. Slots fill the grid row by row; those past the layout are (0, 0).
pub fn pane_sizes(body: (f32, f32), layout: Layout, dock: Dock, splits: &Splits) -> [(f32, f32); MAX_PANES] {
    let (cols, rows) = layout.grid(dock);
    let widths = splits.tracks(Axis::Cols, cols, body.0);
    let heights = splits.tracks(Axis::Rows, rows, body.1);
    std::array::from_fn(|slot| {
        if slot < layout.slots() {
            (widths[slot % cols], heights[slot / cols])
        } else {
            (0.0, 0.0)
        }
    })
}


/// Pixels available to each pane of `layout` docked at the bottom, panes
/// split evenly.
#[cfg(test)]
fn pane_size(window_w: f32, sidebar_w: f32, window_h: f32, requested: Option<f32>, layout: Layout) -> (f32, f32) {
    use crate::window_arrangement::SidebarSide;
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
    pane_sizes(body, layout, Dock::Bottom, &Splits::default())[0]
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
    use crate::window_arrangement::SidebarSide;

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
    fn dragging_up_grows_the_panel_within_both_limits() {
        let at = |h| window(1100.0, h, SIDEBAR_WIDTH, ArrangedDock::Bottom);
        // The page keeps 200 between the Tab bar and the panel.
        assert_eq!(drag_height(&at(900.0), 300.0, 600.0, 500.0), 400.0);
        assert_eq!(drag_height(&at(900.0), 300.0, 600.0, 650.0), 250.0);
        assert_eq!(drag_height(&at(900.0), 300.0, 600.0, 900.0), MIN_HEIGHT);
        assert_eq!(drag_height(&at(900.0), 300.0, 600.0, 0.0), 636.0);
        // 800x500 window.
        assert_eq!(drag_height(&at(500.0), 166.0, 300.0, 0.0), 236.0);
        assert_eq!(drag_height(&at(500.0), 166.0, 300.0, 500.0), MIN_HEIGHT);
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
        let at = window(1220.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Right);
        assert_eq!(drag_width(&at, 450.0, 770.0, 670.0), 550.0);
        assert_eq!(drag_width(&at, 450.0, 770.0, 1200.0), MIN_WIDTH);
        // The page keeps its 200: 1220 - 220 - 200.
        assert_eq!(drag_width(&at, 450.0, 770.0, 0.0), 800.0);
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
        let at = window(1220.0, 900.0, SIDEBAR_WIDTH, ArrangedDock::Left);
        assert_eq!(drag_width(&at, 450.0, 670.0, 770.0), 550.0);
        assert_eq!(drag_width(&at, 450.0, 770.0, 0.0), MIN_WIDTH);
        assert_eq!(drag_width(&at, 450.0, 770.0, 1200.0), 800.0);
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
    fn docked_left_the_panes_stack_in_one_column() {
        assert_eq!(Layout::Grid.grid(Dock::Left), (1, 4));
        assert_eq!(Layout::Columns.grid(Dock::Left), (1, 2));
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

    #[test]
    fn picking_a_terminal_shown_in_another_pane_moves_it() {
        let (a, b, _) = ids();
        let mut panes: Panes = [Some(a), Some(b), None, None];
        assign(&mut panes, 1, a);
        assert_eq!(panes, [None, Some(a), None, None]);
    }

    #[test]
    fn picking_into_a_filled_pane_replaces_it_without_losing_the_terminal() {
        let (a, b, c) = ids();
        let mut panes: Panes = [Some(a), Some(b), None, None];
        assign(&mut panes, 0, c);
        assert_eq!(panes, [Some(c), Some(b), None, None]);
    }

    #[test]
    fn a_pane_keeps_only_terminals_the_team_owns_and_none_twice() {
        let (a, b, c) = ids();
        let panes: Panes = [Some(c), Some(b), None, None];
        assert_eq!(reconcile(&panes, &[a, b], Layout::Columns), [None, Some(b), None, None]);
        let twice: Panes = [Some(a), Some(a), None, None];
        assert_eq!(reconcile(&twice, &[a], Layout::Columns), [Some(a), None, None, None]);
    }

    #[test]
    fn an_empty_panel_shows_the_teams_first_terminal_in_the_first_pane() {
        let (a, b, _) = ids();
        assert_eq!(reconcile(&[None; MAX_PANES], &[a, b], Layout::Columns), [Some(a), None, None, None]);
        // A move that empties pane 0 leaves it empty: pane 1 is still filled.
        assert_eq!(reconcile(&[None, Some(a), None, None], &[a, b], Layout::Columns), [None, Some(a), None, None]);
    }

    #[test]
    fn an_empty_pane_offers_the_terminals_no_pane_shows() {
        let (a, b, c) = ids();
        let panes: Panes = [Some(a), None, None, None];
        assert_eq!(unshown(&[a, b, c], &panes, Layout::Columns), vec![b, c]);
    }

    fn full() -> Panes {
        [Some(TerminalId(1)), Some(TerminalId(2)), Some(TerminalId(3)), Some(TerminalId(4))]
    }

    fn key_of(id: TerminalId) -> Option<String> {
        Some(format!("key{}", id.0))
    }

    fn id_of(key: &str) -> Option<TerminalId> {
        key.strip_prefix("key")?.parse().ok().map(TerminalId)
    }

    #[test]
    fn panel_state_round_trips_through_keys() {
        let state = PanelState {
            visible: true,
            height: Some(333.0),
            layout: Layout::Grid,
            panes: [Some(TerminalId(7)), None, Some(TerminalId(3)), None],
            focused_pane: 2,
            splits: Splits { cols: [2.0, 1.0, 1.0, 1.0], rows: [1.0, 0.5, 1.0, 1.0] },
            groups: Vec::new(),
        };
        let stored = state.to_stored(key_of);
        assert_eq!(stored.layout, "grid");
        assert_eq!(stored.panes[0].as_deref(), Some("key7"));
        assert_eq!(PanelState::from_stored(&stored, id_of), state);
    }

    #[test]
    fn a_pane_whose_terminal_is_gone_comes_back_empty() {
        let mut stored = PanelState {
            visible: true,
            layout: Layout::Columns,
            panes: [Some(TerminalId(1)), Some(TerminalId(2)), None, None],
            ..PanelState::default()
        }
        .to_stored(key_of);
        stored.panes[1] = Some("closed-long-ago".into());
        let back = PanelState::from_stored(&stored, id_of);
        assert_eq!(back.panes, [Some(TerminalId(1)), None, None, None]);
    }

    #[test]
    fn an_unknown_layout_is_single_and_focus_stays_inside_it() {
        let stored = StoredPanel { layout: "tiles".into(), focused_pane: 3, ..StoredPanel::default() };
        let back = PanelState::from_stored(&stored, id_of);
        assert_eq!((back.layout, back.focused_pane), (Layout::Single, 0));
    }

    #[test]
    fn a_terminal_stored_in_two_panes_fills_only_the_first() {
        let mut stored = StoredPanel { layout: "columns".into(), ..StoredPanel::default() };
        stored.panes[0] = Some("key5".into());
        stored.panes[1] = Some("key5".into());
        let back = PanelState::from_stored(&stored, id_of);
        assert_eq!(back.panes, [Some(TerminalId(5)), None, None, None]);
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
        let p = full();
        assert_eq!(next_pane(&p, Layout::Columns, 0, 1), 1);
        assert_eq!(next_pane(&p, Layout::Columns, 1, 1), 0);
        assert_eq!(next_pane(&p, Layout::Columns, 0, -1), 1);
        // A slot past the layout (after shrinking) lands inside it.
        assert_eq!(next_pane(&p, Layout::Columns, 3, 1), 0);
    }

    #[test]
    fn cycling_with_one_pane_stays_put() {
        let p = full();
        assert_eq!(next_pane(&p, Layout::Single, 0, 1), 0);
        assert_eq!(next_pane(&p, Layout::Single, 0, -1), 0);
        assert_eq!(next_pane(&p, Layout::Single, 3, 1), 0);
    }

    #[test]
    fn cycling_skips_empty_panes_and_stays_when_none_other_has_a_terminal() {
        let a = Some(TerminalId(1));
        let b = Some(TerminalId(2));
        let p: Panes = [a, None, None, b];
        assert_eq!(next_pane(&p, Layout::Grid, 0, 1), 3);
        assert_eq!(next_pane(&p, Layout::Grid, 3, 1), 0);
        assert_eq!(next_pane(&p, Layout::Grid, 0, -1), 3);
        let lone: Panes = [None, a, None, None];
        assert_eq!(next_pane(&lone, Layout::Grid, 1, 1), 1);
        assert_eq!(next_pane(&[None; MAX_PANES], Layout::Columns, 0, 1), 0);
    }

    #[test]
    fn two_columns_split_the_width_and_leave_a_gap() {
        assert_eq!(pane_size(1100.0, SIDEBAR_WIDTH, 900.0, None, Layout::Single), (872.0, 272.0));
        assert_eq!(pane_size(1100.0, SIDEBAR_WIDTH, 900.0, None, Layout::Columns), (432.0, 272.0));
    }

    fn near(got: Vec<f32>, want: &[f32]) {
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.01), "{got:?} != {want:?}");
    }

    #[test]
    fn dragging_a_divider_moves_width_between_its_two_panes_only() {
        // Three tracks of 100 in 308 (two 8 px gaps).
        let even = Splits::default();
        assert_eq!(even.tracks(Axis::Rows, 3, 316.0), vec![100.0, 100.0, 100.0]);
        let s = even.dragged(Axis::Rows, 3, 316.0, 0, 30.0);
        near(s.tracks(Axis::Rows, 3, 316.0), &[130.0, 70.0, 100.0]);
        // The columns are untouched.
        assert_eq!(s.cols, even.cols);
        // A pane never goes under the minimum.
        let s = even.dragged(Axis::Rows, 3, 316.0, 1, 500.0);
        near(s.tracks(Axis::Rows, 3, 316.0), &[100.0, 140.0, MIN_TRACK]);
        // No divider after the last track.
        assert_eq!(even.dragged(Axis::Rows, 3, 316.0, 2, 10.0), even);
    }

    #[test]
    fn split_panes_keep_their_share_as_the_panel_resizes() {
        let s = Splits::default().dragged(Axis::Cols, 2, 408.0, 0, 100.0);
        near(s.tracks(Axis::Cols, 2, 408.0), &[300.0, 100.0]);
        near(s.tracks(Axis::Cols, 2, 808.0), &[600.0, 200.0]);
    }

    #[test]
    fn a_grid_shares_its_column_split_across_both_rows() {
        let mut s = Splits::default();
        s.cols[0] = 3.0;
        let sizes = pane_sizes((808.0, 408.0), Layout::Grid, Dock::Bottom, &s);
        assert_eq!(sizes, [(600.0, 200.0), (200.0, 200.0), (600.0, 200.0), (200.0, 200.0)]);
        // Docked right the same layout is one column of four rows.
        let sizes = pane_sizes((500.0, 424.0), Layout::Grid, Dock::Right, &s);
        assert_eq!(sizes, [(500.0, 100.0); 4]);
    }

    #[test]
    fn stored_splits_that_are_missing_or_damaged_read_as_even() {
        let s = Splits::from_stored([[0.0, 2.0, f32::NAN, -1.0], [1.5; 4]]);
        assert_eq!(s.cols, [1.0, 2.0, 1.0, 1.0]);
        assert_eq!(s.rows, [1.5; 4]);
    }

    #[test]
    fn a_new_layout_starts_even() {
        let mut p = PanelState::default();
        p.splits.cols[0] = 3.0;
        p.set_layout(Layout::Columns);
        assert_eq!(p.splits, Splits::default());
    }

    #[test]
    fn docked_right_the_panes_stack_in_one_column() {
        assert_eq!(Layout::Columns.grid(Dock::Right), (1, 2));
        assert_eq!(Layout::Grid.grid(Dock::Right), (1, 4));
        let even = Splits::default();
        assert_eq!(pane_sizes((500.0, 824.0), Layout::Grid, Dock::Right, &even)[3], (500.0, 200.0));
        assert_eq!(pane_sizes((500.0, 808.0), Layout::Columns, Dock::Right, &even)[1], (500.0, 400.0));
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
        assert_eq!(slot_for_new(&[Some(a), None, None, None], Layout::Columns, 0), 1);
        assert_eq!(slot_for_new(&[Some(a), Some(b), None, None], Layout::Columns, 1), 1);
        assert_eq!(slot_for_new(&[None, Some(b), None, None], Layout::Columns, 1), 0);
    }

    #[test]
    fn shrinking_hides_the_extra_terminals_without_dropping_them() {
        let (a, b, c) = ids();
        let d = TerminalId(4);
        let grid: Panes = [Some(a), Some(b), Some(c), Some(d)];
        let owned = [a, b, c, d];
        // Down to one pane: the rest stay assigned, and are the ones offered.
        assert_eq!(reconcile(&grid, &owned, Layout::Single), grid);
        assert_eq!(unshown(&owned, &grid, Layout::Single), vec![b, c, d]);
        assert_eq!(unshown(&owned, &grid, Layout::Columns), vec![c, d]);
        assert_eq!(unshown(&owned, &grid, Layout::Grid), Vec::<TerminalId>::new());
        // Growing again brings them back to the same panes.
        assert_eq!(reconcile(&reconcile(&grid, &owned, Layout::Single), &owned, Layout::Grid), grid);
    }

    #[test]
    fn shrinking_past_an_empty_first_pane_fills_it_without_duplicating() {
        let (a, b, c) = ids();
        let panes: Panes = [None, Some(b), Some(c), None];
        let out = reconcile(&panes, &[a, b, c], Layout::Single);
        assert_eq!(out, [Some(a), Some(b), Some(c), None]);
        // The first Terminal came out of a hidden pane: it moves, never twice.
        let hidden: Panes = [None, None, Some(a), None];
        assert_eq!(reconcile(&hidden, &[a, b], Layout::Single), [Some(a), None, None, None]);
    }

    #[test]
    fn a_pick_in_a_four_pane_layout_moves_between_any_two_panes() {
        let (a, b, _) = ids();
        let mut panes: Panes = [Some(a), None, None, Some(b)];
        assign(&mut panes, 2, b);
        assert_eq!(panes, [Some(a), None, Some(b), None]);
    }

    fn split(a: TerminalId, b: TerminalId) -> PanelState {
        PanelState { layout: Layout::Columns, panes: [Some(a), Some(b), None, None], ..PanelState::default() }
    }

    #[test]
    fn choosing_a_lone_terminal_shows_it_alone_and_the_split_comes_back() {
        let (a, b, c) = ids();
        let mut p = split(a, b);
        p.focused_pane = 1;
        p.show(c);
        assert_eq!((p.layout, p.panes), (Layout::Single, [Some(c), None, None, None]));
        // Either member brings the whole split back, focused on that member.
        p.show(a);
        assert_eq!((p.layout, p.panes, p.focused_pane), (Layout::Columns, [Some(a), Some(b), None, None], 0));
        assert!(p.groups.is_empty(), "c was alone, so nothing is parked for it");
        p.show(c);
        p.show(b);
        assert_eq!((p.layout, p.panes, p.focused_pane), (Layout::Columns, [Some(a), Some(b), None, None], 1));
    }

    #[test]
    fn choosing_a_terminal_already_showing_only_moves_focus() {
        let (a, b, _) = ids();
        let mut p = split(a, b);
        p.show(b);
        assert_eq!((p.panes, p.focused_pane), ([Some(a), Some(b), None, None], 1));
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
        assert_eq!((p.layout, p.panes), (Layout::Single, [Some(a), None, None, None]));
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
        assert_eq!((p.layout, p.panes), (Layout::Single, [None; MAX_PANES]));
        p.show(b);
        assert_eq!(p.layout, Layout::Columns);
    }

    #[test]
    fn split_grows_one_pane_to_two_and_two_to_four() {
        assert_eq!(Layout::Single.split(), Some(Layout::Columns));
        assert_eq!(Layout::Columns.split(), Some(Layout::Grid));
        assert_eq!(Layout::Grid.split(), None);
    }

    #[test]
    fn closing_a_split_pane_shrinks_to_the_panes_left() {
        let (a, b, _) = ids();
        assert_eq!(collapsed(&[None, Some(b), None, None], Layout::Columns), Some(([Some(b), None, None, None], Layout::Single)));
        assert_eq!(
            collapsed(&[Some(a), None, None, Some(b)], Layout::Grid),
            Some(([Some(a), Some(b), None, None], Layout::Columns))
        );
        assert_eq!(collapsed(&[Some(a), None, None, None], Layout::Grid), Some(([Some(a), None, None, None], Layout::Single)));
        assert_eq!(collapsed(&[Some(a), None, Some(b), Some(TerminalId(9))], Layout::Grid), None);
        assert_eq!(collapsed(&[Some(a), None, None, None], Layout::Single), None);
    }

    #[test]
    fn a_grid_has_four_panes_that_cycle_and_a_quarter_of_the_panel_each() {
        assert_eq!(Layout::Grid.slots(), 4);
        assert_eq!(next_pane(&full(), Layout::Grid, 3, 1), 0);
        assert_eq!(next_pane(&full(), Layout::Grid, 0, -1), 3);
        assert_eq!(pane_size(1100.0, SIDEBAR_WIDTH, 900.0, None, Layout::Grid), (432.0, 132.0));
        assert_eq!(slot_for_new(&[Some(TerminalId(1)), Some(TerminalId(2)), None, None], Layout::Grid, 0), 2);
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
        let (w, h) = pane_size(800.0, SIDEBAR_WIDTH, 500.0, None, Layout::Grid);
        let (cols, rows) = grid_for(w, h, 8.0, 18.0);
        assert!(too_small(cols, rows));
        // A taller panel fits it again.
        let (w, h) = pane_size(800.0, SIDEBAR_WIDTH, 500.0, Some(300.0), Layout::Grid);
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
