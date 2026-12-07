//! The docked Terminal panel: a strip, and a canvas that draws one pane.
//!
//! API: `terminal_panel::view(PanelView { .. })` builds the panel;
//! `Pane` holds what the canvas draws and its per-row caches. Drawing is ported
//! from the JRST-328 spike. Every row has its own `Cache`, so a frame only
//! re-lays-out the rows whose `Arc<RowData>` changed. ASCII runs use Basic
//! shaping (no ligatures, no fallback); other runs use Advanced shaping.

use std::sync::Arc;

use iced::advanced::text::{self as adv_text, Paragraph as _};
use iced::alignment::{Horizontal, Vertical};
use iced::keyboard;
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Cache, Canvas, Geometry, Text};
use iced::widget::{button, column, container, row, scrollable, svg};
use crate::views::dropdown::dropdown;
use crate::views::text;
use iced::{font, Color, Element, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};

use crate::app::Message;
use crate::terminal::pane_tree::{screen_axis, PaneNode, PaneTree, ScreenAxis};
use crate::terminal::panel::{Dock, PaneNotice, HANDLE_WIDTH, PANE_GAP, STRIP_HEIGHT};
use crate::terminal::{
    links::Link, pointer, CursorShape, Frame, KeyMods, MouseAction, MouseButton, MouseInput, Rgb, RowData, Run,
    TerminalId, TerminalMessage, WheelInput,
};
use crate::terminal::git::{BranchIssue, FileChange, GitStatus, Head};
use crate::theme as t;

pub const FONT_SIZE: f32 = 13.0;

/// The Terminal font: a bundled monospace family and a size, both from config.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TermFont {
    pub family: &'static str,
    pub size: f32,
}

impl Default for TermFont {
    fn default() -> Self {
        TermFont {
            family: crate::fonts::terminal_family(crate::fonts::DEFAULT_TERMINAL_FONT_KEY),
            size: FONT_SIZE,
        }
    }
}

impl TermFont {
    /// The font a config key names, at `size`. An unknown key gives the default family.
    pub fn from_key(key: &str, size: f32) -> Self {
        TermFont { family: crate::fonts::terminal_family(key), size: crate::fonts::clamp_terminal_size(size) }
    }

    /// Height of one cell: 1.25 em, rounded up.
    fn line_height(&self) -> f32 {
        (self.size * 1.25).ceil()
    }
}

fn col(c: Rgb) -> Color {
    Color::from_rgb8(c[0], c[1], c[2])
}

/// Indexes of rows whose data differs between two frames. A different row
/// count changes every row.
pub fn changed_rows(prev: &[Arc<RowData>], next: &[Arc<RowData>]) -> Vec<usize> {
    if prev.len() != next.len() {
        return (0..next.len()).collect();
    }
    (0..next.len())
        .filter(|&y| !Arc::ptr_eq(&prev[y], &next[y]))
        .collect()
}

/// What the canvas remembers between events: modifiers, whether a button is held
/// over the pane, and the last cell it reported a move for.
#[derive(Default)]
pub struct PaneState {
    mods: keyboard::Modifiers,
    pressed: bool,
    last_cell: (i32, i32),
}

fn map_button(b: mouse::Button) -> Option<MouseButton> {
    match b {
        mouse::Button::Left => Some(MouseButton::Left),
        mouse::Button::Middle => Some(MouseButton::Middle),
        mouse::Button::Right => Some(MouseButton::Right),
        _ => None,
    }
}

fn key_mods(m: keyboard::Modifiers) -> KeyMods {
    KeyMods { shift: m.shift(), alt: m.alt(), ctrl: m.control(), logo: m.logo() }
}

/// What the canvas draws: the latest frame plus a cache per row.
pub struct Pane {
    frame: Arc<Frame>,
    caches: Vec<Cache>,
    last: Vec<Arc<RowData>>,
    bg: Cache,
    /// JRST-825: another device holds input, so the Terminal is drawn at its
    /// size and the rest of the Pane is a margin.
    letterbox: bool,
    margin: Cache,
    cursor: Cache,
    /// The link under a Cmd+hover, underlined over the rows.
    hover: Option<Link>,
    hover_cache: Cache,
    cell: (f32, f32),
    font: TermFont,
    focused: bool,
    /// The panel slot this pane draws, sent with its focus click.
    slot: usize,
}

impl Pane {
    pub fn new() -> Self {
        Self::for_slot(0)
    }

    pub fn for_slot(slot: usize) -> Self {
        Pane {
            slot,
            frame: Arc::new(Frame::default()),
            caches: Vec::new(),
            last: Vec::new(),
            bg: Cache::new(),
            letterbox: false,
            margin: Cache::new(),
            cursor: Cache::new(),
            hover: None,
            hover_cache: Cache::new(),
            cell: (FONT_SIZE * 0.6, (FONT_SIZE * 1.25).ceil()),
            font: TermFont::default(),
            focused: false,
        }
    }

    /// Take a new frame, clearing only the caches of rows that changed.
    pub fn show(&mut self, frame: Arc<Frame>) {
        let changed = changed_rows(&self.last, &frame.rows);
        if self.caches.len() != frame.rows.len() {
            self.caches.resize_with(frame.rows.len(), Cache::new);
        }
        for y in changed {
            self.caches[y].clear();
        }
        if frame.bg != self.frame.bg {
            self.bg.clear();
        }
        if frame.cols != self.frame.cols || frame.rows.len() != self.frame.rows.len() {
            self.margin.clear();
        }
        self.cursor.clear();
        // The text under an underline may have moved; the next pointer event finds it again.
        if self.hover.is_some() && !changed_rows(&self.last, &frame.rows).is_empty() {
            self.hover = None;
            self.hover_cache.clear();
        }
        self.last = frame.rows.clone();
        self.frame = frame;
    }

    /// Draw the Terminal at its own size with a margin around it (another
    /// device holds its input), or fill the Pane again.
    pub fn set_letterbox(&mut self, on: bool) {
        if self.letterbox != on {
            self.letterbox = on;
            self.margin.clear();
        }
    }

    /// Forget everything (another Terminal, a theme change, a new cell size).
    pub fn reset(&mut self) {
        for c in &self.caches {
            c.clear();
        }
        self.bg.clear();
        self.cursor.clear();
        self.hover = None;
        self.hover_cache.clear();
        self.last.clear();
    }

    /// Underline this link (Cmd+hover), or clear the underline.
    pub fn set_hover(&mut self, link: Option<Link>) {
        if link != self.hover {
            self.hover = link;
            self.hover_cache.clear();
        }
    }

    /// The link a Cmd+hover would find at a position inside the pane.
    fn link_under(&self, p: Point) -> Option<Link> {
        let (c, r) = pointer::cell_at(p.x, p.y, self.cell.0, self.cell.1);
        if c < 0 || r < 0 {
            return None;
        }
        self.frame.link_at(r as usize, c as u16)
    }

    pub fn set_cell(&mut self, cell: (f32, f32)) {
        if cell != self.cell {
            self.cell = cell;
            self.reset();
        }
    }

