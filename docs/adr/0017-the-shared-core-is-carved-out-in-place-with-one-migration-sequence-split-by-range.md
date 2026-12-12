# The shared core is carved out in place, with one migration sequence split by range

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

ADR 0013 puts `jait-core`, `jait-data` and `jait-ffi` in a workspace in `mtasks-rusty`. This record settles how they get there without hurting the desktop app. Decided in JRAN-14, under the map JRAN-1 (Map: Android app).

## Order of moves

0. **Device spike first**, in the Android repo: a throwaway crate with the same pins (rusqlite bundled, reqwest + rustls, tokio, tokio-tungstenite, a UniFFI callback) built for `aarch64-linux-android`. No desktop code. A crate that fails is swapped before `jait-data` is shaped around it. libghostty-vt waits for the Terminal phase.
1. **Untangle in place**, inside the one desktop crate: `db::open_at(path)` with the data dir injected and `dirs` resolved only at the desktop edge (same for the file cache and outbox roots); `TabId` and the pure part of `body_hover` move out of UI modules; `rusqlite` writers move out of `api/dto.rs`; `sync/banner.rs` goes behind a notifier trait.
2. **Extract `jait-core`** (models and pure logic) to `crates/jait-core`.
3. **Extract `jait-data`** (db minus desktop tables, api, sync, the migration runner) to `crates/jait-data`.
4. **Add `jait-ffi`** and tag the first core release.

Steps 1–3 each ship as an ordinary, behaviour-preserving desktop release.

## Migrations

No existing migration mixes shared and desktop-only tables, so the history splits cleanly without renumbering:

- **Shared** (owned by `jait-data`): 1–35, 42 (sidebar groups and team order, mirrored from `GET /me`), 43, 44, 51.
- **Desktop-only** (stay in the desktop crate): 36–41, 45–50, 52–56.

There is **one runner** in `jait-data` and **one `schema_migrations` table**. The runner takes the shared list plus a list the app supplies. Existing desktop databases see no change. New versions are numbered by range: **shared 57–999, desktop-only 1000+, Android-only 2000+** (iOS would take its own range). A test fails if two lists share a number. A fresh phone runs only the shared list.

## Crates and releases

- The desktop app consumes the crates as **path dependencies** in the existing workspace. Shared pins (rusqlite, tokio, reqwest, serde, chrono, uuid) move to `[workspace.dependencies]`. `jait-ffi` is a member but not a default member, so a plain desktop `cargo build` skips UniFFI.
- The first tag is **`core-v0.1.0`**: open the DB at a path, set token and base URL, `start_sync`/`stop_sync`, the change-event callback, and one screen query (the team list) to prove the path end to end. Core tags are semver, independent of the desktop app's version. On 0.x a breaking FFI change bumps the minor. Tags are cut by hand when a mobile app needs a new surface; while iterating, the Android repo may point at a local path and switch back to a tag before merging.

## Terminal line

A new UI-free crate, **`jait-host-client`**, takes the Host client logic from `host_client/` (connection, attach, holder, roster, pair, devices, terminals, tabs, resume, report). The iced subscription glue (`connection.rs`, `link.rs`, `mod.rs`), `quit`, `login_item`, `update` and `foreground`/`background` stay on desktop. `jait-term-ffi` wraps `jait-host-client` + `jait-term` + `jait-proto`. `terminal/` (panes, panels, chips, palette) stays desktop-only (except the palette maths, `term_theme`, which moves to `jait-theme` under ADR 0027). This extraction happens in the Terminal companion phase, not before `core-v0.1.0`.

## Considered Options

- **Extract first, spike later.** Rejected: a crate failing on the NDK would reshape `jait-data` after the fact.
- **A big-bang move into crates.** Rejected: one large desktop release that is hard to bisect.
- **A separate migration tracking table per app.** Rejected: every existing desktop database would need a one-time move of version rows.
- **Renumber or squash history into a new shared baseline.** Rejected: existing desktop databases would need a recognition step; the clean split makes it unnecessary.
- **Extract `jait-host-client` now.** Rejected: the tracker ships first and the Host is paused.

## Consequences

- Every new migration must pick its range; the duplicate-number test guards it.
- Adding a phone screen means: a query in `jait-data`, exposure in `jait-ffi`, a tag, a bump in the Android repo. iOS follows the same loop over the same tags.
