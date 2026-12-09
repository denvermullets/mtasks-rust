# Mobile apps are a native UI over a shared Rust core, pinned to tagged core releases

The Android app (and iOS later) is a **Jetpack Compose UI over the desktop app's Rust**, called through UniFFI. It is not a Rust UI and not a Kotlin rewrite. The phone is offline-first like the desktop app, and two sync engines kept in step across two languages is the expensive kind of risk. The Rust UI toolkits that reach Android are unproven for text editing, IME and TalkBack, and Iced won't support mobile at all. Decided in JRAN-10, under the map JRAN-1 (Map: Android app).

Rust owns as much as it can. Kotlin keeps only the UI itself and the parts that touch Android. Rust answers **screen-shaped queries** (a board for a team under a saved view arrives already grouped, sorted, filtered and formatted) and takes **commands** that write locally and queue for sync. Rust owns the tokio runtime, the SQLite connection, the sync queue and the websocket. Kotlin calls `suspend` functions and listens on **one change-event callback** that says which entities changed, then re-runs the affected screen queries. Android lifecycle (Doze, a push waking the app) calls explicit `start_sync` / `stop_sync` on a core object. Kotlin owns screens, navigation, UI state (scroll, sheets, drafts) and platform glue: Keystore, PackageInstaller, CameraX, the share sheet, notifications and (later) the Live connection's foreground service. No FCM (ADR 0015).

## Considered Options

- **All-Rust app (Slint, Dioxus, egui).** One UI for Android and iOS, but unproven for Markdown editing, mentions, IME composition and TalkBack (JRAN-4). Rejected: it gambles parity on the toolkit.
- **All-Kotlin app.** The simplest build, but a second offline sync engine, libghostty-vt over JNI anyway, and nothing that carries to iOS. Rejected.
- **Rust core holds data and logic only; Kotlin does grouping, sorting and display.** A narrower FFI surface, but display logic in two places drifts from desktop parity and would be written a third time for iOS. Rejected.
- **Kotlin drives sync timing and Rust is a passive library.** Rejected: sync correctness would be split across two languages.
- **Git submodule of this repo in each mobile repo.** Rejected: core changes must reach a mobile app only through an explicit, reviewable bump.
- **The FFI crate in each mobile repo.** Rejected: iOS would start over on bindings that already work on Android.
- **The Terminal folded into the tracker core object, or a Kotlin Host client.** Rejected: one ties the Terminal's releases to the tracker's, and the other is a second Host-protocol implementation.

## Consequences

- This repo grows a workspace of shared crates, extracted from `src/` as behaviour-preserving moves (about 48k lines, per JRAN-3):
  - `jait-core`: pure logic.
  - `jait-data`: db, api and sync, with the data dir injected (`dirs` does not resolve on Android).
  - `jait-ffi`: the UniFFI surface for the tracker, shared by Android and iOS.
- The **Terminal companion is separate**. Its own crate and FFI surface (working name `jait-term-ffi`) are extracted from the desktop's existing `host_client/` and `terminal/` code, reusing `jait-proto` and libghostty-vt. Kotlin draws dirty rows in a Compose Canvas or custom View and sends keys and IME text back. Tracker and Terminal release independently.
- **Core releases are git tags** in this repo, such as `core-v0.4.0`. A mobile repo depends on `jait-ffi` (and later `jait-term-ffi`) through a Cargo git dependency pinned to a tag. Picking up core changes is an explicit commit there that bumps the tag and regenerates the bindings. No submodules.
- Android builds the `.so` with cargo-ndk from Gradle, NDK r28+ (16 KB pages). UniFFI is 0.x, so its version is pinned too.
- **Nothing on Android has been built yet.** The first implementation task is a device spike: bundled rusqlite, TLS via `rustls-platform-verifier`, a tokio call, the change callback, tokio-tungstenite, and libghostty-vt on `aarch64-linux-android`. A failure swaps the crate (for example, a Kotlin websocket behind the core's interface), not this decision.