    /// A new font or size: the glyphs change, so every row redraws. The cell
    /// size follows through `set_cell`.
    pub fn set_font(&mut self, font: TermFont) {
        if font != self.font {
            self.font = font;
            self.reset();
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        if focused != self.focused {
            self.focused = focused;
            self.cursor.clear();
        }
    }

    #[cfg(test)]
    pub fn frame(&self) -> &Arc<Frame> {
        &self.frame
    }
}

impl Default for Pane {
    fn default() -> Self {
        Self::new()
    }
}

impl Pane {
    /// Route a pointer or modifier event: whether it's captured, and the
    /// message it produces. `update` turns this into a canvas `Action`.
    fn route(&self, state: &mut PaneState, event: canvas::Event, bounds: Rectangle, cursor: Cursor) -> (bool, Option<Message>) {
        const CAPTURED: bool = true;
        const IGNORED: bool = false;
        if let canvas::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) = event {
            state.mods = m;
            // Cmd going down or up over a link underlines it or not.
            let link = cursor.position_in(bounds).filter(|_| m.logo()).and_then(|p| self.link_under(p));
            if link != self.hover {
                return (IGNORED, Some(Message::Terminal(TerminalMessage::Hover(self.slot, link))));
            }
            return (IGNORED, None);
        }
        let canvas::Event::Mouse(ev) = event else {
            return (IGNORED, None);
        };
        let slot = self.slot;
        let send = |input: MouseInput| Some(Message::Terminal(TerminalMessage::Mouse(slot, input)));
        let at = |p: Point| {
            let (c, r) = pointer::cell_at(p.x - bounds.x, p.y - bounds.y, self.cell.0, self.cell.1);
            (c, r)
        };
        let mods = key_mods(state.mods);
        match ev {
            mouse::Event::ButtonPressed(b) => {
                let Some(p) = cursor.position_in(bounds) else {
                    return (IGNORED, None);
                };
                let Some(button) = map_button(b) else {
                    return (IGNORED, None);
                };
                // Cmd+click opens a link and does nothing else; a plain click never does.
                if b == mouse::Button::Left && state.mods.logo() {
                    if let Some(link) = self.link_under(p) {
                        return (
                            CAPTURED,
                            Some(Message::Terminal(TerminalMessage::OpenLink {
                                url: link.url,
                                explicit: link.explicit,
                            })),
                        );
                    }
                }
                state.pressed = true;
                let (col, row) = at(bounds.position() + iced::Vector::new(p.x, p.y));
                (
                    CAPTURED,
                    send(MouseInput { action: MouseAction::Press(button), col, row, mods }),
                )
            }
            mouse::Event::ButtonReleased(b) => {
                let Some(button) = map_button(b) else {
                    return (IGNORED, None);
                };
                if !std::mem::take(&mut state.pressed) {
                    return (IGNORED, None);
                }
                let (col, row) = cursor.position().map(at).unwrap_or(state.last_cell);
                (
                    CAPTURED,
                    send(MouseInput { action: MouseAction::Release(button), col, row, mods }),
                )
            }
            mouse::Event::CursorMoved { position } if state.mods.logo() && !state.pressed => {
                let inside = Point::new(position.x - bounds.x, position.y - bounds.y);
                let link = bounds.contains(position).then(|| self.link_under(inside)).flatten();
                if link != self.hover {
                    return (IGNORED, Some(Message::Terminal(TerminalMessage::Hover(slot, link))));
                }
                (IGNORED, None)
            }
            mouse::Event::CursorMoved { position } => {
                // Moves matter to a program tracking the mouse, and to a drag in
                // progress (a selection); send one per cell.
                if !(state.pressed || (self.frame.tracking && cursor.is_over(bounds))) {
                    return (IGNORED, None);
                }
                let cell = at(position);
                if cell == state.last_cell {
                    return (IGNORED, None);
                }
                state.last_cell = cell;
                (
                    IGNORED,
                    send(MouseInput { action: MouseAction::Move, col: cell.0, row: cell.1, mods }),
                )
            }
            mouse::Event::WheelScrolled { delta } => {
                let Some(p) = cursor.position_in(bounds) else {
                    return (IGNORED, None);
                };
                let (y, pixels) = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => (y, false),
                    mouse::ScrollDelta::Pixels { y, .. } => (y, true),
                };
                let (col, row) = pointer::cell_at(p.x, p.y, self.cell.0, self.cell.1);
                let rows = pointer::wheel_rows(y, pixels, self.cell.1);
                (
                    CAPTURED,
                    Some(Message::Terminal(TerminalMessage::Wheel(
                        slot,
                        WheelInput { rows, col, row, mods },
                    ))),
                )
            }
            _ => (IGNORED, None),
        }
    }
}

impl canvas::Program<Message> for Pane {
    type State = PaneState;

    fn update(
        &self,
        state: &mut PaneState,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<canvas::Action<Message>> {
        match self.route(state, event.clone(), bounds, cursor) {
            (false, None) => None,
            (true, None) => Some(canvas::Action::capture()),
            (false, Some(message)) => Some(canvas::Action::publish(message)),
            (true, Some(message)) => Some(canvas::Action::publish(message).and_capture()),
        }
    }

    fn draw(
        &self,
        _state: &PaneState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let (cw, ch) = self.cell;
        let f = &self.frame;
        let size = bounds.size();
        let mut out = Vec::with_capacity(f.rows.len() + 2);
        // While the window is translucent the panel body's base layer paints
        // this (see `view`); drawing it here too would stack two layers.
        if !t::translucent() {
            out.push(
                self.bg
                    .draw(renderer, size, |fr| fr.fill_rectangle(Point::ORIGIN, size, col(f.bg))),
            );
        }
        let base = Font::with_name(self.font.family);
        let font_size = self.font.size;
        for (y, data) in f.rows.iter().enumerate() {
            let Some(cache) = self.caches.get(y) else {
                break;
            };
            let py = y as f32 * ch;
            out.push(cache.draw(renderer, size, |fr| {
                for g in &data.bgs {
                    fr.fill_rectangle(
                        Point::new(g.col as f32 * cw, py),
                        Size::new(g.len as f32 * cw, ch),
                        col(g.color),
                    );
                }
                if let Some((from, to)) = data.selected {
                    fr.fill_rectangle(
                        Point::new(from as f32 * cw, py),
                        Size::new((to - from + 1) as f32 * cw, ch),
                        col(f.selection_bg),
                    );
                }
                for run in &data.runs {
                    draw_run(fr, run, base, font_size, cw, ch, py, None, f.bg);
                }
            }));
        }
        if self.letterbox {
            let grid = (f.cols as f32 * cw, f.rows.len() as f32 * ch);
            out.push(self.margin.draw(renderer, size, |fr| {
                for (x, y, w, h) in crate::host_client::holder::margins(grid, (size.width, size.height)) {
                    fr.fill_rectangle(Point::new(x, y), Size::new(w, h), Color::from_rgba(0.0, 0.0, 0.0, 0.45));
                }
                if grid.0 < size.width || grid.1 < size.height {
                    fr.stroke(
                        &canvas::Path::rectangle(Point::ORIGIN, Size::new(grid.0.min(size.width), grid.1.min(size.height))),
                        canvas::Stroke::default().with_color(t::border()).with_width(1.0),
                    );
                }
            }));
        }
        out.push(self.hover_cache.draw(renderer, size, |fr| {
            let Some(link) = &self.hover else {
                return;
            };
            for &(row, from, len) in &link.spans {
                fr.fill_rectangle(
                    Point::new(from as f32 * cw, row as f32 * ch + ch - 2.0),
                    Size::new(len as f32 * cw, 1.0),
                    col(f.fg),
                );
            }
        }));
        out.push(self.cursor.draw(renderer, size, |fr| {
            let Some(c) = f.cursor else {
                return;
            };
            let (px, py) = (c.x as f32 * cw, c.y as f32 * ch);
            let color = col(c.color);
            match (self.focused, c.shape) {
                (false, _) => fr.stroke(
                    &canvas::Path::rectangle(
                        Point::new(px + 0.5, py + 0.5),
                        Size::new(cw - 1.0, ch - 1.0),
                    ),
                    canvas::Stroke::default().with_color(color).with_width(1.0),
                ),
                (_, CursorShape::Bar) => {
                    fr.fill_rectangle(Point::new(px, py), Size::new(2.0, ch), color)
                }
                (_, CursorShape::Underline) => {
                    fr.fill_rectangle(Point::new(px, py + ch - 2.0), Size::new(cw, 2.0), color)
                }
                (_, CursorShape::Block) => {
                    fr.fill_rectangle(Point::new(px, py), Size::new(cw, ch), color);
                    // Redraw the covered character in the background colour.
                    let covered = f.rows.get(c.y as usize).and_then(|data| {
                        data.runs
                            .iter()
                            .find(|r| c.x >= r.col && c.x < r.col + r.cells)
                    });
                    if let Some(run) = covered {
                        let chr = if run.ascii {
                            run.text.chars().nth((c.x - run.col) as usize)
                        } else {
                            run.text.chars().next()
                        };
                        if let Some(chr) = chr {
                            let one = Run {
                                col: c.x,
                                text: chr.to_string(),
                                cells: 1,
                                ..run.clone()
                            };
                            draw_run(fr, &one, base, font_size, cw, ch, py, Some(f.bg), f.bg);
                        }
                    }
                }
            }
        }));
        out
    }

    fn mouse_interaction(&self, _s: &PaneState, bounds: Rectangle, cursor: Cursor) -> mouse::Interaction {
        if self.hover.is_some() && cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_run(
    fr: &mut canvas::Frame,
    run: &Run,
    base: Font,
    font_size: f32,
    cw: f32,
    ch: f32,
    py: f32,
    over: Option<Rgb>,
    bg: Rgb,
) {
    let x = run.col as f32 * cw;
    let mut c = col(over.unwrap_or(run.fg));
    if run.faint {
        let b = col(bg);
        c = Color::from_rgb((c.r + b.r) / 2.0, (c.g + b.g) / 2.0, (c.b + b.b) / 2.0);
    }
    let font = Font {
        weight: if run.bold { font::Weight::Bold } else { font::Weight::Normal },
        style: if run.italic { font::Style::Italic } else { font::Style::Normal },
        ..base
    };
    if !run.text.trim_end().is_empty() {
        fr.fill_text(Text {
            content: run.text.clone(),
            position: Point::new(x, py),
            color: c,
            size: Pixels(font_size),
            line_height: iced::widget::text::LineHeight::Absolute(Pixels(ch)),
            font,
            align_x: Horizontal::Left.into(),
            align_y: Vertical::Top,
            shaping: if run.ascii {
                iced::widget::text::Shaping::Basic
            } else {
                iced::widget::text::Shaping::Advanced
            },
            max_width: f32::INFINITY,
        });
    }
    let w = run.cells as f32 * cw;
    if run.underline {
        fr.fill_rectangle(Point::new(x, py + ch - 2.0), Size::new(w, 1.0), c);
    }
    if run.strike {
        fr.fill_rectangle(Point::new(x, py + ch / 2.0), Size::new(w, 1.0), c);
    }
}

/// Pixel size of one cell for the Terminal font: width of an "M", and a line
/// height of 1.25 em. Needs the font loaded, so call it after startup.
pub fn measure_cell(font: TermFont) -> (f32, f32) {
    type P = <Renderer as adv_text::Renderer>::Paragraph;
    let ch = font.line_height();
    let n = 100.0;
    let p = P::with_text(adv_text::Text {
        content: &"M".repeat(n as usize),
        bounds: Size::INFINITE,
        size: Pixels(font.size),
        line_height: iced::widget::text::LineHeight::Absolute(Pixels(ch)),
        font: Font::with_name(font.family),
        align_x: Horizontal::Left.into(),
        align_y: Vertical::Top,
        shaping: iced::widget::text::Shaping::Basic,
        wrapping: iced::widget::text::Wrapping::None,
    });
    (p.min_bounds().width / n, ch)
}

/// Everything the panel view needs, as plain borrowed data.
pub struct PanelView<'a> {
    /// Other Tabs' Terminals the strip's "Move in" list offers, by Tab.
    pub move_groups: Vec<MoveGroup>,
    /// The list is open.
    pub move_open: bool,
    /// The strip's menu (dock, folder, unsplit) is open.
    pub actions_open: bool,
    /// The panes and how they share the panel.
    pub tree: &'a PaneTree,
    /// One entry per pane of the tree, in tree order.
    pub slots: Vec<PaneView<'a>>,
    /// The team's Terminals, in strip order.
    pub items: Vec<StripItem>,
    /// Whether the menu's "Show Claude panel" row is offered.
    pub claude_panel: crate::palette_results::ClaudePanelCommand,
    /// The Claude panel's content, while it is open.
    pub claude_view: Option<crate::views::claude_panel::ClaudePanelView>,
    /// The Claude panel's width.
    pub claude_width: f32,
    /// The Tab has no Terminal in its strip.
    pub items_empty: bool,
    /// A line for the strip, such as an exited notice or a spawn error.
    pub note: Option<String>,
    /// The strip's starting folder and whose it is ("Project folder: api"),
    /// if one applies.
    pub dir_label: Option<String>,
    /// Whether the strip has its own folder to clear: false on a project's
    /// strip that uses the team's.
    pub can_clear_dir: bool,
    /// Why the folder button is disabled (a cross-team page), shown on hover.
    pub dir_blocked: Option<&'static str>,
    pub dock: Dock,
    /// Panel height docked at the bottom.
    pub height: f32,
    /// Panel width docked right.
    pub width: f32,
}

/// One pane of the panel.
pub struct PaneView<'a> {
    pub slot: usize,
    /// The canvas to draw, or `None` for an empty pane.
    pub pane: Option<&'a Pane>,
    /// Under 20x4 cells: say so instead of drawing.
    pub too_small: bool,
    /// For an empty pane: the team's Terminals no pane shows.
    pub offer: Vec<(TerminalId, String)>,
    /// The Terminal whose shell exited, to say so over its last screen.
    pub notice: Option<(TerminalId, PaneNotice)>,
    /// Badge text when another device holds the Terminal's input ("On iPhone").
    pub held: Option<String>,
    /// The git bar under the Terminal, when its shell is in a work tree.
    pub git: Option<GitBarView>,
}

/// The pixels the git bar takes under a Terminal (the grid allows for it).
pub const GIT_BAR_HEIGHT: f32 = 22.0;

/// What a pane's git bar shows (JRST-616).
pub struct GitBarView {
    /// The work tree's top folder, or the shell's folder outside one: its
    /// name leads the bar, so a Terminal moved in from another Tab still
    /// says which project it is in.
    pub folder: std::path::PathBuf,
    /// What git said; `None` outside a work tree or before the first read.
    pub status: Option<GitSummary>,
    /// The changed files, for the list the counts open. `None` for a Host
    /// Terminal (JRST-832): the Host sends counts only, so no list.
    pub files: Option<Arc<GitStatus>>,
    /// The issue the branch name points at.
    pub issue: Option<BranchIssue>,
    /// Its file list is open.
    pub files_open: bool,
    /// The Terminal's team as (id, identifier): a chip at the bar's start
    /// takes the Tab back to that team's board. `None` for a teamless Terminal.
    pub team: Option<(String, String)>,
}

/// What the git bar draws: the same for a local read and a Host event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSummary {
    pub head: Option<Head>,
    pub ahead_behind: Option<(u32, u32)>,
    pub conflicted: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    /// "Rebasing", "Merging", ... while git is mid-operation.
    pub operation: Option<String>,
}

