//! The Terminal core: a PTY engine and the `Emulator`, with no Iced and no app
//! modules (docs/adr/0002). The app runs it in-process; `jait-host` links it too.
//!
//! - `types`: plain data (`Frame`, `TermTheme`, `Signal`, input types, `SpawnConfig`, ...).
//! - `engine`: `Engine` (PTY + three threads), `Cmd`, `Wake`, `Foreground`.
//! - `engine::emulator`: `Emulator`, all the libghostty-vt work, fed bytes with no PTY.
//! - `sampler`, `program`, `activity`: CPU sampling and foreground program detection.
//! - `attention`, `status`: the Need badge fold and the Needs you / Working / Idle rules.
//! - `git`: a Terminal's repo state for the pane's git bar (probe + parsers, no Iced).
//! - `reemit`: the VT re-emit encode, the snapshot fallback (ADR 0009).
//! - `pointer`: pointer routing rules. `contrast`: the draw-time contrast floor.
//!
//! Only `engine.rs` and `engine/` name `libghostty-vt` and `portable-pty`.
pub mod activity;
pub mod attention;
pub mod contrast;
pub mod engine;
pub mod git;
pub mod links;
pub mod pointer;
pub mod reemit;
pub use engine::snapshot;
pub mod program;
pub mod sampler;
pub mod status;
pub mod types;

pub use types::*;
