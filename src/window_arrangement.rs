//! Where the window's regions sit: the sidebar, the Tab bar, the page, the
//! Terminal panel and the status bar. Pure geometry, no Iced: the app draws
//! from these rects and its hit tests ask them, so both agree.
//!
//! Rules (spec "Window arrangement", ADR 0005):
//! - The sidebar is outermost and full height, on either side of the window.
//! - The Tab area is what the sidebar leaves. Every Dock sits between its Tab
//!   bar and its status bar. A bottom panel spans the page only.
//! - Same side as the sidebar: sidebar | panel | page (mirrored on the right).
//!   Opposite sides: sidebar | page | panel.
//! - A narrow window gives way in a fixed order: the page shrinks to
//!   `MAIN_MIN` first, then a side panel to `MIN_WIDTH`, then the drawn
//!   sidebar to `MIN_SIDEBAR_WIDTH`. The saved sidebar width is an input and
//!   is never changed; only the drawn rect is.
//! - Requested sizes are kept as asked and clamped only here, when drawn.
//! - Every sash sits on the page-facing edge of its own region, inside it.

use crate::terminal::panel::{MAIN_MIN, MIN_HEIGHT, MIN_WIDTH, STATUS_HEIGHT, STRIP_HEIGHT};
use crate::views::panel_card::GUTTER;
use crate::views::team_list::MIN_SIDEBAR_WIDTH;

/// Approximate height of the Tab bar. Only the page and panel's vertical
/// extent depend on it.
pub const TAB_BAR_HEIGHT: f32 = 36.0;
/// Width the Properties column takes (its panel plus the divider).
pub const PROPERTIES_WIDTH: f32 = 321.0;
/// Width of a sash, which is also the gap between panels.
pub const SASH_WIDTH: f32 = GUTTER;
/// A side panel defaults to this share of the room left after the sidebar and
/// Properties.
pub const SIDE_DEFAULT_SHARE: f32 = 0.45;
/// A bottom panel defaults to this share of the window height.
pub const BOTTOM_DEFAULT_SHARE: f32 = 1.0 / 3.0;
/// The bottom edge counts this much farther away when picking the nearest
/// edge, so a wide window doesn't favour it.
pub const BOTTOM_WEIGHT: f32 = 1.2;

/// An axis-aligned rectangle. Window points unless the use says otherwise
/// (`terminal::pane_tree` keeps its Pane rects in panel-body pixels).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Whether the point is inside (left and top edges in, right and bottom out).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// Which side of the window the sidebar is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarSide {
    #[default]
    Left,
    Right,
}

impl SidebarSide {
    /// Every side, in the order Settings lists them.
    pub const ALL: [SidebarSide; 2] = [SidebarSide::Left, SidebarSide::Right];
}

impl std::fmt::Display for SidebarSide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SidebarSide::Left => "Left",
            SidebarSide::Right => "Right",
        })
    }
}

/// Where the Terminal panel is docked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dock {
    #[default]
    Bottom,
    Left,
    Right,
}

impl Dock {
    pub fn is_side(self) -> bool {
        self != Dock::Bottom
    }

    /// The name stored in the config's `terminal_dock`.
    pub fn name(self) -> &'static str {
        match self {
            Dock::Bottom => "bottom",
            Dock::Left => "left",
            Dock::Right => "right",
        }
    }

    /// The Dock stored under `name`; anything unknown is `Bottom`.
    pub fn from_name(name: &str) -> Dock {
        match name {
            "left" => Dock::Left,
            "right" => Dock::Right,
            _ => Dock::Bottom,
        }
    }

    /// The two edges other than this one, in menu order (bottom, left, right).
    pub fn others(self) -> [Dock; 2] {
        match self {
            Dock::Bottom => [Dock::Left, Dock::Right],
            Dock::Left => [Dock::Bottom, Dock::Right],
            Dock::Right => [Dock::Bottom, Dock::Left],
        }
    }
}

/// What the arrangement depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inputs {
    /// Window size (width, height).
    pub window: (f32, f32),
    pub sidebar_side: SidebarSide,
    /// The sidebar's saved width, while expanded. Never changed by the window.
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    pub dock: Dock,
    /// Whether the Terminal panel is showing. Hidden, it takes no room.
    pub panel_shown: bool,
    /// The requested side width (`None` is the default), shared by left and right.
    pub side_width: Option<f32>,
    /// The requested bottom height (`None` is the default).
    pub bottom_height: Option<f32>,
    /// Whether the page shows its Properties as a column of its own (inside
    /// the page rect, on its right).
    pub properties_column: bool,
}