impl GitSummary {
    pub fn from_status(s: &GitStatus) -> Self {
        Self {
            head: s.head.clone(),
            ahead_behind: s.ahead_behind,
            conflicted: s.conflicted.len(),
            staged: s.staged.len(),
            modified: s.modified.len(),
            untracked: s.untracked.len(),
            operation: s.operation.map(|o| o.label().to_string()),
        }
    }

    /// From the Host's `Event::Git` (JRST-832): no git runs in the app.
    pub fn from_host(b: &jait_proto::control::GitBar) -> Self {
        let head = match (&b.branch, &b.commit) {
            (Some(branch), _) => Some(Head::Branch(branch.clone())),
            (None, commit) => Some(Head::Detached(commit.clone())),
        };
        Self {
            head,
            ahead_behind: match (b.ahead, b.behind) {
                (None, None) => None,
                (a, b) => Some((a.unwrap_or(0), b.unwrap_or(0))),
            },
            conflicted: b.conflicted as usize,
            staged: b.staged as usize,
            modified: b.modified as usize,
            untracked: b.untracked as usize,
            operation: b.operation.clone(),
        }
    }

    pub fn is_clean(&self) -> bool {
        self.staged + self.modified + self.untracked + self.conflicted == 0
    }
}

/// One other Tab's Terminals, in the "Move in" list.
pub struct MoveGroup {
    pub title: String,
    pub items: Vec<MoveItem>,
}

pub struct MoveItem {
    pub id: TerminalId,
    pub name: String,
    /// A program is running in it: marked "Busy".
    pub busy: bool,
    pub exited: bool,
}

/// The "Move in" list: Terminals of other Tabs grouped by Tab; a click moves one here.
fn move_menu<'a>(groups: Vec<MoveGroup>) -> Element<'a, Message> {
    let mut list = column![].spacing(2).padding([6, 10]);
    for g in groups {
        list = list.push(text(g.title).size(11).color(t::text_muted()));
        for item in g.items {
            let mut label = item.name;
            if item.exited {
                label.push_str(" (exited)");
            }
            let mut line = row![text(label).size(12)].spacing(8).align_y(iced::Alignment::Center);
            if item.busy {
                line = line.push(text("Busy").size(11).color(t::warning()));
            }
            list = list.push(
                button(line)
                    .padding([2, 8])
                    .on_press(Message::Terminal(TerminalMessage::MoveHere(item.id)))
                    .style(button::text),
            );
        }
    }
    container(crate::views::scrollbar::scrollable(list).width(Length::Fill))
        .max_height(160)
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::base(t::bg_menu()))),
            border: iced::Border { color: t::border(), width: 1.0, radius: 0.0.into() },
            ..Default::default()
        })
        .into()
}

/// One Terminal in the strip.
pub struct StripItem {
    /// The Terminal the entry is named after: choosing it shows its group,
    /// and renaming the entry renames it.
    pub id: TerminalId,
    /// The Terminal the close button closes: the group's focused one.
    pub close: TerminalId,
    pub name: String,
    /// The Terminal the pane is showing.
    pub active: bool,
    pub exited: bool,
    /// What its program is waiting on the person for, shown as a dot.
    pub need: Option<crate::terminal::Need>,
    /// Its chip is being dragged: it shows dimmed.
    pub dragging: bool,
    /// The text being typed while this Terminal is renamed.
    pub editing: Option<String>,
}

/// An ask-first dialog for closing a busy Terminal or quitting with one.
pub fn confirm_modal<'a>(
    title: &'a str,
    body: String,
    confirm_label: &'a str,
    confirm: Message,
) -> Element<'a, Message> {
    confirm_modal_with(title, body, confirm_label, confirm, "Cancel", Message::CloseModal)
}

