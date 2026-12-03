use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use iced::theme::Palette;
use iced::widget::{button, checkbox};
use iced::{Color, Theme};

use crate::db::models::{Priority, ProjectStatus};

/// Convert u8 hex to f32 for Color::from_rgb (which is const)
const fn c(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

const fn hx(v: u32) -> Color {
    c((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// One Rails theme: the 9 semantic tokens, the gray-100..900 text scale (Tailwind
/// defaults on dark themes, inverted on light ones) and the dependency colors.
pub struct Tokens {
    pub key: &'static str,
    pub name: &'static str,
    pub light: bool,
    pub menu: Color,
    pub background: Color,
    pub foreground: Color,
    pub context_foreground: Color,
    pub highlight: Color,
    pub stroke: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub hover_highlight: Color,
    /// gray-100 ..= gray-900
    pub gray: [Color; 9],
    /// blocks, blocked-by, relates, duplicates
    pub dep: [Color; 4],
}

// Tailwind v4 default gray scale (what text-gray-* resolves to on dark themes).
const TW_GRAY: [Color; 9] = [
    hx(0xf3f4f6),
    hx(0xe5e7eb),
    hx(0xd1d5dc),
    hx(0x99a1af),
    hx(0x6a7282),
    hx(0x4a5565),
    hx(0x364153),
    hx(0x1e2939),
    hx(0x101828),
];
const DEP_DARK: [Color; 4] = [hx(0xa855f7), hx(0x3b82f6), hx(0x22c55e), hx(0xeab308)];
const DEP_LIGHT: [Color; 4] = [hx(0x9333ea), hx(0x2563eb), hx(0x16a34a), hx(0xb45309)];

macro_rules! dark {
    ($key:literal, $name:literal, $menu:literal, $bg:literal, $fg:literal, $ctx:literal,
     $hl:literal, $stroke:literal, $acc:literal, $acch:literal, $hov:literal) => {
        Tokens {
            key: $key,
            name: $name,
            light: false,
            menu: hx($menu),
            background: hx($bg),
            foreground: hx($fg),
            context_foreground: hx($ctx),
            highlight: hx($hl),
            stroke: hx($stroke),
            accent: hx($acc),
            accent_hover: hx($acch),
            hover_highlight: hx($hov),
            gray: TW_GRAY,
            dep: DEP_DARK,
        }
    };
}

macro_rules! light {
    ($key:literal, $name:literal, $menu:literal, $bg:literal, $fg:literal, $ctx:literal,
     $hl:literal, $stroke:literal, $acc:literal, $acch:literal, $hov:literal,
     [$($g:literal),*]) => {
        Tokens {
            key: $key,
            name: $name,
            light: true,
            menu: hx($menu),
            background: hx($bg),
            foreground: hx($fg),
            context_foreground: hx($ctx),
            highlight: hx($hl),
            stroke: hx($stroke),
            accent: hx($acc),
            accent_hover: hx($acch),
            hover_highlight: hx($hov),
            gray: [$(hx($g)),*],
            dep: DEP_LIGHT,
        }
    };
}

pub const THEMES: [Tokens; 16] = [
    dark!(
        "default", "Default", 0x000000, 0x0B0A0A, 0x121111, 0x191818, 0xBAD4F7, 0x22242B, 0x92E8D4,
        0x84d5c2, 0x1E1D1D
    ),
    light!(
        "warm-paper",
        "Warm Paper",
        0xece8e0,
        0xf4f0e8,
        0xece8e0,
        0xded7ca,
        0xc9bca8,
        0xc9bca8,
        0xda5f1c,
        0xb84a1a,
        0xded7ca,
        [
            0x1a1008, 0x2a2018, 0x3a2a20, 0x54433a, 0x6a5a4a, 0x8a7a6a, 0xa89988, 0xc9bca8,
            0xded7ca
        ]
    ),
    light!(
        "cool-linen",
        "Cool Linen",
        0xe8eaee,
        0xf0f2f5,
        0xe8eaee,
        0xd0d4dc,
        0x98a6b4,
        0xb8bfc9,
        0x1a8aaa,
        0x197492,
        0xd0d4dc,
        [
            0x040915, 0x121a27, 0x212c38, 0x364452, 0x4a5866, 0x6a7a8a, 0x8a9aaa, 0xb8bfc9,
            0xd0d4dc
        ]
    ),
    dark!(
        "phosphor-amber",
        "Phosphor Amber",
        0x080604,
        0x0e0c08,
        0x131008,
        0x1a1408,
        0xf5dd93,
        0x3a2a10,
        0xe8a820,
        0xd99319,
        0x221808
    ),
    dark!(
        "phosphor-green",
        "Phosphor Green",
        0x040804,
        0x080e08,
        0x0a100a,
        0x0e160e,
        0xa0f0b0,
        0x1e4a22,
        0x7ae890,
        0x60c870,
        0x103018
    ),
    dark!(
        "dusk", "Dusk", 0x100b18, 0x16121e, 0x1a1628, 0x211d30, 0xbcbbe6, 0x4a4060, 0xf07a70,
        0xe6594d, 0x2e2840
    ),
    dark!(
        "brutalist-newsprint",
        "Brutalist Newsprint",
        0x0e0c08,
        0x181610,
        0x1e1c18,
        0x242018,
        0xdad3cd,
        0x3a3830,
        0xe8d820,
        0xd6c218,
        0x2a2820
    ),
    dark!(
        "muted-sage",
        "Muted Sage",
        0x1e2824,
        0x283430,
        0x2e3c34,
        0x344038,
        0xa0c8ac,
        0x4a6054,
        0x60d890,
        0x2cbb66,
        0x3a4a40
    ),
    dark!(
        "deep-navy",
        "Deep Navy",
        0x0a1020,
        0x101828,
        0x141e30,
        0x1a2438,
        0x98a8c0,
        0x2a3a52,
        0xf08030,
        0xda5f1c,
        0x1e2840
    ),
    dark!(
        "warm-dusk",
        "Warm Dusk",
        0x180a14,
        0x22141c,
        0x281820,
        0x301c28,
        0xb8909a,
        0x3a2430,
        0x50e8c0,
        0x3ab088,
        0x382030
    ),
    dark!(
        "ink", "Ink", 0x0a0a0a, 0x141414, 0x181818, 0x1e1e1e, 0xaaaaaa, 0x444444, 0xaaee44,
        0x8ab830, 0x242424
    ),
    dark!(
        "ocean-floor",
        "Ocean Floor",
        0x080f16,
        0x0e1820,
        0x121e28,
        0x162030,
        0x80a8c0,
        0x2a4258,
        0xd4a84a,
        0xb89038,
        0x1a2c3c
    ),
    dark!(
        "ash", "Ash", 0x1e1e1e, 0x282828, 0x2c2c2c, 0x303030, 0xb0b0b0, 0x484848, 0xff5a3c,
        0xc53f2a, 0x333333
    ),
    light!(
        "chalk",
        "Chalk",
        0xefeee8,
        0xf5f4f0,
        0xefeee8,
        0xeae8e4,
        0x7a7870,
        0xd0cec8,
        0x0a6870,
        0x1e7a81,
        0xeae8e4,
        [
            0x0a0808, 0x141210, 0x2a2820, 0x3a3830, 0x5c5850, 0x7a7870, 0x9a9890, 0xc0beb8,
            0xd0cec8
        ]
    ),
    dark!(
        "dusk-redux",
        "Dusk Redux",
        0x120f1a,
        0x181424,
        0x1c1830,
        0x221c38,
        0xa098c8,
        0x3a3060,
        0xf0a070,
        0xc88050,
        0x2a2248
    ),
    // Desktop-only (no Rails counterpart): ported from the NERV Black VS Code
    // theme, with its teal-green foreground as the text scale.
    Tokens {
        key: "nervosa",
        name: "Nervosa",
        light: false,
        menu: hx(0x070f0d),
        background: hx(0x0a1612),
        foreground: hx(0x0f1f1a),
        context_foreground: hx(0x132620),
        highlight: hx(0xa8d3c5),
        stroke: hx(0x2a4a3d),
        accent: hx(0xe85d04),
        accent_hover: hx(0xf4820b),
        hover_highlight: hx(0x1a2e28),
        gray: [
            hx(0xd4ebe2),
            hx(0xa8d3c5),
            hx(0x8fb3a5),
            hx(0x6a8a7d),
            hx(0x4a6a5d),
            hx(0x3a5a4d),
            hx(0x2a4a3d),
            hx(0x1a2e28),
            hx(0x0f1f1a),
        ],
        dep: [hx(0x9a6a9a), hx(0x4a8a9c), hx(0x5aac6c), hx(0xd4a017)],
    },
];

/// Key of the theme used when none (or an unknown one) is configured.
pub const DEFAULT_THEME_KEY: &str = "default";

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The active theme's tokens.
pub fn tok() -> &'static Tokens {
    &THEMES[CURRENT.load(Ordering::Relaxed)]
}

/// Catalog index for a key; an unknown key resolves to `DEFAULT_THEME_KEY`.
fn index_for_key(key: &str) -> usize {
    THEMES
        .iter()
        .position(|t| t.key == key)
        .or_else(|| THEMES.iter().position(|t| t.key == DEFAULT_THEME_KEY))
        .unwrap_or(0)
}

/// Select the current theme by key. An unknown key selects `DEFAULT_THEME_KEY`.
pub fn set_by_key(key: &str) {
    CURRENT.store(index_for_key(key), Ordering::Relaxed);
}

/// Window opacity in percent (see `set_window_opacity`).
static OPACITY: AtomicU8 = AtomicU8::new(100);

/// Lowest window opacity Settings offers, in percent.
pub const MIN_WINDOW_OPACITY: u8 = 30;

/// Set the window background opacity, in percent (clamped to
/// `MIN_WINDOW_OPACITY..=100`). Only the window's base layers fade (see
/// `base`); text, cards, inputs and popovers stay opaque.
pub fn set_window_opacity(pct: u8) {
    OPACITY.store(pct.clamp(MIN_WINDOW_OPACITY, 100), Ordering::Relaxed);
}

/// Window background opacity, in percent.
pub fn window_opacity() -> u8 {
    OPACITY.load(Ordering::Relaxed)
}

/// Whether the window background is see-through (opacity below 100%).
pub fn translucent() -> bool {
    window_opacity() < 100
}

/// A base-layer fill: `c` at the window opacity. Base layers are the
/// window-level surfaces that tile the window without overlapping (sidebar,
/// tab bar, title strip, main pane, Terminal panel, status bar); stacking two
/// translucent layers would make the pair nearly opaque.
pub fn base(c: Color) -> Color {
    Color {
        a: c.a * window_opacity() as f32 / 100.0,
        ..c
    }
}

/// A fill that repaints the base layer beneath it in the same color. Kept
/// while the window is opaque, and dropped while it is translucent so it
/// doesn't stack on the base layer.
pub fn repaint(c: Color) -> Option<iced::Background> {
    (!translucent()).then_some(iced::Background::Color(c))
}

/// Background of an accent-filled button: `accent`, or `accent_hover` while hovered.
pub fn accent_fill(status: button::Status) -> Color {
    match status {
        button::Status::Hovered => accent_hover(),
        _ => accent(),
    }
}

fn luminance(c: Color) -> f32 {
    let lin = |v: f32| {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG contrast ratio between two opaque colors (1.0 to 21.0).
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Label color for text and icons drawn on `fill`: whichever of the page
/// background and `text_strong` contrasts more with it. On Default's light
/// accent that is the dark page background; on Warm Paper's orange it is the
/// dark `gray[0]`, since the light page background falls short of 4.5:1.
pub fn on_fill_for(t: &Tokens, fill: Color) -> Color {
    if contrast_ratio(t.background, fill) >= contrast_ratio(t.gray[0], fill) {
        t.background
    } else {
        t.gray[0]
    }
}

/// `a` moved `amount` (0.0 to 1.0) of the way toward `b`; opaque.
fn mix(a: Color, b: Color, amount: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * amount;
    Color::from_rgb(l(a.r, b.r), l(a.g, b.g), l(a.b, b.b))
}

/// How much of a tint's hue goes into its fill over the menu background.
const TINT_FILL: f32 = 0.22;

/// A soft tile of `hue` that sits quietly on the menu background, and a
/// label color for it: the hue moved toward `text_strong` (`gray[0]`) just
/// far enough to read at 4.5:1 on the fill. A dark hue on a dark theme gets
/// a lighter label, a light hue on a light theme a darker one.
pub fn tint_for(t: &Tokens, hue: Color) -> (Color, Color) {
    let fill = mix(t.menu, hue, TINT_FILL);
    let label = (0..=20)
        .map(|step| mix(hue, t.gray[0], step as f32 / 20.0))
        .find(|c| contrast_ratio(*c, fill) >= 4.5)
        .unwrap_or_else(|| on_fill_for(t, fill));
    (fill, label)
}

/// `tint_for` in the current theme: a (fill, label) pair for `hue`.
pub fn tint(hue: Color) -> (Color, Color) {
    tint_for(tok(), hue)
}

/// How many hues a theme offers for team tiles (see `tile_hues_for`).
pub const TILE_HUE_COUNT: usize = 6;

/// Hues for the sidebar's team tiles, drawn only from the theme's own
/// colors: its accent pair, its highlight, its secondary text tone, and
/// blends between them. A monochrome theme (Phosphor Green, Ink) therefore
/// gives monochrome tiles in a few tones, rather than a Tailwind rainbow.
pub fn tile_hues_for(t: &Tokens) -> [Color; TILE_HUE_COUNT] {
    let neutral = t.gray[3];
    [
        t.accent,
        t.highlight,
        mix(t.accent, t.highlight, 0.5),
        neutral,
        mix(t.accent, neutral, 0.5),
        mix(t.highlight, neutral, 0.5),
    ]
}

/// `tile_hues_for` in the current theme.
pub fn tile_hues() -> [Color; TILE_HUE_COUNT] {
    tile_hues_for(tok())
}

/// Label color on the accent fill (`hovered`: on `accent_hover`).
pub fn on_accent_for(t: &Tokens, hovered: bool) -> Color {
    on_fill_for(t, if hovered { t.accent_hover } else { t.accent })
}

/// Label color for text and icons drawn on `fill` in the current theme. Every
/// text or icon on an accent fill takes its color from here (or `on_accent`),
/// passing the fill it is drawn on: never a fixed white, `text_primary` or
/// `bg_primary`, which drop below 4.5:1 on some themes (JRST-528).
pub fn on_fill(fill: Color) -> Color {
    on_fill_for(tok(), fill)
}

/// Label color for an accent-filled button in `status`; pairs with `accent_fill`.
pub fn on_accent(status: button::Status) -> Color {
    on_accent_for(tok(), matches!(status, button::Status::Hovered))
}

/// A catalog entry for pick lists: displays as the theme name, carries the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeChoice {
    pub key: &'static str,
    pub name: &'static str,
}

impl std::fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

/// All themes in catalog order, for a picker.
pub fn choices() -> Vec<ThemeChoice> {
    THEMES
        .iter()
        .map(|t| ThemeChoice {
            key: t.key,
            name: t.name,
        })
        .collect()
}

/// The choice for a config key; an unknown key resolves to `default`.
pub fn choice_for_key(key: &str) -> ThemeChoice {
    let t = &THEMES[index_for_key(key)];
    ThemeChoice {
        key: t.key,
        name: t.name,
    }
}

/// The built-in Iced theme (text inputs, scrollbars, pick lists, checkboxes,
/// `button::primary`) derived from the current tokens.
pub fn iced_theme() -> Theme {
    let tk = tok();
    Theme::custom_with_fn(tk.name.to_string(), iced_palette(tk), |p| {
        extended_palette(tk, p)
    })
}

fn iced_palette(tk: &Tokens) -> Palette {
    Palette {
        background: tk.background,
        text: text_primary(),
        primary: tk.accent,
        success: priority_low(),
        warning: priority_high(),
        danger: danger(),
    }
}

/// Iced's generated palette, with the primary set rebuilt on the theme's own
/// accent pair. Iced picks primary text with its own `readable()`, which isn't
/// tied to `on_fill` and lands below 4.5:1 on Cool Linen, Dusk, Deep Navy, Ash
/// and Chalk. `strong` is `accent_hover`, as on our own accent buttons. `weak`
/// is left as generated: Iced only uses its color (selections, sliders).
fn extended_palette(tk: &Tokens, p: Palette) -> iced::theme::palette::Extended {
    use iced::theme::palette::{Extended, Pair};
    let mut ext = Extended::generate(p);
    let pair = |color: Color| Pair {
        color,
        text: on_fill_for(tk, color),
    };
    ext.primary.base = pair(tk.accent);
    ext.primary.strong = pair(tk.accent_hover);
    ext
}

/// Checkbox style for every checkbox: Iced's primary checkbox, with the check
/// mark colored for the box it sits on. Iced keeps `primary.base.text` while
/// the checked box turns `strong` on hover, and no one label reads on both of
/// Warm Paper's fills.
pub fn checkbox_style(theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    checkbox_style_for(tok(), theme, status)
}

fn checkbox_style_for(tk: &Tokens, theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let mut style = checkbox::primary(theme, status);
    if let iced::Background::Color(fill) = style.background {
        style.icon_color = on_fill_for(tk, fill);
    }
    style
}

macro_rules! token_fn {
    ($($(#[$m:meta])* $name:ident => $e:expr;)*) => {
        $($(#[$m])* pub fn $name() -> Color { let t = tok(); $e(t) })*
    };
}

token_fn! {
    bg_menu => |t: &Tokens| t.menu;
    bg_primary => |t: &Tokens| t.background;
    bg_secondary => |t: &Tokens| t.foreground;
    bg_card => |t: &Tokens| t.context_foreground;
    bg_card_focused => |t: &Tokens| t.hover_highlight;
    /// Rails has no modal token; modals use `foreground`.
    bg_modal => |t: &Tokens| t.foreground;
    highlight => |t: &Tokens| t.highlight;
    border => |t: &Tokens| t.stroke;
    accent => |t: &Tokens| t.accent;
    accent_hover => |t: &Tokens| t.accent_hover;
    /// Web `text-gray-100`: titles and emphasised text.
    text_strong => |t: &Tokens| t.gray[0];
    text_primary => |t: &Tokens| t.gray[1];
    /// Web `text-gray-300`: markdown and running body text.
    text_body => |t: &Tokens| t.gray[2];
    text_secondary => |t: &Tokens| t.gray[3];
    text_muted => |t: &Tokens| t.gray[4];
    /// One step below muted: background chatter like Activity lines.
    text_faint => |t: &Tokens| t.gray[5];
    dep_blocks => |t: &Tokens| t.dep[0];
    dep_blocked_by => |t: &Tokens| t.dep[1];
    dep_relates => |t: &Tokens| t.dep[2];
    dep_duplicates => |t: &Tokens| t.dep[3];
}

// Semantic colors: fixed hues, with a darker set on light themes.
macro_rules! semantic {
    ($name:ident, $dark:expr, $light:expr) => {
        pub fn $name() -> Color {
            if tok().light {
                $light
            } else {
                $dark
            }
        }
    };
}

semantic!(
    priority_urgent,
    Color::from_rgb(0.94, 0.27, 0.27),
    hx(0xdc2626)
);
semantic!(
    priority_high,
    Color::from_rgb(0.96, 0.62, 0.23),
    hx(0xc2410c)
);
semantic!(
    priority_medium,
    Color::from_rgb(0.96, 0.84, 0.23),
    hx(0xa16207)
);
semantic!(
    priority_low,
    Color::from_rgb(0.23, 0.73, 0.53),
    hx(0x15803d)
);
/// Code block frame: the same dark color on every theme, like the web's
/// fixed dark code blocks (gray-900 background).
pub const CODE_BLOCK_BG: Color = hx(0x111827);
/// Plain text inside a code block frame (gray-200); legible on `CODE_BLOCK_BG`.
pub const CODE_BLOCK_TEXT: Color = hx(0xe5e7eb);

semantic!(danger, Color::from_rgb(0.94, 0.27, 0.27), hx(0xdc2626));
semantic!(warning, Color::from_rgb(0.90, 0.62, 0.22), hx(0xb45309));
// Progress chart series (mirrors Rails progress_chart_controller.js).
semantic!(
    chart_scope,
    Color::from_rgb(0.545, 0.576, 0.655),
    hx(0x6a5a4a)
);
semantic!(
    chart_started,
    Color::from_rgb(0.961, 0.753, 0.290),
    hx(0xb45309)
);
semantic!(
    chart_completed,
    Color::from_rgb(0.369, 0.918, 0.831),
    hx(0x0f766e)
);

/// The None priority is drawn in the theme's muted text color.
pub fn priority_none() -> Color {
    text_muted()
}

pub fn project_status_color(status: ProjectStatus) -> Color {
    match status {
        ProjectStatus::Backlog => text_muted(),
        ProjectStatus::Started => accent(),
        ProjectStatus::Paused => priority_high(),
        ProjectStatus::Completed => priority_low(),
        ProjectStatus::Cancelled => danger(),
    }
}

pub fn priority_color(priority: Priority) -> Color {
    match priority {
        Priority::Urgent => priority_urgent(),
        Priority::High => priority_high(),
        Priority::Medium => priority_medium(),
        Priority::Low => priority_low(),
        Priority::None => priority_none(),
    }
}

/// A dashboard row's priority dot (web `PRIORITY_DOT_CLASSES`: Tailwind 400s,
/// `gray-500` for no priority). These differ from `priority_color`: low is blue.
pub fn priority_dot_color(priority: Priority) -> Color {
    match priority {
        Priority::Urgent => RED_400,
        Priority::High => hx(0xfb923c),
        Priority::Medium => hx(0xfacc15),
        Priority::Low => hx(0x60a5fa),
        Priority::None => hx(0x6b7280),
    }
}

/// Web `red-400`: overdue text and the destructive menu items.
pub const RED_400: Color = hx(0xf87171);
/// Web `yellow-400`: a board card's "blocking" icon.
pub const YELLOW_400: Color = hx(0xfacc15);
/// Web `amber-400`: the "due today" dot.
pub const AMBER_400: Color = hx(0xfbbf24);

pub fn hex_to_color(hex: &str) -> Option<Color> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::from_rgb(
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
    ))
}

/// The web's Tailwind v4 default type scale from `text-xs` to `text-4xl`, in logical
/// pixels (rem * 16); larger steps are not included. Each size has a matching
/// `LH_*` line height as a multiple of the size.
// The full Tailwind scale is kept to mirror the web, so steps no view uses yet
// (and any a view stops using) are not dead-code warnings.
#[allow(dead_code)]
pub mod type_scale {
    pub const XS: f32 = 12.0;
    pub const SM: f32 = 14.0;
    pub const BASE: f32 = 16.0;
    pub const LG: f32 = 18.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 24.0;
    pub const XXXL: f32 = 30.0;
    pub const XXXXL: f32 = 36.0;

    /// Line height multiples (Tailwind v4: 16/12, 20/14, 24/16, 28/18, 28/20, 32/24, 36/30, 40/36).
    pub const LH_XS: f32 = 16.0 / 12.0;
    pub const LH_SM: f32 = 20.0 / 14.0;
    pub const LH_BASE: f32 = 1.5;
    pub const LH_LG: f32 = 28.0 / 18.0;
    pub const LH_XL: f32 = 28.0 / 20.0;
    pub const LH_XXL: f32 = 32.0 / 24.0;
    pub const LH_XXXL: f32 = 1.2;
    pub const LH_XXXXL: f32 = 40.0 / 36.0;
}

/// The web's Tailwind v4 spacing scale: `N` steps of 0.25rem (4px), named by the Tailwind step.
/// Use for padding, gaps and margins.
// The full Tailwind scale is kept to mirror the web, so steps no view uses yet
// (and any a view stops using) are not dead-code warnings.
#[allow(dead_code)]
pub mod space {
    pub const S0_5: f32 = 2.0;
    pub const S1: f32 = 4.0;
    pub const S1_5: f32 = 6.0;
    pub const S2: f32 = 8.0;
    pub const S2_5: f32 = 10.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
    pub const S5: f32 = 20.0;
    pub const S6: f32 = 24.0;
    pub const S8: f32 = 32.0;
    pub const S10: f32 = 40.0;
    pub const S12: f32 = 48.0;
    pub const S16: f32 = 64.0;
}

/// The web's Tailwind v4 corner radii in logical pixels (rounded-sm = 0.25rem, md = 0.375rem,
/// lg = 0.5rem, xl = 0.75rem, 2xl = 1rem). `FULL` is `rounded-full`: large enough to make a pill.
// The full Tailwind scale is kept to mirror the web, so steps no view uses yet
// (and any a view stops using) are not dead-code warnings.
#[allow(dead_code)]
pub mod radius {
    pub const XS: f32 = 2.0;
    pub const SM: f32 = 4.0;
    pub const MD: f32 = 6.0;
    pub const LG: f32 = 8.0;
    pub const XL: f32 = 12.0;
    pub const XXL: f32 = 16.0;
    pub const FULL: f32 = 9999.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens_for(key: &str) -> &'static Tokens {
        THEMES.iter().find(|t| t.key == key).unwrap()
    }

    #[test]
    fn tint_label_meets_4_5_to_1_for_any_hue() {
        let hues = [
            hx(0x6366f1), hx(0x0ea5e9), hx(0x14b8a6), hx(0x22c55e), hx(0x84cc16),
            hx(0xeab308), hx(0xf97316), hx(0xef4444), hx(0xec4899), hx(0xa855f7),
            hx(0x000000), hx(0xffffff), hx(0x1e1b4b), hx(0xfef9c3),
        ];
        for t in THEMES.iter() {
            for hue in hues {
                let (fill, label) = tint_for(t, hue);
                assert!(
                    contrast_ratio(label, fill) >= 4.5,
                    "{} hue {hue:?}: {:.2}",
                    t.key,
                    contrast_ratio(label, fill)
                );
            }
        }
    }

    #[test]
    fn tile_hue_labels_meet_4_5_to_1_in_every_theme() {
        for t in THEMES.iter() {
            for (i, hue) in tile_hues_for(t).into_iter().enumerate() {
                let (fill, label) = tint_for(t, hue);
                let ratio = contrast_ratio(label, fill);
                assert!(ratio >= 4.5, "{} tile hue {i}: {ratio:.2}:1", t.key);
            }
        }
    }

    #[test]
    fn tint_fill_stays_close_to_the_menu_background() {
        for t in THEMES.iter() {
            let (fill, _) = tint_for(t, hx(0xef4444));
            assert!(contrast_ratio(fill, t.menu) < 2.0, "{}", t.key);
        }
    }

    #[test]
    fn label_on_accent_fill_meets_4_5_to_1() {
        for t in THEMES.iter() {
            for hovered in [false, true] {
                let fill = if hovered { t.accent_hover } else { t.accent };
                let ratio = contrast_ratio(on_accent_for(t, hovered), fill);
                assert!(ratio >= 4.5, "{} hovered={hovered}: {ratio:.2}:1", t.name);
            }
        }
    }

    /// Iced's built-in widgets (`button::primary`, pick list menus) draw
    /// `primary.*.text` on `primary.*.color`.
    #[test]
    fn iced_primary_text_meets_4_5_to_1_on_every_primary_fill() {
        for t in THEMES.iter() {
            let p = extended_palette(t, iced_palette(t)).primary;
            let pairs = [
                ("base", p.base.text, p.base.color),
                ("strong", p.strong.text, p.strong.color),
            ];
            for (what, fg, bg) in pairs {
                let ratio = contrast_ratio(fg, bg);
                assert!(ratio >= 4.5, "{} {what}: {ratio:.2}:1", t.name);
            }
        }
    }

    #[test]
    fn checked_checkbox_mark_meets_4_5_to_1_at_rest_and_hovered() {
        use checkbox::Status;
        for t in THEMES.iter() {
            let theme = Theme::custom_with_fn(t.name, iced_palette(t), |p| extended_palette(t, p));
            for status in [
                Status::Active { is_checked: true },
                Status::Hovered { is_checked: true },
            ] {
                let style = checkbox_style_for(t, &theme, status);
                let iced::Background::Color(fill) = style.background else {
                    panic!("{}: gradient fill", t.name)
                };
                let ratio = contrast_ratio(style.icon_color, fill);
                assert!(ratio >= 4.5, "{} {status:?}: {ratio:.2}:1", t.name);
            }
        }
    }

    #[test]
    fn iced_primary_fills_are_the_theme_accent_pair() {
        for t in THEMES.iter() {
            let p = extended_palette(t, iced_palette(t)).primary;
            assert_eq!(p.base.color, t.accent, "{}", t.name);
            assert_eq!(p.strong.color, t.accent_hover, "{}", t.name);
        }
    }

    #[test]
    fn warm_paper_accent_label_is_dark_not_the_page_background() {
        let t = tokens_for("warm-paper");
        assert_eq!(on_accent_for(t, false), t.gray[0]);
        assert!(contrast_ratio(t.background, t.accent) < 4.5);
    }

    #[test]
    fn default_accent_label_stays_the_dark_page_background() {
        let t = tokens_for("default");
        assert_eq!(on_accent_for(t, false), t.background);
    }

    #[test]
    fn contrast_ratio_of_black_on_white_is_21() {
        assert!((contrast_ratio(hx(0x000000), hx(0xffffff)) - 21.0).abs() < 0.01);
    }

    #[test]
    fn radius_values_match_the_webs_tailwind_radii() {
        use radius::*;
        assert_eq!([XS, SM, MD, LG, XL, XXL], [2.0, 4.0, 6.0, 8.0, 12.0, 16.0]);
        const { assert!(FULL >= 9999.0) };
        // The web's markdown: inline code 0.25rem, images 0.375rem, code blocks 0.5rem.
        assert_eq!([SM, MD, LG], [0.25 * 16.0, 0.375 * 16.0, 0.5 * 16.0]);
    }

    #[test]
    fn spacing_scale_matches_the_webs_tailwind_steps() {
        use space::*;
        let steps = [
            (0.5, S0_5),
            (1.0, S1),
            (1.5, S1_5),
            (2.0, S2),
            (2.5, S2_5),
            (3.0, S3),
            (4.0, S4),
            (5.0, S5),
            (6.0, S6),
            (8.0, S8),
            (10.0, S10),
            (12.0, S12),
            (16.0, S16),
        ];
        for (step, px) in steps {
            assert_eq!(px, step * 4.0, "spacing step {step}");
        }
    }

    const CATALOG_KEYS: [&str; 16] = [
        "default",
        "warm-paper",
        "cool-linen",
        "phosphor-amber",
        "phosphor-green",
        "dusk",
        "brutalist-newsprint",
        "muted-sage",
        "deep-navy",
        "warm-dusk",
        "ink",
        "ocean-floor",
        "ash",
        "chalk",
        "dusk-redux",
        "nervosa",
    ];

    #[test]
    fn choices_list_all_themes_in_catalog_order_by_name() {
        let c = choices();
        assert_eq!(c.len(), 16);
        for (choice, t) in c.iter().zip(THEMES.iter()) {
            assert_eq!(choice.key, t.key);
            assert_eq!(choice.to_string(), t.name);
        }
        assert_eq!(c[0].key, "default");
    }

    #[test]
    fn choice_for_key_resolves_known_and_falls_back_to_default() {
        assert_eq!(choice_for_key("ink").key, "ink");
        assert_eq!(choice_for_key("nope").key, DEFAULT_THEME_KEY);
    }

    fn lum(c: Color) -> f32 {
        0.299 * c.r + 0.587 * c.g + 0.114 * c.b
    }

    /// Restores the default theme on drop, so a failed assertion cannot leak
    /// a non-default theme into other tests.
    struct RestoreDefault;

    impl Drop for RestoreDefault {
        fn drop(&mut self) {
            set_by_key(DEFAULT_THEME_KEY);
        }
    }

    #[test]
    fn default_theme_key_is_the_first_catalog_entry() {
        assert_eq!(DEFAULT_THEME_KEY, "default");
        assert_eq!(THEMES[0].key, DEFAULT_THEME_KEY);
    }

    // The current theme is process-global, so everything touching it runs in one test.
    #[test]
    fn theme_selection_and_read_functions() {
        let _restore = RestoreDefault;
        let keys: Vec<_> = THEMES.iter().map(|t| t.key).collect();
        assert_eq!(keys, CATALOG_KEYS);
        let light: Vec<_> = THEMES.iter().filter(|t| t.light).map(|t| t.name).collect();
        assert_eq!(light, ["Warm Paper", "Cool Linen", "Chalk"]);

        set_by_key(DEFAULT_THEME_KEY);
        let (dark_acc, dark_bg) = (accent(), bg_primary());
        let dark = [
            priority_urgent(),
            priority_high(),
            priority_medium(),
            priority_low(),
            danger(),
            warning(),
            chart_scope(),
            chart_started(),
            chart_completed(),
        ];
        assert_eq!(priority_color(Priority::None), text_muted());
        assert_eq!(project_status_color(ProjectStatus::Started), dark_acc);

        set_by_key("warm-paper");
        assert_ne!(accent(), dark_acc);
        assert_ne!(bg_primary(), dark_bg);
        let light = [
            priority_urgent(),
            priority_high(),
            priority_medium(),
            priority_low(),
            danger(),
            warning(),
            chart_scope(),
            chart_started(),
            chart_completed(),
        ];
        for (d, l) in dark.iter().zip(light.iter()) {
            assert_ne!(d, l);
        }
        assert!(lum(text_primary()) < lum(bg_primary()));
        assert_eq!(priority_color(Priority::None), text_muted());
        assert_eq!(project_status_color(ProjectStatus::Started), accent());
        assert_eq!(project_status_color(ProjectStatus::Cancelled), danger());
        assert_eq!(bg_modal(), bg_secondary());
        assert_eq!(accent_fill(button::Status::Active), accent());
        assert_eq!(accent_fill(button::Status::Hovered), accent_hover());

        let p = iced_theme().palette();
        assert_eq!(p.background, bg_primary());
        assert_eq!(p.text, text_primary());
        assert_eq!(p.primary, accent());
        assert_eq!(p.danger, danger());
        set_by_key(DEFAULT_THEME_KEY);
        assert_ne!(iced_theme().palette().background, p.background);

        // Text strength: strong >= body > secondary in contrast against the
        // background, on every theme.
        for t in THEMES.iter() {
            set_by_key(t.key);
            let contrast = |c: Color| (lum(c) - lum(bg_primary())).abs();
            let (strong, primary, body, secondary) =
                (text_strong(), text_primary(), text_body(), text_secondary());
            assert_eq!(strong, t.gray[0], "{}", t.key);
            assert_eq!(body, t.gray[2], "{}", t.key);
            assert!(contrast(strong) >= contrast(primary), "{} strong", t.key);
            assert!(contrast(primary) >= contrast(body), "{} body", t.key);
            assert!(contrast(body) >= contrast(secondary), "{} secondary", t.key);
            assert!(contrast(body) > 0.4, "{} body readable", t.key);
        }
        set_by_key(DEFAULT_THEME_KEY);

        set_by_key("no-such-theme");
        assert_eq!(tok().key, DEFAULT_THEME_KEY);
        assert_eq!(accent(), dark_acc);
    }

    #[test]
    fn type_scale_matches_the_webs_tailwind_sizes() {
        use type_scale::*;
        let sizes = [XS, SM, BASE, LG, XL, XXL, XXXL, XXXXL];
        assert_eq!(sizes, [12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 30.0, 36.0]);
        let lines = [
            LH_XS, LH_SM, LH_BASE, LH_LG, LH_XL, LH_XXL, LH_XXXL, LH_XXXXL,
        ];
        let px = [16.0, 20.0, 24.0, 28.0, 28.0, 32.0, 36.0, 40.0];
        for ((s, l), want) in sizes.iter().zip(lines).zip(px) {
            assert!((s * l - want).abs() < 0.01, "{s}px line height");
        }
        // The web's markdown headings: h1 1.5rem, h2 1.25rem, h3 1.125rem, h4+ 1rem.
        assert_eq!([XXL, XL, LG, BASE], [24.0, 20.0, 18.0, 16.0]);
    }
}
