//! Claude module: everything read from Claude Code's files (project 348).
//! Local to this device only; nothing here is ever synced.
//!
//! Submodules (one per area, so parallel tickets don't collide):
//! - `price`: bundled per-model price table, model-id resolution, per-message cost.
//! - `transcript`: tolerant JSONL line reader, session metadata, Subagents, display rows.
//! - `figures`: Context and Cache figures (pure).
//! - `watcher`: the background Claude watcher (pid files, tailing, cadence, events).
//! - `usage`: Usage script, Usage file reading, Set up / Remove of the status line.
//! - `archive`: Session archive import (buckets, cursors, flushes).

pub mod archive;
pub mod figures;
pub mod held;
pub mod kept;
pub mod gauge_store;
pub mod pane;
pub mod price;
pub mod transcript;
pub mod usage;
pub mod watcher;