/// [`confirm_modal`] with its own label and message for the dismiss button.
pub fn confirm_modal_with<'a>(
    title: &'a str,
    body: String,
    confirm_label: &'a str,
    confirm: Message,
    cancel_label: &'a str,
    cancel: Message,
) -> Element<'a, Message> {
    let content = column![]
        .spacing(16)
        .push(text(title).size(18).color(t::text_primary()))
        .push(text(body).size(14).color(t::text_secondary()))
        .push(
            row![]
                .spacing(8)
                .push(
                    button(text(confirm_label).size(14).color(Color::WHITE))
                        .on_press(confirm)
                        .padding([8, 24])
                        .style(|_theme: &Theme, _status| button::Style {
                            background: Some(iced::Background::Color(t::danger())),
                            text_color: Color::WHITE,
                            border: iced::Border { radius: 4.0.into(), ..Default::default() },
                            ..Default::default()
                        }),
                )
                .push(
                    button(text(cancel_label).size(14))
                        .on_press(cancel)
                        .padding([8, 24])
                        .style(button::secondary),
                ),
        );
    let card = container(content).padding(28).style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_modal())),
        border: iced::Border { color: t::border(), width: 1.0, radius: 8.0.into() },
        ..Default::default()
    });
    crate::views::util::modal_backdrop(card)
        .into()
}

const RENAME_KEY: &str = "terminal-rename";

pub fn rename_input_id() -> iced::widget::Id {
    crate::undo_input::id(RENAME_KEY)
}

/// A pin, drawn at the strip button's end when the pane is pinned.
pub(crate) const ICON_PIN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2.5l4 4-2 .5-2.5 2.5.5 2.5-1 1-2.5-2.5-3.5 3.5M6.5 4.5l-1 1 5 5"/></svg>"##;

fn strip_button<'a>(item: StripItem) -> Element<'a, Message> {
    if let Some(draft) = item.editing {
        return crate::undo_input::text_input(RENAME_KEY, "Name", &draft, |s| {
            Message::Terminal(TerminalMessage::RenameInput(s))
        })
            .size(12)
            .width(140)
            .padding([1, 6])
            .on_submit(Message::Terminal(TerminalMessage::RenameSubmit))
            .into();
    }
    let label = if item.exited { format!("{} (exited)", item.name) } else { item.name };
    let (active, id, dim) = (item.active, item.id, if item.dragging { CHIP_DIMMED } else { 1.0 });
    let color = if active { t::text_primary() } else { t::text_secondary() };
    let content = row![text(label).size(12).color(fade(color, dim))]
        .push(item.need.map(attention_dot))
        .spacing(6)
        .align_y(iced::Alignment::Center);
    // The chip's press is ours, not a button's: released under the drag
    // threshold it is the click it used to be (`ChipEnd`: choosing the
    // Terminal already shown renames it), past it a drag of the Terminal.
    let chip = container(content).padding([2, 8]).style(move |_theme: &Theme| container::Style {
        background: active.then(|| iced::Background::Color(fade(t::bg_card_focused(), dim))),
        border: iced::Border { radius: 4.0.into(), ..Default::default() },
        ..Default::default()
    });
    iced::widget::mouse_area(chip)
        .on_press(Message::Terminal(TerminalMessage::ChipPress(id, active)))
        // Also ends the press here: the release subscription only starts
        // once the press is handled, so a quick click's release can arrive
        // before it and leave the chip held. A second `ChipEnd` is a no-op.
        .on_release(Message::Terminal(TerminalMessage::ChipEnd))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

/// How much of itself the source chip keeps while it is dragged.
const CHIP_DIMMED: f32 = 0.35;

fn fade(c: Color, by: f32) -> Color {
    Color { a: c.a * by, ..c }
}

/// What to draw over the Pane a dragged chip is over: `rect` is the Pane in
/// window pixels.
pub struct DropPreview {
    pub rect: crate::window_arrangement::Rect,
    pub zone: crate::terminal::pane_tree::DropZone,
    pub verdict: Result<crate::terminal::pane_tree::DropKind, crate::terminal::pane_tree::DropRefusal>,
}

/// The dashed accent outline of a centre drop.
struct DashedOutline;

impl canvas::Program<Message> for DashedOutline {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let outline = canvas::Path::rounded_rectangle(
            Point::new(1.0, 1.0),
            Size::new(bounds.width - 2.0, bounds.height - 2.0),
            8.0.into(),
        );
        let mut stroke = canvas::Stroke::default().with_color(t::accent()).with_width(2.0);
        stroke.line_dash = canvas::LineDash { segments: &[6.0, 4.0], offset: 0 };
        frame.stroke(&outline, stroke);
        vec![frame.into_geometry()]
    }
}

/// The preview over the Pane under a dragged chip: a dashed outline with
/// "Swap" / "Show here" for a centre drop, a 3px glowing accent line outside
/// the edge for a split, and a red tint with the reason when it is refused.
pub fn drop_preview<'a>(p: DropPreview) -> Element<'a, Message> {
    use crate::terminal::pane_tree::{DropZone, Edge};
    let r = p.rect;
    let placed = |x: f32, y: f32, w: f32, h: f32, inner: Element<'a, Message>| -> Element<'a, Message> {
        container(container(inner).width(Length::Fixed(w)).height(Length::Fixed(h)))
            .padding(iced::Padding { top: y, left: x, right: 0.0, bottom: 0.0 })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };
    let label = |s: String, color: Color| -> Element<'a, Message> {
        container(text(s).size(12).color(color)).center_x(Length::Fill).center_y(Length::Fill).into()
    };
    // The half of the Pane an edge drop would take.
    let half = |edge: Edge| match edge {
        Edge::Left => (r.x, r.y, r.w / 2.0, r.h),
        Edge::Right => (r.x + r.w / 2.0, r.y, r.w / 2.0, r.h),
        Edge::Top => (r.x, r.y, r.w, r.h / 2.0),
        Edge::Bottom => (r.x, r.y + r.h / 2.0, r.w, r.h / 2.0),
    };
    match (p.verdict, p.zone) {
        (Err(why), zone) => {
            let (x, y, w, h) = match zone {
                DropZone::Centre => (r.x, r.y, r.w, r.h),
                DropZone::Edge(e) => half(e),
            };
            let tint = container(label(why.reason().to_string(), t::text_primary()))
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_theme: &Theme| container::Style {
                    background: Some(iced::Background::Color(fade(t::danger(), 0.25))),
                    border: iced::Border { radius: 8.0.into(), width: 1.0, color: t::danger() },
                    ..Default::default()
                });
            placed(x, y, w, h, tint.into())
        }
        (Ok(kind), DropZone::Centre) => {
            let outline = Canvas::new(DashedOutline).width(Length::Fill).height(Length::Fill);
            let body = iced::widget::stack![outline, label(kind.label().to_string(), t::accent())];
            placed(r.x, r.y, r.w, r.h, body.into())
        }
        (Ok(_), DropZone::Edge(edge)) => {
            const LINE: f32 = 3.0;
            let (x, y, w, h) = match edge {
                Edge::Left => (r.x - LINE, r.y, LINE, r.h),
                Edge::Right => (r.x + r.w, r.y, LINE, r.h),
                Edge::Top => (r.x, r.y - LINE, r.w, LINE),
                Edge::Bottom => (r.x, r.y + r.h, r.w, LINE),
            };
            let line = container(iced::widget::Space::new()).width(Length::Fill).height(Length::Fill).style(
                |_theme: &Theme| container::Style {
                    background: Some(iced::Background::Color(t::accent())),
                    shadow: iced::Shadow {
                        color: fade(t::accent(), 0.8),
                        offset: iced::Vector::new(0.0, 0.0),
                        blur_radius: 8.0,
                    },
                    ..Default::default()
                },
            );
            placed(x, y, w, h, line.into())
        }
    }
}

/// The chip ghost that follows the pointer during a chip drag.
/// `alpha` is 1 while dragged and falls to 0 as a cancelled drag's ghost fades.
pub fn chip_ghost<'a>(name: String, x: f32, y: f32, alpha: f32) -> Element<'a, Message> {
    let label = container(text(name).size(12).color(fade(t::text_primary(), alpha)))
        .padding([2, 8])
        .style(move |_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(fade(t::bg_card_focused(), alpha))),
            border: iced::Border { radius: 4.0.into(), width: 1.0, color: fade(t::accent(), alpha) },
            ..Default::default()
        });
    container(label)
        .padding(iced::Padding { top: y + 12.0, left: x + 12.0, right: 0.0, bottom: 0.0 })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Diameter of the attention dot.
const DOT: f32 = 7.0;

/// The dot a Terminal, a Tab or a team row shows while a Terminal's program
/// waits on the person: the warning color when it is blocked or failed, the
/// accent color when it finished or asked for a look.
pub fn attention_dot<'a>(need: crate::terminal::Need) -> Element<'a, Message> {
    let color = match need {
        crate::terminal::Need::Error => t::danger(),
        n if n.urgent() => t::warning(),
        _ => t::accent(),
    };
    container(iced::widget::Space::new().width(DOT).height(DOT))
        .style(move |_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(color)),
            border: iced::Border { radius: (DOT / 2.0).into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

/// "On iPhone": top right of a Pane whose Terminal another device holds.
fn held_badge<'a>(label: String) -> Element<'a, Message> {
    let chip = container(text(label).size(11).color(t::text_primary()))
        .padding([2, 8])
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_menu())),
            border: iced::Border { color: t::accent(), width: 1.0, radius: 4.0.into() },
            ..Default::default()
        });
    container(chip).padding(6).align_right(Length::Fill).width(Length::Fill).height(Length::Fill).into()
}

