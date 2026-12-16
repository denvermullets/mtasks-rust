use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use iced::theme::Palette;
use iced::widget::{button, checkbox};
use iced::{Color, Theme};

use jait_core::models::{Priority, ProjectStatus};
use jait_theme as jt;

// The theme data, scales and pure colour maths live in `jait-theme` (ADR 0027).
// This module is the Iced conversion layer plus the desktop's process globals.
pub use jt::{
    choice_for_key, choices, radius, space, type_scale, ThemeChoice, Tokens, DEFAULT_THEME_KEY,
    THEMES, TILE_HUE_COUNT,
};

/// `jait-theme`'s float RGBA color as an Iced `Color` (component for component).
pub const fn to_iced(c: jt::Color) -> Color {
    Color {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

/// An Iced `Color` as `jait-theme`'s color (component for component).
pub const fn from_iced(c: Color) -> jt::Color {
    jt::Color {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The active theme's tokens.
pub fn tok() -> &'static Tokens {
    &THEMES[CURRENT.load(Ordering::Relaxed)]
}

/// Select the current theme by key. An unknown key selects `DEFAULT_THEME_KEY`.
pub fn set_by_key(key: &str) {
    CURRENT.store(jt::index_for_key(key), Ordering::Relaxed);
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

/// WCAG contrast ratio between two opaque colors (1.0 to 21.0).
#[cfg(test)]
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    jt::contrast_ratio(from_iced(a), from_iced(b))
}

/// Label color for text and icons drawn on `fill`: whichever of the page
/// background and `text_strong` contrasts more with it (see `jait_theme::on_fill_for`).
pub fn on_fill_for(t: &Tokens, fill: Color) -> Color {
    to_iced(jt::on_fill_for(t, from_iced(fill)))
}

/// A soft tile of `hue` on the menu background and a label color for it
/// (see `jait_theme::tint_for`).
pub fn tint_for(t: &Tokens, hue: Color) -> (Color, Color) {
    let (fill, label) = jt::tint_for(t, from_iced(hue));
    (to_iced(fill), to_iced(label))
}

/// `tint_for` in the current theme: a (fill, label) pair for `hue`.
pub fn tint(hue: Color) -> (Color, Color) {
    tint_for(tok(), hue)
}

/// Hues for the sidebar's team tiles (see `jait_theme::tile_hues_for`).
pub fn tile_hues_for(t: &Tokens) -> [Color; TILE_HUE_COUNT] {
    jt::tile_hues_for(t).map(to_iced)
}

/// `tile_hues_for` in the current theme.
pub fn tile_hues() -> [Color; TILE_HUE_COUNT] {
    tile_hues_for(tok())
}

/// Label color on the accent fill (`hovered`: on `accent_hover`).
pub fn on_accent_for(t: &Tokens, hovered: bool) -> Color {
    to_iced(jt::on_accent_for(t, hovered))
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
        background: to_iced(tk.background),
        text: text_primary(),
        primary: to_iced(tk.accent),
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
    ext.primary.base = pair(to_iced(tk.accent));
    ext.primary.strong = pair(to_iced(tk.accent_hover));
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
        $($(#[$m])* pub fn $name() -> Color { let t = tok(); to_iced($e(t)) })*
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

// Semantic colors: fixed hues, with a darker set on light themes (see `jait-theme`).
macro_rules! semantic {
    ($($name:ident),*) => {
        $(pub fn $name() -> Color { to_iced(jt::$name(tok())) })*
    };
}

semantic!(
    priority_high,
    priority_medium,
    priority_low,
    danger,
    warning,
    chart_scope,
    chart_started,
    chart_completed
);

/// Code block frame: the same dark color on every theme (see `jait_theme::CODE_BLOCK_BG`).
pub const CODE_BLOCK_BG: Color = to_iced(jt::CODE_BLOCK_BG);
/// Plain text inside a code block frame; legible on `CODE_BLOCK_BG`.
pub const CODE_BLOCK_TEXT: Color = to_iced(jt::CODE_BLOCK_TEXT);

/// Urgent's fixed hue. Only the tests read it; the app gets it through
/// `priority_color`.
#[cfg(test)]
pub fn priority_urgent() -> Color {
    to_iced(jt::priority_urgent(tok()))
}

/// The None priority is drawn in the theme's muted text color.
pub fn priority_none() -> Color {
    to_iced(jt::priority_none(tok()))
}

pub fn project_status_color(status: ProjectStatus) -> Color {
    to_iced(jt::project_status_color(tok(), status))
}

pub fn priority_color(priority: Priority) -> Color {
    to_iced(jt::priority_color(tok(), priority))
}

/// A dashboard row's priority dot (see `jait_theme::priority_dot_color`).
pub fn priority_dot_color(priority: Priority) -> Color {
    to_iced(jt::priority_dot_color(priority))
}

/// Web `red-400`: overdue text and the destructive menu items.
pub const RED_400: Color = to_iced(jt::RED_400);
/// Web `yellow-400`: a board card's "blocking" icon.
pub const YELLOW_400: Color = to_iced(jt::YELLOW_400);
/// Web `amber-400`: the "due today" dot.
pub const AMBER_400: Color = to_iced(jt::AMBER_400);

pub fn hex_to_color(hex: &str) -> Option<Color> {
    jt::hex_to_color(hex).map(to_iced)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(p.base.color, to_iced(t.accent), "{}", t.name);
            assert_eq!(p.strong.color, to_iced(t.accent_hover), "{}", t.name);
        }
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
    // The current theme is process-global, so everything touching it runs in one test.
    #[test]
    fn theme_selection_and_read_functions() {
        let _restore = RestoreDefault;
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
            assert_eq!(strong, to_iced(t.gray[0]), "{}", t.key);
            assert_eq!(body, to_iced(t.gray[2]), "{}", t.key);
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
}
