//! The one place that knows the `projects/` layout, shared by the watcher, the
//! archive and `kept`:
//!
//! - `projects/<cwd with / as ->/<session>.jsonl` is a session's main thread.
//! - `projects/<dir>/<session>/subagents/agent-<id>.jsonl` is a Subagent.
//! - A name carrying `.superseded-*` or `.orphaned-*` after the base name is an
//!   older copy of the same thread and folds into it.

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

/// A Subagent file's id: `agent-<id>` -> `<id>` (a name without the prefix is its own id).
pub fn agent_id_from_stem(stem: &str) -> &str {
    stem.strip_prefix("agent-").unwrap_or(stem)
}

/// The thread base of a transcript file name, or `None` when it is not one.
pub fn base_of(name: &str) -> Option<&str> {
    let cut = [".superseded-", ".orphaned-"].iter().filter_map(|m| name.find(m)).min();
    if cut.is_none() && !name.ends_with(".jsonl") {
        return None;
    }
    let head = cut.map_or(name, |i| &name[..i]);
    let head = head.strip_suffix(".jsonl").unwrap_or(head);
    (!head.is_empty()).then_some(head)
}

/// What a path under `projects/` names: which session, which thread of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadId {
    pub session_id: String,
    /// `None` for the session's main thread.
    pub agent_id: Option<String>,
    /// The thread's base name (the file name without `.jsonl` / `.superseded-*`).
    pub base: String,
}

/// The session and agent id of `path` (somewhere under `projects`), or `None`
/// for any other file.
pub fn thread_of(projects: &Path, path: &Path) -> Option<ThreadId> {
    let rel: Vec<&str> = path.strip_prefix(projects).ok()?.iter().map(|c| c.to_str()).collect::<Option<_>>()?;
    let base = base_of(rel.last()?)?;
    match rel.as_slice() {
        [_, _] => Some(ThreadId { session_id: base.to_string(), agent_id: None, base: base.to_string() }),
        [_, session, "subagents", _] => Some(ThreadId {
            session_id: (*session).to_string(),
            agent_id: Some(agent_id_from_stem(base).to_string()),
            base: base.to_string(),
        }),
        _ => None,
    }
}