/// "Shell exited" over the bottom of the last screen, with Restart and Close.
fn exited_bar<'a>(id: TerminalId, kind: PaneNotice) -> Element<'a, Message> {
    let (message, restart) = match kind {
        PaneNotice::Exited => ("Shell exited", true),
        PaneNotice::HostCrashed => (crate::host_client::ended::MESSAGE, true),
        PaneNotice::Dead => ("This Terminal stopped working. Close it and open a new one", false),
    };
    let mut actions = row![text(message).size(12).color(t::text_primary())]
        .spacing(10)
        .align_y(iced::Alignment::Center);
    if restart {
        actions = actions.push(
            button(text("Restart").size(12))
                .padding([2, 10])
                .on_press(Message::Terminal(TerminalMessage::Restart(id)))
                .style(button::secondary),
        );
    }
    actions = actions.push(
        button(text("Close").size(12))
            .padding([2, 10])
            .on_press(Message::Terminal(TerminalMessage::CloseConfirmed(id)))
            .style(button::secondary),
    );
    let bar = container(actions)
    .padding([6, 12])
    .width(Length::Fill)
    .style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_menu())),
        border: iced::Border { color: t::border(), width: 1.0, radius: 0.0.into() },
        ..Default::default()
    });
    container(bar).align_bottom(Length::Fill).width(Length::Fill).height(Length::Fill).into()
}

const ICON_BRANCH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round"><circle cx="4.5" cy="3.5" r="1.6"/><circle cx="4.5" cy="12.5" r="1.6"/><circle cx="11.5" cy="5" r="1.6"/><path d="M4.5 5.1v5.8M11.5 6.6c0 3-7 2-7 4.3"/></svg>"##;

const ICON_BOARD: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linejoin="round"><rect x="1.8" y="2.5" width="12.4" height="11" rx="1.2"/><path d="M6 2.5v11M10 2.5v11"/></svg>"##;

/// Width of the git bar's file list.
const GIT_FILES_W: f32 = 380.0;
/// Most files one group of the file list shows.
const GIT_FILES_MAX: usize = 200;

const ICON_FOLDER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linejoin="round"><path d="M1.8 4.2c0-.7.5-1.2 1.2-1.2h3l1.5 1.6h5.5c.7 0 1.2.5 1.2 1.2v6.2c0 .7-.5 1.2-1.2 1.2H3c-.7 0-1.2-.5-1.2-1.2z"/></svg>"##;

/// `path` with the home folder written `~`.
fn tilde_path(path: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(std::path::Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The line under a Terminal in a work tree: the repo's folder, branch, ahead/behind, an
/// operation in progress, the issue the branch names, and the change counts,
/// which open the file list.
fn git_bar<'a>(slot: usize, g: GitBarView) -> Element<'a, Message> {
    let mut left = row![].spacing(8).align_y(iced::Alignment::Center);
    if let Some((team_id, ident)) = g.team.clone() {
        let chip = button(
            row![strip_icon_sized(ICON_BOARD, t::text_secondary(), 11.0), text(ident.clone()).size(11).color(t::text_secondary())]
                .spacing(4)
                .align_y(iced::Alignment::Center),
        )
        .padding([1, 6])
        .on_press(Message::Terminal(TerminalMessage::OpenTeam(team_id)))
        .style(|_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(if matches!(status, button::Status::Hovered) {
                t::bg_card_focused()
            } else {
                t::bg_menu()
            })),
            border: iced::Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        });
        left = left.push(hint(chip, format!("Go to {ident}")));
    }
    {
        // `/` has no file name; say it as the path does.
        let name = g.folder.file_name().map_or_else(|| tilde_path(&g.folder), |n| n.to_string_lossy().into_owned());
        let repo = row![
            strip_icon_sized(ICON_FOLDER, t::text_primary(), 12.0),
            text(name)
                .size(12)
                .color(t::text_primary())
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(4)
        .align_y(iced::Alignment::Center);
        left = left.push(hint(repo, tilde_path(&g.folder)));
    }
    let Some(s) = g.status.clone() else {
        return container(left)
            .padding([0, 4])
            .height(GIT_BAR_HEIGHT)
            .center_y(GIT_BAR_HEIGHT)
            .width(Length::Fill)
            .clip(true)
            .into();
    };
    let s = &s;
    let (head, head_color) = match &s.head {
        Some(Head::Branch(b)) => (b.clone(), t::text_secondary()),
        Some(Head::Detached(Some(oid))) => (format!("detached at {oid}"), t::warning()),
        Some(Head::Detached(None)) | None => ("detached".to_string(), t::warning()),
    };
    left = left.push(
        row![strip_icon_sized(ICON_BRANCH, head_color, 12.0), text(head).size(12).color(head_color).wrapping(iced::widget::text::Wrapping::None)]
            .spacing(4)
            .align_y(iced::Alignment::Center),
    );
    if let Some((ahead, behind)) = s.ahead_behind {
        let mut ab = Vec::new();
        if ahead > 0 {
            ab.push(format!("\u{2191}{ahead}"));
        }
        if behind > 0 {
            ab.push(format!("\u{2193}{behind}"));
        }
        if !ab.is_empty() {
            left = left.push(text(ab.join(" ")).size(11).color(t::text_muted()));
        }
    }
    if let Some(op) = s.operation.clone() {
        left = left.push(text(op).size(11).color(t::warning()));
    }
    if let Some(issue) = g.issue.clone() {
        let label = issue.label.clone();
        let chip = button(text(label).size(11).color(t::accent()))
            .padding([1, 6])
            .on_press(Message::Terminal(TerminalMessage::OpenIssueRef { team_id: issue.team_id, number: issue.number }))
            .style(|_theme: &Theme, status| button::Style {
                background: Some(iced::Background::Color(if matches!(status, button::Status::Hovered) {
                    t::bg_card_focused()
                } else {
                    t::bg_menu()
                })),
                border: iced::Border { radius: 4.0.into(), ..Default::default() },
                ..Default::default()
            });
        left = left.push(hint(chip, "Open issue"));
    }

    let mut counts = row![].spacing(8).align_y(iced::Alignment::Center);
    let parts = [
        (s.conflicted, "conflicted", t::danger()),
        (s.staged, "staged", t::priority_low()),
        (s.modified, "modified", t::warning()),
        (s.untracked, "untracked", t::text_muted()),
    ];
    for (n, label, color) in parts {
        if n > 0 {
            counts = counts.push(text(format!("{n} {label}")).size(11).color(color));
        }
    }
    if s.is_clean() {
        counts = counts.push(text("clean").size(11).color(t::text_muted()));
    }
    let open = g.files_open;
    let anchor = button(counts)
        .padding([1, 6])
        .on_press_maybe(
            (!s.is_clean() && g.files.is_some()).then_some(Message::Terminal(TerminalMessage::ToggleGitFiles(slot))),
        )
        .style(icon_button_style(open));
    let files = g.files.as_deref().filter(|_| open && !s.is_clean()).map(git_files);
    let counts = dropdown(anchor, files, GIT_FILES_W, Message::Terminal(TerminalMessage::CloseGitFiles));

    let left = crate::views::scrollbar::with_direction(
        left,
        scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(0).scroller_width(0)),
    )
    .width(Length::Fill);
    container(row![left, counts].spacing(8).align_y(iced::Alignment::Center))
        .padding([0, 4])
        .height(GIT_BAR_HEIGHT)
        .center_y(GIT_BAR_HEIGHT)
        .width(Length::Fill)
        .into()
}

/// The git bar's file list: conflicts, staged, modified, untracked, each file
/// with its change letter and line counts.
fn git_files<'a>(s: &GitStatus) -> Element<'a, Message> {
    let mut list = column![].spacing(2);
    let groups: [(&str, &[FileChange], Color); 4] = [
        ("Conflicts", &s.conflicted, t::danger()),
        ("Staged", &s.staged, t::priority_low()),
        ("Modified", &s.modified, t::warning()),
        ("Untracked", &s.untracked, t::text_muted()),
    ];
    for (title, files, color) in groups {
        if files.is_empty() {
            continue;
        }
        list = list.push(
            container(text(format!("{title} ({})", files.len())).size(11).color(t::text_muted())).padding([4, 6]),
        );
        for f in files.iter().take(GIT_FILES_MAX) {
            let letter = f.change.map_or(if title == "Conflicts" { "U" } else { "?" }, |c| c.letter());
            let mut line = row![
                text(letter).size(11).color(color).width(Length::Fixed(12.0)),
                text(f.path.clone())
                    .size(12)
                    .color(t::text_primary())
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center);
            if let Some((added, deleted)) = f.lines {
                line = line
                    .push(text(format!("+{added}")).size(11).color(t::priority_low()))
                    .push(text(format!("\u{2212}{deleted}")).size(11).color(t::danger()));
            }
            list = list.push(container(line).padding([1, 6]));
        }
        if files.len() > GIT_FILES_MAX {
            list = list.push(
                container(text(format!("and {} more", files.len() - GIT_FILES_MAX)).size(11).color(t::text_muted()))
                    .padding([1, 6]),
            );
        }
    }
    let list = crate::views::scrollbar::scrollable(list.padding(4)).height(Length::Shrink);
    container(container(list).max_height(320.0))
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::base(t::bg_menu()))),
            border: iced::Border { color: t::border(), width: 1.0, radius: 6.0.into() },
            shadow: iced::Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                offset: iced::Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            ..Default::default()
        })
        .into()
}

