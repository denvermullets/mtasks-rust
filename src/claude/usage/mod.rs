//! See `crate::claude` module docs.
//!
//! Usage comes only from Claude Code's status line (ADR 0006). The Usage
//! script (JRST-675) keeps `rate_limits` from the status-line JSON and writes
//! it to the Usage file; the watcher reads that file (`reading`).
//!
//! # The Usage file (the contract between the script and the reader)
//!
//! Path: [`usage_file_path`] (`<app data folder>/claude-usage.json`),
//! written by temp file + rename only when the content changed. A JSON
//! object:
//!
//! ```json
//! { "rate_limits": { "five_hour": { "used_percentage": 42.0, "resets_at": 1796559000 },
//!                    "seven_day": { "used_percentage": 13.5, "resets_at": 1797000000 } },
//!   "context_window_size": 200000 }
//! ```
//!
//! `context_window_size` is the model's context window in tokens, or `null`
//! when Claude Code didn't report it.
//!
//! `resets_at` is epoch seconds, `used_percentage` is 0-100, either window may
//! be missing, unknown keys are ignored. A file whose `rate_limits` is missing,
//! `null`, empty or has neither window means "no plan usage" (API key,
//! Console, Bedrock, Vertex, logged out). The reading time is the file's
//! modified time. The script itself is [`script_path`]; its presence is what
//! "Usage is set up" means to the reader, so Remove deleting it flips the
//! watcher to `NotSetUp`. `script` owns the script text and Set up / Remove
//! in Claude's settings.

pub mod reading;
mod script;

pub use script::{is_set_up, remove, set_up};
#[allow(unused_imports)]
pub use script::{write_script, SCRIPT};

use std::path::{Path, PathBuf};

/// The Usage file's name inside the app data folder.
pub const USAGE_FILE_NAME: &str = "claude-usage.json";
/// The Usage script's name inside the app data folder.
pub const SCRIPT_FILE_NAME: &str = "claude-usage.sh";

/// Where the Usage script writes the account's `rate_limits`.
pub fn usage_file_path(app_data: &Path) -> PathBuf {
    app_data.join(USAGE_FILE_NAME)
}

/// Where the app writes the Usage script.
pub fn script_path(app_data: &Path) -> PathBuf {
    app_data.join(SCRIPT_FILE_NAME)
}
