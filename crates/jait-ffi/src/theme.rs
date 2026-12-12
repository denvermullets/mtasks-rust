//! The shared Themes (ADR 0027, JRAN-245). Kotlin builds its own Material 3 mapping, so
//! nothing here is M3-shaped: the Themes' raw tokens, the semantic colors resolved for a
//! Theme's kind, and the stateless colour helpers, all from `jait-theme` (the same crate
//! the desktop draws with).
//!
//! Colors cross as `u32` ARGB (`0xAARRGGBB`, alpha always `0xFF` for catalogue colors);
//! arrays cross as `Vec`. No state, no `JaitCore` handle: call these from anywhere.

use jait_core::models::{Priority, ProjectStatus};
use jait_theme as t;

/// One row of the Theme picker.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeSummary {
    pub key: String,
    pub name: String,
    /// True for a light Theme (it uses the darker semantic colors).
    pub light: bool,
}

/// A Theme's tokens and its semantic colors resolved for its kind (light or dark).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Theme {
    pub key: String,
    pub name: String,
    pub light: bool,

    // Raw tokens.
    pub menu: u32,
    pub background: u32,
    pub foreground: u32,
    pub context_foreground: u32,
    pub highlight: u32,
    pub stroke: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub hover_highlight: u32,
    /// The text grays, gray-100 first (index 0, the strongest text) to gray-900.
    pub gray: Vec<u32>,
    /// Dependency colors: blocks, blocked-by, relates, duplicates.
    pub dep: Vec<u32>,

    // Semantic colors.
    pub priority_urgent: u32,
    pub priority_high: u32,
    pub priority_medium: u32,
    pub priority_low: u32,
    /// The None priority: the Theme's muted text gray.
    pub priority_none: u32,
    pub danger: u32,
    pub warning: u32,
    pub chart_scope: u32,
    pub chart_started: u32,
    pub chart_completed: u32,
    pub project_backlog: u32,
    pub project_started: u32,
    pub project_paused: u32,
    pub project_completed: u32,
    pub project_cancelled: u32,
}

/// A soft tile fill and the label color that reads on it (`tint_for`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Tint {
    pub fill: u32,
    pub label: u32,
}

fn to_argb(c: t::Color) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    0xFF00_0000 | (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

fn from_argb(v: u32) -> t::Color {
    let ch = |shift: u32| ((v >> shift) & 0xFF) as f32 / 255.0;
    t::Color { r: ch(16), g: ch(8), b: ch(0), a: ch(24) }
}

fn tokens(key: &str) -> &'static t::Tokens {
    &t::THEMES[t::index_for_key(key)]
}

/// Every Theme (key, name, light) in the desktop's catalogue order.
#[uniffi::export]
pub fn list_themes() -> Vec<ThemeSummary> {
    t::THEMES
        .iter()
        .map(|x| ThemeSummary { key: x.key.to_string(), name: x.name.to_string(), light: x.light })
        .collect()
}

/// The Theme for `key`. An unknown key returns the Theme of `DEFAULT_THEME_KEY`
/// ("default"), as the desktop does for an unrecognised config value.
#[uniffi::export]
pub fn theme(key: String) -> Theme {
    let x = tokens(&key);
    let p = |pr| to_argb(t::priority_color(x, pr));
    let s = |st| to_argb(t::project_status_color(x, st));
    Theme {
        key: x.key.to_string(),
        name: x.name.to_string(),
        light: x.light,
        menu: to_argb(x.menu),
        background: to_argb(x.background),
        foreground: to_argb(x.foreground),
        context_foreground: to_argb(x.context_foreground),
        highlight: to_argb(x.highlight),
        stroke: to_argb(x.stroke),
        accent: to_argb(x.accent),
        accent_hover: to_argb(x.accent_hover),
        hover_highlight: to_argb(x.hover_highlight),
        gray: x.gray.iter().copied().map(to_argb).collect(),
        dep: x.dep.iter().copied().map(to_argb).collect(),
        priority_urgent: p(Priority::Urgent),
        priority_high: p(Priority::High),
        priority_medium: p(Priority::Medium),
        priority_low: p(Priority::Low),
        priority_none: p(Priority::None),
        danger: to_argb(t::danger(x)),
        warning: to_argb(t::warning(x)),
        chart_scope: to_argb(t::chart_scope(x)),
        chart_started: to_argb(t::chart_started(x)),
        chart_completed: to_argb(t::chart_completed(x)),
        project_backlog: s(ProjectStatus::Backlog),
        project_started: s(ProjectStatus::Started),
        project_paused: s(ProjectStatus::Paused),
        project_completed: s(ProjectStatus::Completed),
        project_cancelled: s(ProjectStatus::Cancelled),
    }
}

/// The label color for text and icons drawn on `fill` in Theme `theme_key`: the page
/// background or the strongest text gray, whichever contrasts more. Unknown key: default.
#[uniffi::export]
pub fn on_fill_for(theme_key: String, fill: u32) -> u32 {
    to_argb(t::on_fill_for(tokens(&theme_key), from_argb(fill)))
}

/// A soft tile of `hue` on Theme `theme_key`'s menu background, with a label that reads
/// at 4.5:1 on it. Unknown key: default.
#[uniffi::export]
pub fn tint_for(theme_key: String, hue: u32) -> Tint {
    let (fill, label) = t::tint_for(tokens(&theme_key), from_argb(hue));
    Tint { fill: to_argb(fill), label: to_argb(label) }
}

/// `a` moved `amount` (0.0 to 1.0) of the way toward `b`; opaque.
#[uniffi::export]
pub fn mix(a: u32, b: u32, amount: f32) -> u32 {
    to_argb(t::mix(from_argb(a), from_argb(b), amount))
}