/// One pane: its canvas (with the exited bar over it), or the picker for an
/// empty pane, as a rounded panel of its own.
fn pane_body<'a>(pv: PaneView<'a>) -> Element<'a, Message> {
    let slot = pv.slot;
    let inner: Element<'a, Message> = match pv.pane {
        Some(_) if pv.too_small => container(text("Too small").size(12).color(t::text_muted()))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into(),
        Some(pane) => {
            let canvas = Canvas::new(pane).width(Length::Fill).height(Length::Fill);
            let mut term: Element<'a, Message> = match pv.notice {
                Some((id, kind)) => iced::widget::stack![canvas, exited_bar(id, kind)].into(),
                None => canvas.into(),
            };
            if let Some(label) = pv.held {
                term = iced::widget::stack![term, held_badge(label)].into();
            }
            match pv.git {
                Some(git) => column![term, git_bar(slot, git)].into(),
                None => term,
            }
        }
        None => {
            let mut picks = column![].spacing(6).align_x(iced::Alignment::Center);
            for (id, name) in pv.offer {
                picks = picks.push(
                    button(text(name).size(13))
                        .padding([6, 14])
                        .on_press(Message::Terminal(TerminalMessage::Pick(slot, id)))
                        .style(button::secondary),
                );
            }
            picks = picks.push(
                button(text("New Terminal").size(13))
                    .padding([6, 14])
                    .on_press(Message::Terminal(TerminalMessage::NewIn(slot))),
            );
            container(picks).center_x(Length::Fill).center_y(Length::Fill).into()
        }
    };
    // Each pane is a rounded panel of its own, the Terminal inset so its text
    // clears the corners (the grid size allows for it: `pane_content`). Its
    // base layer sits under the Terminal, which skips its own background
    // while the window is translucent. The strip's pill marks the focused
    // pane's Terminal, so the panel itself has no focus outline.
    let inner = container(inner)
        .padding(crate::terminal::panel::PANE_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::base(t::bg_primary()))),
            ..Default::default()
        });
    crate::views::panel_card::card(inner, Length::Fill, Length::Fill)
}

pub fn view<'a>(p: PanelView<'a>) -> Element<'a, Message> {
    // The Terminals (and the note) scroll sideways when they don't fit; the
    // controls after them stay put. A press on empty strip still starts the
    // height drag below, and the buttons capture their own presses.
    let mut names = row![].spacing(6).align_y(iced::Alignment::Center);
    for item in p.items {
        let id = item.close;
        let editing = item.editing.is_some();
        names = names.push(strip_button(item));
        if !editing {
            names = names.push(
                button(text("\u{00d7}").size(13))
                    .padding([0, 4])
                    .on_press(Message::Terminal(TerminalMessage::Close(id)))
                    .style(button::text),
            );
        }
    }
    if let Some(note) = p.note {
        names = names.push(text(note).size(12).color(t::text_muted()));
    }
    let names = crate::views::scrollbar::with_direction(
        names,
        scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(3).scroller_width(3).margin(0),
        ),
    )
    .width(Length::Fill);
    let mut strip = row![grip(), names].spacing(6).align_y(iced::Alignment::Center);
    strip = strip.push(
        button(text("+").size(13))
            .padding([0, 8])
            .on_press(Message::Terminal(TerminalMessage::New))
            .style(button::text),
    );
    if !p.move_groups.is_empty() {
        let on = p.move_open;
        strip = strip.push(
            button(text("Move in").size(11))
                .padding([2, 8])
                .on_press(Message::Terminal(TerminalMessage::ToggleMoveMenu))
                .style(move |_theme: &Theme, _status| button::Style {
                    background: on.then(|| iced::Background::Color(t::bg_card_focused())),
                    text_color: if on { t::text_primary() } else { t::text_secondary() },
                    border: iced::Border { radius: 4.0.into(), ..Default::default() },
                    ..Default::default()
                }),
        );
    }
    let menu = (p.move_open && !p.move_groups.is_empty()).then(|| move_menu(p.move_groups));
    // VS Code's split: one more pane, with a new Terminal in it. Docked
    // right the panes stack, so the icon divides across.
    let can_split = p.tree.can_split();
    let split_icon = match p.dock {
        Dock::Bottom => ICON_SPLIT_COLUMNS,
        Dock::Left | Dock::Right => ICON_SPLIT_ROWS,
    };
    let split = button(strip_icon(split_icon, if can_split { t::text_secondary() } else { t::text_muted() }))
        .padding([3, 5])
        .on_press_maybe(can_split.then_some(Message::Terminal(TerminalMessage::Split)))
        .style(icon_button_style(false));
    strip = strip.push(hint(split, if can_split { "Split Terminal" } else { "Four panes is the most" }));
    // Claude panel toggle: shaded while open, outlined while closed. Not
    // offered without a scope (`Hidden`).
    if let Some((icon, tip)) = claude_toggle(p.claude_panel) {
        let toggle = button(strip_icon(icon, t::text_secondary()))
            .padding([3, 5])
            .on_press(Message::Terminal(TerminalMessage::ToggleClaudePanel))
            .style(icon_button_style(false));
        strip = strip.push(hint(toggle, tip));
    }
    // Everything else lives in the menu: dock side, folder, unsplit.
    let open = p.actions_open;
    let anchor = button(strip_icon(ICON_MENU, t::text_secondary()))
        .padding([3, 5])
        .on_press(Message::Terminal(TerminalMessage::ToggleActionsMenu))
        .style(icon_button_style(open));
    let actions = open.then(|| {
        actions_menu(p.dock, p.tree.pane_count() > 1, p.claude_panel, p.dir_label, p.dir_blocked, p.can_clear_dir)
    });
    strip = strip.push(dropdown(anchor, actions, ACTIONS_MENU_W, Message::Terminal(TerminalMessage::CloseActionsMenu)));
    // Hide the panel, as Cmd+J does. Every Terminal keeps running.
    let hide = button(strip_icon(ICON_CLOSE, t::text_secondary()))
        .padding([3, 5])
        .on_press(Message::Terminal(TerminalMessage::Hide))
        .style(icon_button_style(false));
    strip = strip.push(hint(hide, "Hide panel (Cmd+J)"));
    let strip = container(strip)
        .padding([0, 10])
        .height(STRIP_HEIGHT)
        .center_y(STRIP_HEIGHT)
        .width(Length::Fill)
        // On the window background, above the panes' panels.
        ;

    // Docked at the bottom, dragging the strip resizes the panel (JRST-397).
    // Docked right, the left edge does.
    let strip: Element<'a, Message> = match p.dock {
        Dock::Bottom => iced::widget::mouse_area(strip)
            .on_press(Message::Terminal(TerminalMessage::DragStart))
            .interaction(mouse::Interaction::ResizingVertically)
            .into(),
        Dock::Left | Dock::Right => strip.into(),
    };

    // Panes take their share of the panel by weight; the gaps between them
    // are dividers that a drag moves (`SplitDragStart`).
    let grid = tree_view(&p.tree.root, &mut Vec::new(), p.dock, &mut p.slots.into_iter());
    let grid = column![].width(Length::Fill).height(Length::Fill).push(menu).push(grid);
    // The Claude panel is a full-height column right of the strip and Panes.
    // With no Terminal in the Tab it is all the panel shows, under the strip.
    let claude_width = p.claude_width;
    let no_terminals = p.items_empty;
    let claude = p.claude_view.map(|view| claude_column(view, claude_width, !no_terminals));
    let (grid, claude): (Element<'a, Message>, Option<Element<'a, Message>>) = match claude {
        Some(c) if no_terminals => (c, None),
        other => (grid.into(), other),
    };
    match p.dock {
        Dock::Bottom => {
            let content = column![strip, grid].width(Length::Fill).height(Length::Fill);
            let sides: Element<'a, Message> = match claude {
                Some(c) => row![content, c].into(),
                None => content.into(),
            };
            container(sides).width(Length::Fill).height(Length::Fixed(p.height)).into()
        }
        Dock::Left | Dock::Right => {
            // Pane sizes come from the body as laid out: its height depends on
            // the bars above it, which the Terminal state doesn't know.
            let body = crate::views::measure::measure(grid, |size| {
                Message::Terminal(TerminalMessage::BodySize(size))
            });
            // The handle is the gap on the panel's page-facing edge.
            let handle = crate::views::panel_card::sash(
                crate::views::panel_card::SashAxis::Vertical,
                HANDLE_WIDTH,
                Message::Terminal(TerminalMessage::DragStart),
                None,
            );
            let content = column![strip, body].width(Length::Fill).height(Length::Fill);
            let content: Element<'a, Message> = match claude {
                Some(c) => row![content, c].into(),
                None => content.into(),
            };
            let sides: Element<'a, Message> = if p.dock == Dock::Left { row![content, handle].into() } else { row![handle, content].into() };
            container(sides)
                .width(Length::Fixed(p.width))
                .height(Length::Fill)
                .into()
        }
    }
}