/// The regions' rects. All in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrangement {
    /// The sidebar as drawn: full height, zero wide while collapsed.
    pub sidebar: Rect,
    /// The sidebar's grab strip, inside it on its page-facing edge. `None`
    /// while collapsed.
    pub sidebar_sash: Option<Rect>,
    /// The Tab bar: the Tab area's full width.
    pub tab_bar: Rect,
    /// The page (header and main pane), with its Properties column if shown.
    pub page: Rect,
    /// The Terminal panel, if showing.
    pub panel: Option<Rect>,
    /// A side panel's grab strip, inside it on its page-facing edge.
    pub panel_sash: Option<Rect>,
    /// The panel body (every Pane; the strip, sash and the gaps the app pads
    /// the page area with excluded), in window points. Its origin is the
    /// origin of the Pane rects.
    pub panel_body: Option<Rect>,
    /// The status bar: the Tab area's full width.
    pub status_bar: Rect,
}

/// Lay the window out.
pub fn arrange(i: &Inputs) -> Arrangement {
    let (w, h) = (i.window.0.max(0.0), i.window.1.max(0.0));
    let saved = if i.sidebar_collapsed { 0.0 } else { i.sidebar_width.max(0.0) };
    let props = if i.properties_column { PROPERTIES_WIDTH } else { 0.0 };
    let side_panel = i.panel_shown && i.dock.is_side();

    // Widths: the page gives way first, then the panel, then the sidebar.
    let panel_w = if side_panel {
        let room = (w - saved - props).max(0.0);
        let wanted = i.side_width.unwrap_or(room * SIDE_DEFAULT_SHARE);
        wanted.clamp(MIN_WIDTH, (room - MAIN_MIN).max(MIN_WIDTH))
    } else {
        0.0
    };
    let overflow = saved + panel_w + MAIN_MIN + props - w;
    let sidebar_w = if overflow > 0.0 { (saved - overflow).max(MIN_SIDEBAR_WIDTH.min(saved)) } else { saved };

    // Tab area: what the sidebar leaves.
    let (area_x, sidebar_x) = match i.sidebar_side {
        SidebarSide::Left => (sidebar_w, 0.0),
        SidebarSide::Right => (0.0, w - sidebar_w),
    };
    let area_w = (w - sidebar_w).max(0.0);
    let sidebar = Rect::new(sidebar_x, 0.0, sidebar_w, h);
    let sidebar_sash = (sidebar_w > 0.0).then(|| match i.sidebar_side {
        SidebarSide::Left => Rect::new(sidebar.right() - SASH_WIDTH, 0.0, SASH_WIDTH, h),
        SidebarSide::Right => Rect::new(sidebar.x, 0.0, SASH_WIDTH, h),
    });

    let tab_bar = Rect::new(area_x, 0.0, area_w, TAB_BAR_HEIGHT.min(h));
    let status_h = STATUS_HEIGHT.min((h - tab_bar.h).max(0.0));
    let status_bar = Rect::new(area_x, h - status_h, area_w, status_h);
    let mid_y = tab_bar.bottom();
    let mid_h = (status_bar.y - mid_y).max(0.0);

    let (page, panel, panel_sash) = if side_panel {
        let page_w = (area_w - panel_w).max(0.0);
        let (page_x, panel_x) = match i.dock {
            Dock::Left => (area_x + panel_w, area_x),
            _ => (area_x, area_x + page_w),
        };
        let panel = Rect::new(panel_x, mid_y, panel_w, mid_h);
        let sash_x = match i.dock {
            Dock::Left => panel.right() - SASH_WIDTH,
            _ => panel.x,
        };
        (Rect::new(page_x, mid_y, page_w, mid_h), Some(panel), Some(Rect::new(sash_x, mid_y, SASH_WIDTH, mid_h)))
    } else if i.panel_shown {
        let wanted = i.bottom_height.unwrap_or(h * BOTTOM_DEFAULT_SHARE);
        let panel_h = wanted.clamp(MIN_HEIGHT, (mid_h - MAIN_MIN).max(MIN_HEIGHT)).min(mid_h);
        let page = Rect::new(area_x, mid_y, area_w, mid_h - panel_h);
        (page, Some(Rect::new(area_x, page.bottom(), area_w, panel_h)), None)
    } else {
        (Rect::new(area_x, mid_y, area_w, mid_h), None, None)
    };

    let panel_body = panel.map(|p| {
        let (left_gap, right_gap) = page_gaps(i.sidebar_side, sidebar_w);
        let h = (p.h - STRIP_HEIGHT).max(0.0);
        match (i.dock, panel_sash) {
            (Dock::Left, Some(sash)) => Rect::new(p.x + left_gap, p.y + STRIP_HEIGHT, (p.w - sash.w).max(0.0), h),
            (_, Some(sash)) => {
                let w = (p.w - sash.w).max(0.0);
                Rect::new(p.right() - right_gap - w, p.y + STRIP_HEIGHT, w, h)
            }
            (_, None) => Rect::new(p.x + left_gap, p.y + STRIP_HEIGHT, (p.w - left_gap - right_gap).max(0.0), h),
        }
    });

    Arrangement { sidebar, sidebar_sash, tab_bar, page, panel, panel_sash, panel_body, status_bar }
}

