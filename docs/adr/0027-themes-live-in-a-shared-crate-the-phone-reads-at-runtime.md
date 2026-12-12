# Themes live in a shared crate the phone reads at runtime

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record. Amends ADR 0017.

The phone is restyled to use the desktop's named Themes, kept in step from one source. The desktop's theme data and colour maths move out of `src/theme.rs` into a new Iced-free crate, **`jait-theme`**. The phone reads it at runtime over UniFFI, the same way it reads the rest of the core (ADR 0013).

- **`jait-theme`** holds `Tokens`, `THEMES`, `DEFAULT_THEME_KEY`, the type, space and radius scales, the semantic colours (priority, danger, warning, chart, project status, dependency) and the pure helpers (`luminance`, `contrast_ratio`, `on_fill_for`, `mix`, `tint_for`, `tile_hues_for`, `on_accent_for`, `hex_to_color`). It uses its own float RGBA colour so the desktop's maths stays pixel-identical. It also holds `term_theme`. It depends on `jait-core` only (for `Priority`/`ProjectStatus`), and never on `jait-term`: `jait-term-ffi` converts its output to `jait_term::TermTheme`, so the catalogue doesn't pull in libghostty.
- **Desktop**: `src/theme.rs` becomes a conversion layer that keeps `iced_theme`, `repaint`, `accent_fill`, `on_accent`, the checkbox style and the `tok()`/opacity globals. `active_term_theme` stays on desktop. The extraction is behaviour-preserving and ships in a core tag before any phone work.
- **`jait-ffi`** exposes `list_themes()` (key, name, light), `theme(key)` (raw tokens plus the resolved semantic colours for that Theme's kind) and the helpers as stateless functions. Colours cross the FFI as `u32` ARGB. The mapping onto Material 3 roles is Android's own and lives in Kotlin, so the core carries no platform's role names.
- **`jait-term-ffi`** gains `TermCore.set_theme(key)`. It resolves the key through `term_theme` (an unknown key falls back to `DEFAULT_THEME_KEY`) and applies the palette inside each of the phone's own Emulators, including the ones built from a snapshot, a re-emit or a reconnect. Compose draws the colours the Emulator resolves. The Compose-side default fg/bg remap goes away.
- **Fonts** don't cross the FFI. A Gradle step copies the TTFs and their OFL texts from the pinned core's `assets/fonts` into the APK.

ADR 0017 said `terminal/` (including the palette) stays desktop-only. The palette maths (`term_theme`) now lives in `jait-theme`. The rest of `terminal/` stays desktop-only.

## Considered Options

- **Build-time codegen into Kotlin.** No desktop refactor. Rejected because the helper maths (`on_fill_for`, `tint_for`, `mix`) would either be written a third time in Kotlin, the drift ADR 0013 rejects, or precomputed only for colours known at generation, which leaves out project colours. Each new platform would also need its own generator.
- **The terminal palette over FFI with UI tokens hand-copied.** A smaller refactor, but two sources for one Theme.
- **The desktop pushes its palette over the Host socket.** Rejected because the phone picks its own Theme and doesn't sync it. It would also need a connected Host and do nothing for the non-terminal UI.
- **Rust returns an M3-shaped record.** Rejected because it puts Android's role names in the core iOS will read.

## Consequences

- A program on the Host learns the light/dark scheme from the Host's Emulator (mode 2031), which follows the desktop's Theme, not the phone's. When the phone's Theme is of the other kind, palette and default colours recolour on the phone, but truecolor a program emits arrives as sent and may be low-contrast. This is accepted.
- User themes (`themes/*.toml`, ADR 0025) aren't part of this. They live on the desktop's disk. If a loader is written, it belongs in `jait-theme`.
- New FFI surface means a core tag, an Android bump and regenerated bindings (ADR 0017).