/// The Claude panel as a rounded panel of its own: a full-height column of
/// `width` right of the strip and Panes.
/// With `resizable`, a divider on its left edge (inside `width`) drags the
/// width and a double click resets it.
fn claude_column<'a>(
    view: crate::views::claude_panel::ClaudePanelView,
    width: f32,
    resizable: bool,
) -> Element<'a, Message> {
    let inner = container(crate::views::claude_panel::body(view))
        .padding(crate::terminal::panel::PANE_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::base(t::bg_primary()))),
            ..Default::default()
        });
    if !resizable {
        return crate::views::panel_card::card(inner, Length::Fixed(width), Length::Fill);
    }
    let divider = crate::views::panel_card::sash(
        crate::views::panel_card::SashAxis::Vertical,
        HANDLE_WIDTH,
        Message::Terminal(TerminalMessage::ClaudeDragStart),
        Some(Message::Terminal(TerminalMessage::ResetClaudeWidth)),
    );
    let card = crate::views::panel_card::card(inner, Length::Fixed((width - HANDLE_WIDTH).max(0.0)), Length::Fill);
    row![divider, card].into()
}

/// The strip's grip, the only handle that moves the panel. Its press is its
/// own: the strip's resize drag and the Terminal never see it.
fn grip<'a>() -> Element<'a, Message> {
    let dots = container(text("\u{22ee}\u{22ee}").size(13).color(t::text_muted()))
        .padding([2, 4])
        .style(|_theme: &Theme| container::Style {
            border: iced::Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        });
    iced::widget::mouse_area(dots)
        .on_press(Message::Terminal(TerminalMessage::GripPress))
        // See `strip_button`: a quick click's release can beat the release
        // subscription. A second `GripEnd` is a no-op.
        .on_release(Message::Terminal(TerminalMessage::GripEnd))
        .interaction(mouse::Interaction::Grab)
        .into()
}

/// The small "Terminal panel" label that follows the pointer during a move.
pub fn move_ghost<'a>(x: f32, y: f32) -> Element<'a, Message> {
    let label = container(text("Terminal panel").size(12).color(t::text_primary()))
        .padding([2, 8])
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_card_focused())),
            border: iced::Border { radius: 4.0.into(), width: 1.0, color: t::text_muted() },
            ..Default::default()
        });
    container(label)
        .padding(iced::Padding { top: y + 12.0, left: x + 12.0, right: 0.0, bottom: 0.0 })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

const ICON_SPLIT_COLUMNS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.2"><rect x="1.6" y="2.6" width="12.8" height="10.8" rx="2"/><path d="M8 2.6v10.8"/></svg>"##;
const ICON_SPLIT_ROWS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.2"><rect x="1.6" y="2.6" width="12.8" height="10.8" rx="2"/><path d="M1.6 8h12.8"/></svg>"##;
const ICON_CLOSE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round"><path d="M4 4l8 8M12 4l-8 8"/></svg>"##;
/// The side-panel toggle: a rounded frame with a divider near the right edge.
pub(crate) const ICON_CLAUDE_PANEL_OUTLINE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.2" stroke-linejoin="round"><rect x="1.6" y="2.6" width="12.8" height="10.8" rx="2"/><path d="M10 2.6v10.8"/></svg>"##;
/// The same frame with its right part shaded (the panel is open).
pub(crate) const ICON_CLAUDE_PANEL_FILLED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.2" stroke-linejoin="round"><rect x="1.6" y="2.6" width="12.8" height="10.8" rx="2"/><path d="M10 2.6h2.4a2 2 0 0 1 2 2v6.8a2 2 0 0 1-2 2H10z" fill="#000"/></svg>"##;
const ICON_MENU: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.3" stroke-linecap="round"><path d="M3 4.5h10M3 8h10M3 11.5h10"/></svg>"##;

/// Width of the strip's menu.
const ACTIONS_MENU_W: f32 = 240.0;

/// The strip toggle's icon and tooltip for the panel's state; `None` when
/// there is no scope to show it for.
fn claude_toggle(cmd: crate::palette_results::ClaudePanelCommand) -> Option<(&'static str, &'static str)> {
    use crate::palette_results::ClaudePanelCommand as C;
    match cmd {
        C::Hidden => None,
        C::Show => Some((ICON_CLAUDE_PANEL_OUTLINE, "Show Claude panel (\u{21e7}\u{2318}L)")),
        C::Hide => Some((ICON_CLAUDE_PANEL_FILLED, "Hide Claude panel (\u{21e7}\u{2318}L)")),
    }
}

fn strip_icon<'a>(source: &'static str, color: Color) -> Element<'a, Message> {
    strip_icon_sized(source, color, 14.0)
}

pub(crate) fn strip_icon_sized<'a>(source: &'static str, color: Color, size: f32) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(source.as_bytes()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme: &Theme, _status| svg::Style { color: Some(color) })
        .into()
}

fn icon_button_style(on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme: &Theme, status| button::Style {
        background: (on || matches!(status, button::Status::Hovered))
            .then(|| iced::Background::Color(t::bg_card_focused())),
        border: iced::Border { radius: 4.0.into(), ..Default::default() },
        ..Default::default()
    }
}

/// `content` with `tip` shown above it on hover.
fn hint<'a>(content: impl Into<Element<'a, Message>>, tip: impl iced::widget::text::IntoFragment<'a>) -> Element<'a, Message> {
    iced::widget::tooltip(
        content,
        container(text(tip).size(12).color(t::text_strong()))
            .padding([4, 8])
            .style(|_theme: &Theme| container::Style {
                background: Some(iced::Background::Color(t::bg_menu())),
                border: iced::Border { color: t::border(), width: 1.0, radius: 4.0.into() },
                ..Default::default()
            }),
        iced::widget::tooltip::Position::Top,
    )
    .gap(4)
    .into()
}

/// One row of the strip's menu: a label, an optional muted line under it,
/// and disabled when `on_press` is `None`.
fn menu_row<'a>(label: &'a str, detail: Option<String>, on_press: Option<Message>) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let content = column![text(label).size(12).color(if enabled { t::text_primary() } else { t::text_muted() })]
        .push(detail.map(|d| text(d).size(11).color(t::text_muted())))
        .spacing(1);
    button(content)
        .width(Length::Fill)
        .padding([4, 10])
        .on_press_maybe(on_press)
        .style(move |_theme: &Theme, status| button::Style {
            background: (enabled && matches!(status, button::Status::Hovered))
                .then(|| iced::Background::Color(t::bg_card_focused())),
            border: iced::Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

/// The menu's "Show Claude panel" row.
fn claude_menu_row<'a>(claude: crate::palette_results::ClaudePanelCommand) -> Element<'a, Message> {
    use crate::palette_results::ClaudePanelCommand as C;
    let on = claude != C::Hidden;
    let detail = if claude == C::Hide { "Close the Claude panel for this tab" } else { "Open the Claude panel for this tab" };
    menu_row(
        claude.label().unwrap_or("Show Claude panel"),
        Some(detail.to_string()),
        on.then_some(Message::Terminal(TerminalMessage::ToggleClaudePanel)),
    )
}

/// The strip's menu: dock side, the starting folder, and unsplit.
fn actions_menu<'a>(
    dock: Dock,
    split: bool,
    claude: crate::palette_results::ClaudePanelCommand,
    dir_label: Option<String>,
    dir_blocked: Option<&'static str>,
    can_clear_dir: bool,
) -> Element<'a, Message> {
    let mut items = column![].spacing(2);
    for edge in dock.others() {
        let label = match edge {
            Dock::Bottom => "Dock bottom",
            Dock::Left => "Dock left",
            Dock::Right => "Dock right",
        };
        items = items.push(menu_row(label, None, Some(Message::SetTerminalDock(edge))));
    }
    let folder_detail = match dir_blocked {
        Some(reason) => Some(reason.to_string()),
        None => Some(dir_label.unwrap_or_else(|| "New Terminals start in home".to_string())),
    };
    items = items.push(menu_row(
        "Choose folder\u{2026}",
        folder_detail,
        dir_blocked.is_none().then_some(Message::Terminal(TerminalMessage::PickDir)),
    ));
    if can_clear_dir {
        // New shells start in the team's folder, or home, again.
        items = items.push(menu_row("Clear folder", None, Some(Message::Terminal(TerminalMessage::ClearDir))));
    }
    if split {
        items = items.push(menu_row(
            "Unsplit",
            Some("One pane; the other Terminals stay open".to_string()),
            Some(Message::Terminal(TerminalMessage::Unsplit)),
        ));
    }
    items = items.push(claude_menu_row(claude));
    container(items.padding(4))
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::base(t::bg_menu()))),
            border: iced::Border { color: t::border(), width: 1.0, radius: 6.0.into() },
            shadow: iced::Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                offset: iced::Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            ..Default::default()
        })
        .into()
}