/// The gaps (left, right) the app pads the Tab area's page row with. The one
/// beside the sidebar is the sidebar's own resize handle, so it is only left
/// open while the sidebar is collapsed (`sidebar_w` 0); the far one is always
/// there. Both `arrange` and the app's view use this.
pub fn page_gaps(side: SidebarSide, sidebar_w: f32) -> (f32, f32) {
    let beside_sidebar = if sidebar_w > 0.0 { 0.0 } else { SASH_WIDTH };
    match side {
        SidebarSide::Left => (beside_sidebar, SASH_WIDTH),
        SidebarSide::Right => (SASH_WIDTH, beside_sidebar),
    }
}

/// The window edge a panel dragged to `pointer` docks to: the nearest of left,
/// right and bottom by distance normalised to the window size, the bottom
/// counting `BOTTOM_WEIGHT` times farther. Ties go left, then right.
pub fn nearest_edge(window: (f32, f32), pointer: (f32, f32)) -> Dock {
    let (w, h) = (window.0.max(1.0), window.1.max(1.0));
    let left = pointer.0 / w;
    let right = (w - pointer.0) / w;
    let bottom = (h - pointer.1) / h * BOTTOM_WEIGHT;
    if left <= right && left <= bottom {
        Dock::Left
    } else if right <= bottom {
        Dock::Right
    } else {
        Dock::Bottom
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDEBAR: f32 = 220.0;

    #[test]
    fn others_are_the_two_edges_the_panel_is_not_on() {
        assert_eq!(Dock::Bottom.others(), [Dock::Left, Dock::Right]);
        assert_eq!(Dock::Left.others(), [Dock::Bottom, Dock::Right]);
        assert_eq!(Dock::Right.others(), [Dock::Bottom, Dock::Left]);
    }

    fn inputs(window: (f32, f32), side: SidebarSide, collapsed: bool, dock: Dock) -> Inputs {
        Inputs {
            window,
            sidebar_side: side,
            sidebar_width: SIDEBAR,
            sidebar_collapsed: collapsed,
            dock,
            panel_shown: true,
            side_width: None,
            bottom_height: None,
            properties_column: false,
        }
    }

    const SIDES: [SidebarSide; 2] = [SidebarSide::Left, SidebarSide::Right];
    const DOCKS: [Dock; 3] = [Dock::Bottom, Dock::Left, Dock::Right];

    /// Every combination, collapsed and expanded, on a few window sizes.
    fn every(f: impl Fn(&Inputs, &Arrangement)) {
        for window in [(1400.0, 900.0), (1000.0, 700.0), (800.0, 600.0)] {
            for side in SIDES {
                for dock in DOCKS {
                    for collapsed in [false, true] {
                        let i = inputs(window, side, collapsed, dock);
                        f(&i, &arrange(&i));
                    }
                }
            }
        }
    }

    #[test]
    fn a_left_sidebar_with_a_bottom_panel_spans_the_page_only() {
        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Bottom));
        assert_eq!(a.sidebar, Rect::new(0.0, 0.0, 220.0, 900.0));
        assert_eq!(a.tab_bar, Rect::new(220.0, 0.0, 1180.0, TAB_BAR_HEIGHT));
        assert_eq!(a.status_bar, Rect::new(220.0, 900.0 - STATUS_HEIGHT, 1180.0, STATUS_HEIGHT));
        // A third of the window.
        let panel = a.panel.unwrap();
        assert_eq!(panel, Rect::new(220.0, 900.0 - STATUS_HEIGHT - 300.0, 1180.0, 300.0));
        assert_eq!(a.page, Rect::new(220.0, TAB_BAR_HEIGHT, 1180.0, panel.y - TAB_BAR_HEIGHT));
        assert_eq!(a.panel_sash, None);
    }

    #[test]
    fn a_right_sidebar_mirrors_the_bottom_layout() {
        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Right, false, Dock::Bottom));
        assert_eq!(a.sidebar, Rect::new(1180.0, 0.0, 220.0, 900.0));
        assert_eq!(a.tab_bar.x, 0.0);
        assert_eq!(a.tab_bar.w, 1180.0);
        assert_eq!(a.panel.unwrap().x, 0.0);
        assert_eq!(a.panel.unwrap().w, 1180.0);
    }

    #[test]
    fn same_side_is_sidebar_then_panel_then_page() {
        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Left));
        // 45% of the 1180 left after the sidebar.
        let panel = a.panel.unwrap();
        assert_eq!(panel.x, 220.0);
        assert_eq!(panel.w, 1180.0 * 0.45);
        assert_eq!(a.page.x, panel.right());
        assert_eq!(a.page.right(), 1400.0);

        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Right, false, Dock::Right));
        let panel = a.panel.unwrap();
        assert_eq!(panel.right(), 1180.0);
        assert_eq!(a.page.x, 0.0);
        assert_eq!(a.page.right(), panel.x);
        assert_eq!(a.sidebar.x, 1180.0);
    }

    #[test]
    fn opposite_sides_are_sidebar_then_page_then_panel() {
        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Right));
        let panel = a.panel.unwrap();
        assert_eq!(a.page.x, 220.0);
        assert_eq!(a.page.right(), panel.x);
        assert_eq!(panel.right(), 1400.0);

        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Right, false, Dock::Left));
        let panel = a.panel.unwrap();
        assert_eq!(panel.x, 0.0);
        assert_eq!(a.page.x, panel.right());
        assert_eq!(a.page.right(), 1180.0);
    }

    #[test]
    fn every_dock_sits_between_the_tab_bar_and_the_status_bar() {
        every(|_, a| {
            let panel = a.panel.unwrap();
            assert!(panel.y >= a.tab_bar.bottom());
            assert!(panel.bottom() <= a.status_bar.y + 0.001);
            assert_eq!(a.page.y, a.tab_bar.bottom());
            assert_eq!(a.tab_bar.x, a.status_bar.x);
            assert_eq!(a.tab_bar.w, a.status_bar.w);
        });
    }

    #[test]
    fn the_sidebar_is_always_full_height_and_outermost() {
        every(|i, a| {
            assert_eq!(a.sidebar.y, 0.0);
            assert_eq!(a.sidebar.h, i.window.1);
            let others = [a.tab_bar, a.status_bar, a.page, a.panel.unwrap()];
            for r in others {
                match i.sidebar_side {
                    SidebarSide::Left => assert!(r.x >= a.sidebar.right() - 0.001),
                    SidebarSide::Right => assert!(r.right() <= a.sidebar.x + 0.001),
                }
            }
        });
    }

    #[test]
    fn a_collapsed_sidebar_takes_no_width_and_has_no_sash() {
        for side in SIDES {
            for dock in DOCKS {
                let a = arrange(&inputs((1200.0, 800.0), side, true, dock));
                assert_eq!(a.sidebar.w, 0.0);
                assert_eq!(a.sidebar_sash, None);
                assert_eq!(a.tab_bar.w, 1200.0);
            }
        }
    }

    #[test]
    fn regions_tile_the_window_without_overlap() {
        every(|i, a| {
            let (ww, wh) = i.window;
            let area = a.tab_bar.w;
            assert!((a.sidebar.w + area - ww).abs() < 0.01);
            let panel = a.panel.unwrap();
            let covered = if i.dock == Dock::Bottom {
                assert!((a.page.h + panel.h + a.tab_bar.h + a.status_bar.h - wh).abs() < 0.01);
                a.page.w
            } else {
                assert!((a.page.h - panel.h).abs() < 0.01);
                a.page.w + panel.w
            };
            assert!((covered - area).abs() < 0.01);
        });
    }

    #[test]
    fn sashes_sit_on_the_page_facing_edges() {
        let left = arrange(&inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Right));
        let s = left.sidebar_sash.unwrap();
        assert_eq!((s.x, s.right()), (220.0 - SASH_WIDTH, 220.0));
        let p = left.panel.unwrap();
        assert_eq!(left.panel_sash.unwrap().x, p.x);

        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Left));
        let p = a.panel.unwrap();
        assert_eq!(a.panel_sash.unwrap().right(), p.right());

        let a = arrange(&inputs((1400.0, 900.0), SidebarSide::Right, false, Dock::Right));
        let s = a.sidebar_sash.unwrap();
        assert_eq!(s.x, a.sidebar.x);
        let p = a.panel.unwrap();
        assert_eq!(a.panel_sash.unwrap().x, p.x);
    }

    #[test]
    fn sashes_stay_inside_their_regions_and_never_touch() {
        every(|_, a| {
            let (Some(sidebar_sash), Some(panel_sash)) = (a.sidebar_sash, a.panel_sash) else { return };
            let panel = a.panel.unwrap();
            assert!(sidebar_sash.x >= a.sidebar.x && sidebar_sash.right() <= a.sidebar.right());
            assert!(panel_sash.x >= panel.x && panel_sash.right() <= panel.right());
            let gap = (sidebar_sash.x - panel_sash.right()).max(panel_sash.x - sidebar_sash.right());
            assert!(gap > 0.0, "sashes touch or overlap: {sidebar_sash:?} {panel_sash:?}");
        });
    }

    #[test]
    fn a_hidden_panel_takes_no_room() {
        let mut i = inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Right);
        i.panel_shown = false;
        let a = arrange(&i);
        assert_eq!((a.panel, a.panel_sash), (None, None));
        assert_eq!(a.page, Rect::new(220.0, TAB_BAR_HEIGHT, 1180.0, 900.0 - TAB_BAR_HEIGHT - STATUS_HEIGHT));
    }

    #[test]
    fn requested_sizes_are_used_when_they_fit() {
        let mut i = inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Left);
        i.side_width = Some(500.0);
        i.bottom_height = Some(250.0);
        assert_eq!(arrange(&i).panel.unwrap().w, 500.0);
        i.dock = Dock::Right;
        assert_eq!(arrange(&i).panel.unwrap().w, 500.0, "left and right share the width");
        i.dock = Dock::Bottom;
        assert_eq!(arrange(&i).panel.unwrap().h, 250.0);
    }

    #[test]
    fn sizes_are_clamped_only_when_drawn() {
        let mut i = inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Right);
        i.side_width = Some(100.0);
        assert_eq!(arrange(&i).panel.unwrap().w, MIN_WIDTH);
        i.side_width = Some(5000.0);
        // The page keeps its minimum: 1400 - 220 - 200.
        assert_eq!(arrange(&i).panel.unwrap().w, 980.0);
        i.dock = Dock::Bottom;
        i.bottom_height = Some(10.0);
        assert_eq!(arrange(&i).panel.unwrap().h, MIN_HEIGHT);
        i.bottom_height = Some(5000.0);
        let a = arrange(&i);
        assert_eq!(a.page.h, MAIN_MIN);
    }

    #[test]
    fn the_defaults_follow_the_spec() {
        let mut i = inputs((1000.0, 600.0), SidebarSide::Left, false, Dock::Bottom);
        assert_eq!(arrange(&i).panel.unwrap().h, 200.0);
        i.window = (1000.0, 300.0);
        assert_eq!(arrange(&i).panel.unwrap().h, MIN_HEIGHT, "at least 120");
        // 45% of the room left after the sidebar and Properties.
        i.window = (1600.0, 900.0);
        i.dock = Dock::Right;
        i.properties_column = true;
        assert_eq!(arrange(&i).panel.unwrap().w, (1600.0 - 220.0 - PROPERTIES_WIDTH) * 0.45);
        i.properties_column = false;
        i.window = (700.0, 900.0);
        assert_eq!(arrange(&i).panel.unwrap().w, MIN_WIDTH, "at least 320");
    }

    #[test]
    fn the_page_shrinks_first_then_the_panel_then_the_sidebar() {
        let mut i = inputs((1400.0, 900.0), SidebarSide::Left, false, Dock::Right);
        i.side_width = Some(600.0);
        for w in (800..=1400).step_by(20) {
            i.window = (w as f32, 900.0);
            let a = arrange(&i);
            let panel = a.panel.unwrap();
            assert!(a.page.w >= MAIN_MIN - 0.001, "page {} at {w}", a.page.w);
            // The panel keeps its request until the page is down to 200...
            if a.page.w > MAIN_MIN + 0.001 {
                assert_eq!(panel.w, (600.0f32).min(w as f32 - 220.0 - MAIN_MIN).max(MIN_WIDTH));
            }
            // ...and the sidebar shrinks only once the panel is at its minimum.
            if a.sidebar.w < 220.0 {
                assert_eq!(panel.w, MIN_WIDTH);
                assert_eq!(a.page.w, MAIN_MIN);
            }
            assert!(a.sidebar.w >= MIN_SIDEBAR_WIDTH);
        }
    }

    #[test]
    fn at_the_minimum_window_the_sidebar_gives_way_last() {
        // 800 wide with a 400 sidebar: 400 + 320 + 200 overflows by 120.
        let mut i = inputs((800.0, 600.0), SidebarSide::Left, false, Dock::Right);
        i.sidebar_width = 400.0;
        i.side_width = Some(700.0);
        let a = arrange(&i);
        assert_eq!(a.panel.unwrap().w, MIN_WIDTH);
        assert_eq!(a.page.w, MAIN_MIN);
        assert_eq!(a.sidebar.w, 280.0);
        // The input is the saved width: it is not touched.
        assert_eq!(i.sidebar_width, 400.0);
        // Widening again brings it back.
        i.window = (1400.0, 600.0);
        assert_eq!(arrange(&i).sidebar.w, 400.0);
    }

    #[test]
    fn the_page_never_gets_less_than_200_down_to_800() {
        for w in 800..=1000 {
            for side in SIDES {
                for dock in DOCKS {
                    for collapsed in [false, true] {
                        for saved in [160.0, 220.0, 480.0] {
                            let mut i = inputs((w as f32, 600.0), side, collapsed, dock);
                            i.sidebar_width = saved;
                            let a = arrange(&i);
                            assert!(a.page.w >= MAIN_MIN, "{i:?} -> {a:?}");
                            assert!(a.page.h >= MAIN_MIN - 0.001 || dock != Dock::Bottom, "{i:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_bottom_panel_leaves_the_page_its_height_in_a_short_window() {
        let mut i = inputs((1000.0, 500.0), SidebarSide::Left, false, Dock::Bottom);
        i.bottom_height = Some(400.0);
        let a = arrange(&i);
        assert_eq!(a.page.h, MAIN_MIN);
    }

    #[test]
    fn rect_contains_is_half_open() {
        let r = Rect::new(10.0, 10.0, 20.0, 20.0);
        assert!(r.contains(10.0, 10.0));
        assert!(!r.contains(30.0, 15.0));
        assert!(!r.contains(15.0, 30.0));
    }

    #[test]
    fn the_nearest_edge_is_picked_by_normalised_distance() {
        let wide = (2000.0, 800.0);
        assert_eq!(nearest_edge(wide, (100.0, 400.0)), Dock::Left);
        assert_eq!(nearest_edge(wide, (1900.0, 400.0)), Dock::Right);
        assert_eq!(nearest_edge(wide, (1000.0, 780.0)), Dock::Bottom);
        // 5% from the left beats 12.5% (15% weighted) from the bottom, though
        // both are 100px: distance is normalised per axis.
        assert_eq!(nearest_edge(wide, (100.0, 700.0)), Dock::Left);
    }

    #[test]
    fn the_nearest_edge_on_a_tall_window() {
        let tall = (600.0, 1600.0);
        assert_eq!(nearest_edge(tall, (300.0, 1500.0)), Dock::Bottom);
        assert_eq!(nearest_edge(tall, (50.0, 800.0)), Dock::Left);
        assert_eq!(nearest_edge(tall, (550.0, 800.0)), Dock::Right);
        // 150px from the bottom is 9.4% (11.25% weighted); 60px from the right is 10%.
        assert_eq!(nearest_edge(tall, (540.0, 1450.0)), Dock::Right);
    }

    #[test]
    fn the_bottom_weight_makes_the_bottom_harder_to_win() {
        let win = (1000.0, 1000.0);
        // 10% from the bottom and the right: the weight tips it right.
        assert_eq!(nearest_edge(win, (900.0, 900.0)), Dock::Right);
        // 8% from the bottom (9.6% weighted) beats 10% from the right.
        assert_eq!(nearest_edge(win, (900.0, 920.0)), Dock::Bottom);
        // The weighted tie is at 10 / 1.2 = 8.33% from the bottom.
        assert_eq!(nearest_edge(win, (900.0, 917.0)), Dock::Bottom);
        assert_eq!(nearest_edge(win, (900.0, 916.0)), Dock::Right);
    }

    #[test]
    fn nearest_edge_ties_go_left_then_right() {
        assert_eq!(nearest_edge((1000.0, 1000.0), (500.0, 100.0)), Dock::Left);
    }
}
