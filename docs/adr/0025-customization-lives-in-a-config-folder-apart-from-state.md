# Customization lives in a Config folder, apart from secrets and state

Decided in JRST-885, under the map JRST-881 (Wayfinder map: Full customization). Today `config.toml` in `~/Library/Application Support/<APP_DIR>/` mixes four things: the API token, sync and session fields, state the app remembers between launches, and preferences. The app rewrites it on almost every change. Customization (Layouts, themes, keys, fonts) has to live in plain files that a person or an agent edits, that can sit in a dotfiles repo, and that can be copied to another Mac. So it gets its own **Config folder**, kept apart from secrets and state.

- **Where.** `~/.config/jait/`, or `~/.config/jait-dev/` for dev builds. `$XDG_CONFIG_HOME` is respected and `JAIT_CONFIG_DIR` overrides it. Secrets and state stay in Application Support. The leftover file is renamed from `config.toml` to `state.toml` (still 0600) by a one-time migration at launch.
- **Format.** TOML for every file, Layouts included: `settings.toml`, `keys.toml`, `layouts/<name>.toml`, `themes/<name>.toml` and `AGENTS.md`. A Layout's or theme's name is its file stem.
- **What belongs there.** A field goes in only if a person chose it on purpose and would want it on another Mac: theme, fonts, terminal font size, window opacity and blur, native notifications, project cards stacked, auto-check for updates. The sidebar and Terminal-panel arrangement fields move into Layouts. Sign-in details, sync and session fields, the window frame, collapsed and open flags, board display options and filters (keyed by local UUIDs), and the updater's runtime state stay in `state.toml`.
- **The app never changes these files on its own.** State changes never write to the Config folder, so a dotfiles repo doesn't fill up with diffs. Defaults live only in the binary, and the app creates nothing there unless asked. An "Open config folder" command creates the folder with `AGENTS.md` and a commented example `settings.toml`. The migration writes `settings.toml` only for preferences that differ from the defaults.
- **Symlinks.** Both a symlinked folder and symlinked single files work. JAIT never writes through a symlink. If it would need to, it refuses and shows an error.

## Considered Options

- **Keep everything in Application Support.** Rejected: the path is hidden, has a space in it, and is awkward for dotfiles managers to symlink. It would also put shareable files next to the API token.
- **Shared config and state in one file, as today.** Rejected: the app rewrites it constantly, so it can't go in a dotfiles repo, and it holds the token.
- **JSON (as herdr uses) or KDL for Layouts (as Zellij uses).** Rejected: JSON has no comments, which people and agents both rely on to explain an edit. KDL adds a second parser and a second syntax to document. The cost is that the Layout schema has to design a split tree that reads well in TOML.

## Consequences

- Whether the Settings UI writes `settings.toml`, and how that coexists with hand edits, is still open on the map. Whatever is decided has to respect "never write through a symlink".
- Dev and release builds keep separate Config folders, just as `APP_DIR` already keeps their data separate.
