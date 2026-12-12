//! The desktop's Terminal colours. The palette maths lives in `jait-theme` (ADR 0027);
//! this converts it to the engine's `TermTheme` and picks the active app theme.
use super::types::TermTheme;
use crate::theme;
use jait_theme::TermPalette;

/// A `jait-theme` palette as the engine's `TermTheme`, field for field.
fn to_term_theme(p: TermPalette) -> TermTheme {
    TermTheme {
        fg: p.fg,
        bg: p.bg,
        cursor: p.cursor,
        selection: p.selection,
        light: p.light,
        ansi: p.ansi,
    }
}

/// The Terminal colours for the active app theme. Spawn and live theme changes use this.
pub fn active_term_theme() -> TermTheme {
    to_term_theme(jait_theme::term_theme(theme::tok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_converts_without_loss() {
        for t in theme::THEMES.iter() {
            let p = jait_theme::term_theme(t);
            let tt = to_term_theme(p.clone());
            assert_eq!(
                (tt.fg, tt.bg, tt.cursor, tt.selection, tt.light, tt.ansi),
                (p.fg, p.bg, p.cursor, p.selection, p.light, p.ansi),
                "{}",
                t.key
            );
        }
    }
}
