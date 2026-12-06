//! Which file belongs to which thread of which session, from its path under
//! `projects/`, and the small file helpers the importer needs.
//!
//! - `projects/<dir>/<session>.jsonl` is a session's main thread.
//! - `projects/<dir>/<session>/subagents/agent-<id>.jsonl` is a Subagent.
//! - A name carrying `.superseded-*` or `.orphaned-*` after the base name
//!   (`<session>.jsonl.superseded-1`, `<session>.superseded-1.jsonl`) is an
//!   older copy of the same thread and folds into it.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How many leading bytes of a file are hashed to notice a rewrite.
pub const HASH_BYTES: u64 = 4096;

/// What a transcript file is a part of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Source {
    pub session_id: String,
    /// `None` for the session's main thread.
    pub agent_id: Option<String>,
    /// The thread's base name (the file name without `.jsonl` / `.superseded-*`).
    pub base: String,
    /// The folder holding the file.
    pub dir: PathBuf,
}

impl Source {
    pub fn thread(&self) -> ThreadKey {
        (self.session_id.clone(), self.agent_id.clone())
    }

    /// A Subagent's `agent-<id>.meta.json` sidecar.
    pub fn sidecar(&self) -> Option<PathBuf> {
        self.agent_id.as_ref().map(|_| self.dir.join(format!("{}.meta.json", self.base)))
    }
}

/// (session id, agent id): the unit buckets are kept for.
pub type ThreadKey = (String, Option<String>);

/// The thread base of a transcript file name, or `None` when it is not one.
fn base_of(name: &str) -> Option<&str> {
    let cut = [".superseded-", ".orphaned-"].iter().filter_map(|m| name.find(m)).min();
    if cut.is_none() && !name.ends_with(".jsonl") {
        return None;
    }
    let head = cut.map_or(name, |i| &name[..i]);
    let head = head.strip_suffix(".jsonl").unwrap_or(head);
    (!head.is_empty()).then_some(head)
}

/// What `path` (somewhere under `projects`) is, or `None` for any other file.
pub fn classify(projects: &Path, path: &Path) -> Option<Source> {
    let rel: Vec<&str> = path.strip_prefix(projects).ok()?.iter().map(|c| c.to_str()).collect::<Option<_>>()?;
    let dir = path.parent()?.to_path_buf();
    let base = base_of(rel.last()?)?;
    match rel.as_slice() {
        [_, _] => Some(Source { session_id: base.to_string(), agent_id: None, base: base.to_string(), dir }),
        [_, session, "subagents", _] => Some(Source {
            session_id: (*session).to_string(),
            agent_id: Some(base.strip_prefix("agent-").unwrap_or(base).to_string()),
            base: base.to_string(),
            dir,
        }),
        _ => None,
    }
}

/// Every file of the same thread as `src` that is on disk (the live file and
/// its `.superseded-*` / `.orphaned-*` copies), sorted by name.
pub fn thread_files(src: &Source) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(&src.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().and_then(base_of) == Some(src.base.as_str()))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// Every transcript file under `projects/` (main files, Subagent files and
/// their folded copies): readdir only, no file is opened.
pub fn walk(projects: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let list = |dir: &Path| -> Vec<std::fs::DirEntry> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().collect()
    };
    for folder in list(projects) {
        for entry in list(&folder.path()) {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => out.extend(list(&path.join("subagents")).into_iter().map(|e| e.path())),
                Ok(_) => out.push(path),
                Err(_) => {}
            }
        }
    }
    out.retain(|p| classify(projects, p).is_some());
    out
}

/// Every transcript file of the session whose main file is `main`: the main
/// thread's files and each Subagent's, sorted by path.
pub fn session_files(projects: &Path, main: &Path) -> Vec<PathBuf> {
    let Some(src) = classify(projects, main) else { return Vec::new() };
    let mut files = thread_files(&src);
    let subagents = src.dir.join(&src.session_id).join("subagents");
    let mut subs: Vec<PathBuf> = std::fs::read_dir(subagents)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| classify(projects, p).is_some())
        .collect();
    subs.sort();
    files.extend(subs);
    files
}

/// FNV-1a over `bytes`, as 16 hex digits. Stable across builds, unlike the
/// std hashers, because the value is stored.
pub fn hash(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The first `n` bytes of a file (fewer if it is shorter).
pub fn read_head(path: &Path, n: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    std::fs::File::open(path)?.take(n).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Up to `n` bytes starting at `from`.
pub fn read_range(path: &Path, from: u64, n: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::new();
    f.take(n).read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_classify_into_threads() {
        let p = Path::new("/h/projects");
        let main = classify(p, Path::new("/h/projects/-w-app/abc.jsonl")).unwrap();
        assert_eq!((main.session_id.as_str(), main.agent_id.as_deref()), ("abc", None));
        let sub = classify(p, Path::new("/h/projects/-w-app/abc/subagents/agent-a1.jsonl")).unwrap();
        assert_eq!((sub.session_id.as_str(), sub.agent_id.as_deref()), ("abc", Some("a1")));
        assert_eq!(sub.sidecar().unwrap(), Path::new("/h/projects/-w-app/abc/subagents/agent-a1.meta.json"));
        for folded in ["abc.jsonl.superseded-1", "abc.jsonl.orphaned-2", "abc.superseded-3.jsonl"] {
            let s = classify(p, &Path::new("/h/projects/-w-app").join(folded)).unwrap();
            assert_eq!((s.session_id.as_str(), s.agent_id), ("abc", None), "{folded}");
        }
        assert!(classify(p, Path::new("/h/projects/-w-app/abc/subagents/agent-a1.meta.json")).is_none());
        assert!(classify(p, Path::new("/h/projects/-w-app/notes.txt")).is_none());
        assert!(classify(p, Path::new("/elsewhere/abc.jsonl")).is_none());
    }
}
