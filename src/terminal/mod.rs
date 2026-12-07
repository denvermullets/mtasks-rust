//! Terminals in the app: the Host owns every shell (ADR 0007); the app keeps a
//! mirror per Terminal, draws it, and sends input as Host calls. The engine
//! lives in `crates/jait-term` and only the Host runs it.
// Leftovers from the local-shell path (pane_tree::from_json, Roster::add, drag-hold, ...) are
// only used by tests now; S8 deletes or test-gates them and drops this allow.
#![allow(dead_code)]
pub mod age;
mod chip_drag;
pub mod claude_panel;
pub use jait_term::git;
mod input;
pub mod mirror;
mod palette;
pub mod pane_tree;
pub mod panel;
mod roster;
mod state;
mod types;

pub use jait_term::{attention, program, status};
pub use attention::Need;
pub use jait_term::links;
pub use jait_term::pointer;
pub use palette::active_term_theme;
pub use state::{HostOp, TerminalMessage, TerminalState};
pub use types::*;

/// A folder for a message: under home it reads "~/dev/api".
pub fn display_path(dir: &std::path::Path) -> String {
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if !home.as_os_str().is_empty() => match dir.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => dir.display().to_string(),
        },
        _ => dir.display().to_string(),
    }
}

#[cfg(test)]
mod tests;
