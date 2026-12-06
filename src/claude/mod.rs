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

use std::path::PathBuf;

/// Where Claude Code keeps its files. The one source of truth: production
/// builds it once (`~/.claude`, `~/.claude.json`) and hands it to everything
/// that reads there; tests build their own pointing at temp folders.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClaudePaths {
    /// Claude Code's home folder (production: `~/.claude`).
    pub home: PathBuf,
    /// Claude Code's `~/.claude.json`; only the plan fields are read.
    pub claude_json: PathBuf,
}

impl ClaudePaths {
    pub fn production() -> Self {
        let user = dirs::home_dir().unwrap_or_default();
        ClaudePaths { home: user.join(".claude"), claude_json: user.join(".claude.json") }
    }

    /// Claude Code's global settings file.
    pub fn settings(&self) -> PathBuf {
        self.home.join("settings.json")
    }
}

pub mod archive;
pub mod figures;
pub mod held;
pub mod kept;
pub mod gauge_store;
pub mod panel;
pub mod price;
pub mod transcript;
pub mod transcript_path;
pub mod usage;
pub mod watcher;