/// WCAG contrast ratio between two opaque colors (1.0 to 21.0).
#[uniffi::export]
pub fn contrast_ratio(a: u32, b: u32) -> f32 {
    t::contrast_ratio(from_argb(a), from_argb(b))
}

/// The six hues for team tiles, drawn from Theme `theme_key`'s own colors. Unknown key: default.
#[uniffi::export]
pub fn tile_hues_for(theme_key: String) -> Vec<u32> {
    t::tile_hues_for(tokens(&theme_key)).into_iter().map(to_argb).collect()
}

/// A project's `#rrggbb` (the `#` optional) as opaque ARGB; `None` if it isn't six hex digits.
#[uniffi::export]
pub fn hex_to_color(hex: String) -> Option<u32> {
    t::hex_to_color(&hex).map(to_argb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_themes_is_the_catalogue_in_order() {
        let list = list_themes();
        assert_eq!(list.len(), 16);
        assert_eq!(list[0].key, "default");
        assert!(!list[0].light);
        for (row, x) in list.iter().zip(t::THEMES.iter()) {
            assert_eq!((row.key.as_str(), row.name.as_str(), row.light), (x.key, x.name, x.light));
        }
        assert_eq!(list.iter().filter(|r| r.light).count(), t::THEMES.iter().filter(|x| x.light).count());
        assert!(list.iter().any(|r| r.light) && list.iter().any(|r| !r.light));
    }

    #[test]
    fn dark_theme_resolves_dark_semantics_and_literal_tokens() {
        let d = theme("default".into());
        assert!(!d.light);
        // Known-good literals from the Tailwind dark set.
        assert_eq!(d.gray[0], 0xFFF3F4F6);
        assert_eq!(d.gray.len(), 9);
        assert_eq!(d.dep, vec![0xFFA855F7, 0xFF3B82F6, 0xFF22C55E, 0xFFEAB308]);
        assert_eq!(d.priority_low, 0xFF3BBA87);
        assert_eq!(d.priority_none, d.gray[4]);
        assert_eq!(d.project_started, d.accent);
        assert_eq!(d.project_cancelled, d.danger);
        assert_eq!(d.project_completed, d.priority_low);
    }

    #[test]
    fn light_theme_resolves_light_semantics() {
        let l = theme("warm-paper".into());
        assert!(l.light);
        assert_eq!(l.danger, 0xFFDC2626);
        assert_eq!(l.priority_high, 0xFFC2410C);
        assert_eq!(l.warning, 0xFFB45309);
        assert_eq!(l.chart_completed, 0xFF0F766E);
        assert_eq!(l.dep, vec![0xFF9333EA, 0xFF2563EB, 0xFF16A34A, 0xFFB45309]);
        assert_eq!(l.project_paused, l.priority_high);
    }

    #[test]
    fn every_theme_round_trips_its_tokens() {
        for (i, x) in t::THEMES.iter().enumerate() {
            let th = theme(x.key.to_string());
            assert_eq!(th.key, x.key, "theme {i}");
            assert_eq!(th.accent, to_argb(x.accent));
            assert_eq!(th.background, to_argb(x.background));
            assert_eq!(th.hover_highlight, to_argb(x.hover_highlight));
            assert_eq!(th.gray.len(), 9);
            assert!(th.gray.iter().chain(&th.dep).all(|c| c >> 24 == 0xFF));
        }
    }

    #[test]
    fn unknown_key_returns_the_default_theme() {
        assert_eq!(theme("no-such-theme".into()), theme(t::DEFAULT_THEME_KEY.into()));
        assert_eq!(theme(String::new()).key, "default");
    }

    #[test]
    fn helpers_agree_with_jait_theme() {
        let th = &t::THEMES[t::index_for_key("warm-paper")];
        let fill = to_argb(th.accent);
        assert_eq!(on_fill_for("warm-paper".into(), fill), to_argb(t::on_fill_for(th, th.accent)));
        // Warm Paper's orange takes the dark gray[0], not the light page background.
        assert_eq!(on_fill_for("warm-paper".into(), fill), to_argb(th.gray[0]));

        let hue = 0xFF3B82F6;
        let (f, l) = t::tint_for(th, from_argb(hue));
        assert_eq!(tint_for("warm-paper".into(), hue), Tint { fill: to_argb(f), label: to_argb(l) });

        let hues: Vec<u32> = t::tile_hues_for(th).into_iter().map(to_argb).collect();
        assert_eq!(tile_hues_for("warm-paper".into()), hues);
        assert_eq!(hues.len(), t::TILE_HUE_COUNT);
    }

    #[test]
    fn mix_and_contrast_match_known_values() {
        assert_eq!(mix(0xFF000000, 0xFFFFFFFF, 0.0), 0xFF000000);
        assert_eq!(mix(0xFF000000, 0xFFFFFFFF, 1.0), 0xFFFFFFFF);
        assert_eq!(mix(0xFF000000, 0xFFFFFFFF, 0.5), 0xFF808080);
        assert!((contrast_ratio(0xFF000000, 0xFFFFFFFF) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(0xFF777777, 0xFF777777) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn hex_to_color_parses_project_colors() {
        assert_eq!(hex_to_color("#ff8800".into()), Some(0xFFFF8800));
        assert_eq!(hex_to_color("00ff00".into()), Some(0xFF00FF00));
        assert_eq!(hex_to_color("#fff".into()), None);
        assert_eq!(hex_to_color("zzzzzz".into()), None);
    }
}