/// The panes under `node` as nested rows and columns: a split lays its
/// children out by `dock`'s axis rule, each taking its weight's share, with a
/// divider in each gap. `slots` yields the panes' views in tree order; `path`
/// is where `node` sits (child indexes from the root).
fn tree_view<'a>(
    node: &'a PaneNode,
    path: &mut Vec<usize>,
    dock: Dock,
    slots: &mut std::vec::IntoIter<PaneView<'a>>,
) -> Element<'a, Message> {
    let PaneNode::Split { axis, children } = node else {
        return match slots.next() {
            Some(pv) => container(pane_body(pv)).width(Length::Fill).height(Length::Fill).into(),
            None => iced::widget::Space::new().into(),
        };
    };
    let horizontal = screen_axis(*axis, dock) == ScreenAxis::Horizontal;
    let parts = portions(children.iter().map(|c| c.weight));
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    for (i, (child, part)) in children.iter().zip(parts).enumerate() {
        if i > 0 {
            items.push(divider(path, i - 1, horizontal));
        }
        path.push(i);
        let inner = tree_view(&child.node, path, dock, slots);
        path.pop();
        let cell = container(inner);
        items.push(if horizontal {
            cell.width(Length::FillPortion(part)).height(Length::Fill).into()
        } else {
            cell.height(Length::FillPortion(part)).width(Length::Fill).into()
        });
    }
    if horizontal {
        iced::widget::Row::with_children(items).width(Length::Fill).height(Length::Fill).into()
    } else {
        iced::widget::Column::with_children(items).width(Length::Fill).height(Length::Fill).into()
    }
}

/// Weights as fill portions, which are whole numbers. A weight that isn't a
/// positive number counts as 1, as the tree's layout does.
fn portions(weights: impl Iterator<Item = f32>) -> Vec<u16> {
    let w: Vec<f32> = weights.map(|w| if w.is_finite() && w > 0.0 { w } else { 1.0 }).collect();
    let sum: f32 = w.iter().sum();
    w.iter().map(|w| ((w / sum) * 10_000.0).round().max(1.0) as u16).collect()
}

/// The gap after child `after` of the split at `path`: a thin line in the
/// middle of a strip wide enough to grab, which a drag moves and a double
/// click evens out. `horizontal` is whether the children sit side by side,
/// so the gap between them runs vertically.
fn divider<'a>(path: &[usize], after: usize, horizontal: bool) -> Element<'a, Message> {
    use crate::views::panel_card::{sash, SashAxis};
    let gap_axis = if horizontal { SashAxis::Vertical } else { SashAxis::Horizontal };
    sash(
        gap_axis,
        PANE_GAP,
        Message::Terminal(TerminalMessage::SplitDragStart { path: path.to_vec(), after, horizontal }),
        Some(Message::Terminal(TerminalMessage::ResetSplit(path.to_vec()))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_bar_summarises_like_a_local_read() {
        use jait_proto::control::GitBar;
        let b = GitBar {
            root: "/r".into(),
            branch: Some("main".into()),
            ahead: Some(2),
            behind: Some(0),
            staged: 1,
            modified: 3,
            operation: Some("Rebasing".into()),
            ..GitBar::default()
        };
        let s = GitSummary::from_host(&b);
        assert_eq!(s.head, Some(Head::Branch("main".into())));
        assert_eq!(s.ahead_behind, Some((2, 0)));
        assert_eq!((s.staged, s.modified, s.untracked, s.conflicted), (1, 3, 0, 0));
        assert_eq!(s.operation.as_deref(), Some("Rebasing"));
        assert!(!s.is_clean());

        let detached = GitBar { root: "/r".into(), commit: Some("abc1234".into()), ..GitBar::default() };
        let s = GitSummary::from_host(&detached);
        assert_eq!(s.head, Some(Head::Detached(Some("abc1234".into()))));
        assert_eq!(s.ahead_behind, None);
        assert!(s.is_clean());
        assert_eq!(GitSummary::from_status(&GitStatus::default()).is_clean(), true);
    }

    #[test]
    fn portions_follow_the_weights() {
        assert_eq!(portions([3.0, 1.0].into_iter()), vec![7500, 2500]);
        assert_eq!(portions([1.0].into_iter()), vec![10_000]);
        assert_eq!(portions([f32::NAN, 1.0].into_iter()), vec![5000, 5000]);
    }

    fn row_of(text: &str) -> Arc<RowData> {
        Arc::new(RowData {
            runs: vec![Run {
                col: 0,
                text: text.into(),
                cells: text.len() as u16,
                fg: [1, 2, 3],
                bold: false,
                italic: false,
                faint: false,
                underline: false,
                strike: false,
                ascii: true,
            }],
            bgs: vec![],
            ..Default::default()
        })
    }

    #[test]
    fn only_rows_with_new_data_count_as_changed() {
        let (a, b, c) = (row_of("a"), row_of("b"), row_of("c"));
        let prev = vec![a.clone(), b.clone(), c.clone()];
        let next = vec![a.clone(), row_of("b2"), c.clone()];
        assert_eq!(changed_rows(&prev, &next), vec![1]);
        assert_eq!(changed_rows(&prev, &prev.clone()), Vec::<usize>::new());
    }

    #[test]
    fn a_new_row_count_changes_every_row() {
        let a = row_of("a");
        assert_eq!(changed_rows(std::slice::from_ref(&a), &[a.clone(), a.clone()]), vec![0, 1]);
        assert_eq!(changed_rows(&[], &[a]), vec![0]);
    }

    #[test]
    fn claude_toggle_follows_the_panel_state() {
        use crate::palette_results::ClaudePanelCommand as C;
        assert!(claude_toggle(C::Hidden).is_none());
        let (icon, tip) = claude_toggle(C::Show).unwrap();
        assert_eq!(icon, ICON_CLAUDE_PANEL_OUTLINE);
        assert!(tip.starts_with("Show Claude panel"));
        let (icon, tip) = claude_toggle(C::Hide).unwrap();
        assert_eq!(icon, ICON_CLAUDE_PANEL_FILLED);
        assert!(tip.starts_with("Hide Claude panel"));
    }

    #[test]
    fn showing_a_frame_keeps_one_cache_per_row() {
        let mut pane = Pane::new();
        let frame = Frame { cols: 80, rows: vec![row_of("x"); 24], ..Default::default() };
        pane.show(Arc::new(frame));
        assert_eq!(pane.caches.len(), 24);
        assert_eq!(pane.frame().rows.len(), 24);
    }
}

/// What the panel shows in place of its panes while the Terminal Host can't be
/// reached (ADR 0007, JRST-768): the reason and a Retry button. Sized like the
/// real panel so the page doesn't jump; the Pane layouts underneath are not
/// touched, and come back with the Host.
pub fn host_down<'a>(dock: Dock, height: f32, width: f32, title: &str, why: &str, connecting: bool) -> Element<'a, Message> {
    host_down_with(dock, height, width, title, why, connecting, ("Retry", Message::HostRetry))
}

/// [`host_down`] with its own button: `(label, message)` replaces Retry (the
/// "restart to update" screen, JRST-843). `connecting` still greys it out.
#[allow(clippy::too_many_arguments)]
pub fn host_down_with<'a>(
    dock: Dock,
    height: f32,
    width: f32,
    title: &str,
    why: &str,
    connecting: bool,
    action: (&str, Message),
) -> Element<'a, Message> {
    let (label, press) = action;
    let mut body = column![
        text(title.to_string()).size(14).color(t::text_primary()),
        text(why.to_string()).size(12).color(t::text_muted()),
    ]
    .spacing(6)
    .align_x(iced::Alignment::Center);
    body = body.push(
        button(text(if connecting { "Connecting\u{2026}".to_string() } else { label.to_string() }).size(13))
            .padding([6, 14])
            .on_press_maybe((!connecting).then_some(press)),
    );
    let inner = container(body).center_x(Length::Fill).center_y(Length::Fill).style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::base(t::bg_primary()))),
        ..Default::default()
    });
    let card = crate::views::panel_card::card(inner, Length::Fill, Length::Fill);
    match dock {
        Dock::Bottom => container(card).width(Length::Fill).height(Length::Fixed(height)).into(),
        Dock::Left | Dock::Right => container(card).width(Length::Fixed(width)).height(Length::Fill).into(),
    }
}
