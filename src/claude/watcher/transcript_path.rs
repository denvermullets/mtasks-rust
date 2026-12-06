//! Where a session's transcript lives: `projects/<cwd with / as ->/<id>.jsonl`.

use std::path::{Path, PathBuf};

/// The folder name Claude Code gives a working directory: `/` becomes `-`.
pub fn project_dir_name(cwd: &str) -> String {
    cwd.replace('/', "-")
}

/// The same with every character other than a letter, digit or `-` also
/// turned into `-` (Claude Code does this for dots and underscores).
fn project_dir_name_lossy(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect()
}

/// The transcript file, if it exists. First the folder named after `cwd`,
/// then any `projects/*/<id>.jsonl` (the folder encoding is not fully
/// verified, and `cwd` can be missing).
pub fn resolve(claude_home: &Path, cwd: Option<&str>, session_id: &str) -> Option<PathBuf> {
    let projects = claude_home.join("projects");
    let file = format!("{session_id}.jsonl");
    if let Some(cwd) = cwd {
        for dir in [project_dir_name(cwd), project_dir_name_lossy(cwd)] {
            let candidate = projects.join(dir).join(&file);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    std::fs::read_dir(&projects)
        .ok()?
        .flatten()
        .map(|dir| dir.path().join(&file))
        .find(|candidate| candidate.is_file())
}

/// A file's modified time, epoch milliseconds.
pub fn modified_ms(path: Option<&Path>) -> Option<i64> {
    let modified = std::fs::metadata(path?).ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_millis() as i64)
}
