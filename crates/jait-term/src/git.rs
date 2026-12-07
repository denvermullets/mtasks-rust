//! A Terminal's git state for its pane's git bar (JRST-616), with no Iced.
//!
//! `live_cwd` reads the shell's current folder from its pid, so a `cd` is
//! followed without shell integration. `repo_root` finds the work tree by
//! walking up for `.git`, so a folder outside any repo never runs git (on a
//! Mac without the developer tools, running `/usr/bin/git` offers to install
//! them). `read` runs git and is blocking: call it off the UI thread.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What kind of change a file has, on one side (staged or in the work tree).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
}

impl Change {
    fn from_code(c: u8) -> Option<Change> {
        Some(match c {
            b'M' => Change::Modified,
            b'A' => Change::Added,
            b'D' => Change::Deleted,
            b'R' => Change::Renamed,
            b'C' => Change::Copied,
            b'T' => Change::TypeChanged,
            _ => return None,
        })
    }

    /// One letter, as `git status --short` shows it.
    pub fn letter(self) -> &'static str {
        match self {
            Change::Modified => "M",
            Change::Added => "A",
            Change::Deleted => "D",
            Change::Renamed => "R",
            Change::Copied => "C",
            Change::TypeChanged => "T",
        }
    }
}

/// One changed file in one group. `lines` is (added, deleted) when git
/// counted them; binary files and untracked files have none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub change: Option<Change>,
    pub lines: Option<(u32, u32)>,
}

/// An operation git is in the middle of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Rebasing,
    Merging,
    CherryPicking,
    Reverting,
    Bisecting,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Operation::Rebasing => "Rebasing",
            Operation::Merging => "Merging",
            Operation::CherryPicking => "Cherry-picking",
            Operation::Reverting => "Reverting",
            Operation::Bisecting => "Bisecting",
        }
    }
}

/// Where HEAD is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    /// Detached, at this short commit (`None` before the first commit).
    Detached(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitStatus {
    pub head: Option<Head>,
    /// (ahead, behind) its upstream; `None` without one.
    pub ahead_behind: Option<(u32, u32)>,
    pub staged: Vec<FileChange>,
    pub modified: Vec<FileChange>,
    pub untracked: Vec<FileChange>,
    pub conflicted: Vec<FileChange>,
    pub operation: Option<Operation>,
}

impl GitStatus {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.modified.is_empty() && self.untracked.is_empty() && self.conflicted.is_empty()
    }
}

/// The shell's current folder. `None` once the process is gone.
#[cfg(target_os = "macos")]
pub fn live_cwd(pid: u32) -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: the buffer is a zeroed `proc_vnodepathinfo` of exactly `size` bytes.
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // `vip_path` is one MAXPATHLEN buffer, NUL-terminated, split in 32 rows.
    // SAFETY: the rows are contiguous `c_char`s and the kernel terminates the path.
    let flat: &[libc::c_char] = unsafe {
        std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast(), 32 * 32)
    };
    let bytes: Vec<u8> = flat.iter().map(|c| *c as u8).collect();
    let path = CStr::from_bytes_until_nul(&bytes).ok()?;
    let path = Path::new(std::ffi::OsStr::from_bytes(path.to_bytes()));
    (!path.as_os_str().is_empty()).then(|| path.to_path_buf())
}

#[cfg(not(target_os = "macos"))]
pub fn live_cwd(_pid: u32) -> Option<PathBuf> {
    None
}

/// The work tree `dir` is in: the nearest folder at or above it holding a
/// `.git` (a folder, or the file a worktree or submodule has).
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        // Never take the index lock: the person may be running git themselves.
        .arg("--no-optional-locks")
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// The git state of the work tree `dir` is in, or `None` when git can't read
/// it. Blocking: it runs git up to four times.
pub fn read(dir: &Path) -> Option<GitStatus> {
    let git_dir = git(dir, &["rev-parse", "--absolute-git-dir"])?;
    let git_dir = PathBuf::from(String::from_utf8_lossy(&git_dir).trim());
    let raw = git(dir, &["status", "--porcelain=v2", "--branch", "-z"])?;
    let mut status = parse_status(&raw);
    let unstaged = git(dir, &["diff", "--numstat", "-z"]).map(|b| parse_numstat(&b)).unwrap_or_default();
    let staged = git(dir, &["diff", "--cached", "--numstat", "-z"]).map(|b| parse_numstat(&b)).unwrap_or_default();
    for f in &mut status.modified {
        f.lines = unstaged.get(&f.path).copied().flatten();
    }
    for f in &mut status.staged {
        f.lines = staged.get(&f.path).copied().flatten();
    }
    status.operation = operation(&|name| git_dir.join(name).exists());
    Some(status)
}

/// The operation in progress, from which marker files the git dir holds.
pub fn operation(exists: &dyn Fn(&str) -> bool) -> Option<Operation> {
    if exists("rebase-merge") || exists("rebase-apply") {
        Some(Operation::Rebasing)
    } else if exists("MERGE_HEAD") {
        Some(Operation::Merging)
    } else if exists("CHERRY_PICK_HEAD") {
        Some(Operation::CherryPicking)
    } else if exists("REVERT_HEAD") {
        Some(Operation::Reverting)
    } else if exists("BISECT_LOG") {
        Some(Operation::Bisecting)
    } else {
        None
    }
}

/// `git status --porcelain=v2 --branch -z`.
pub fn parse_status(raw: &[u8]) -> GitStatus {
    let mut s = GitStatus::default();
    let mut oid: Option<String> = None;
    let mut detached = false;
    let mut records = raw.split(|b| *b == 0).map(|r| String::from_utf8_lossy(r).into_owned());
    while let Some(rec) = records.next() {
        if let Some(rest) = rec.strip_prefix("# ") {
            let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
            match key {
                "branch.oid" if value != "(initial)" => oid = Some(value.chars().take(7).collect()),
                "branch.head" if value == "(detached)" => detached = true,
                "branch.head" => s.head = Some(Head::Branch(value.to_string())),
                "branch.ab" => {
                    let mut parts = value.split(' ');
                    let a = parts.next().and_then(|p| p.strip_prefix('+')?.parse().ok());
                    let b = parts.next().and_then(|p| p.strip_prefix('-')?.parse().ok());
                    if let (Some(a), Some(b)) = (a, b) {
                        s.ahead_behind = Some((a, b));
                    }
                }
                _ => {}
            }
            continue;
        }
        let kind = rec.as_bytes().first().copied();
        match kind {
            Some(b'1') | Some(b'2') => {
                // "1 XY sub mH mI mW hH hI path"; a "2" adds a score before
                // the path, and its original path is the next record.
                let fields = if kind == Some(b'1') { 8 } else { 9 };
                let mut parts = rec.splitn(fields + 1, ' ');
                let xy = parts.nth(1).unwrap_or("..").as_bytes().to_vec();
                let Some(path) = parts.nth(fields - 2) else { continue };
                if kind == Some(b'2') {
                    records.next();
                }
                let (x, y) = (xy.first().copied().unwrap_or(b'.'), xy.get(1).copied().unwrap_or(b'.'));
                if let Some(change) = Change::from_code(x) {
                    s.staged.push(FileChange { path: path.to_string(), change: Some(change), lines: None });
                }
                if let Some(change) = Change::from_code(y) {
                    s.modified.push(FileChange { path: path.to_string(), change: Some(change), lines: None });
                }
            }
            Some(b'u') => {
                if let Some(path) = rec.splitn(11, ' ').nth(10) {
                    s.conflicted.push(FileChange { path: path.to_string(), change: None, lines: None });
                }
            }
            Some(b'?') => {
                if let Some(path) = rec.strip_prefix("? ") {
                    s.untracked.push(FileChange { path: path.to_string(), change: None, lines: None });
                }
            }
            _ => {}
        }
    }
    if detached {
        s.head = Some(Head::Detached(oid));
    }
    s
}

/// `git diff --numstat -z`: lines added and deleted per path, `None` for a
/// binary file. A rename is keyed by its new path.
pub fn parse_numstat(raw: &[u8]) -> HashMap<String, Option<(u32, u32)>> {
    let mut out = HashMap::new();
    let mut records = raw.split(|b| *b == 0).map(|r| String::from_utf8_lossy(r).into_owned());
    while let Some(rec) = records.next() {
        let mut parts = rec.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let lines = a.parse().ok().zip(d.parse().ok());
        let path = if path.is_empty() {
            // A rename: "a\td\t", then the old path, then the new one.
            records.next();
            match records.next() {
                Some(new) => new,
                None => continue,
            }
        } else {
            path.to_string()
        };
        out.insert(path, lines);
    }
    out
}

/// An issue a branch name points at: "jrst-616-git-bar" or "feat/JRST_41"
/// names issue 616 or 41 of the team whose identifier is JRST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchIssue {
    pub team_id: String,
    /// "JRST-616", as the app writes it.
    pub label: String,
    pub number: i32,
}

/// The first team identifier in `branch` followed by `-` or `_` and a
/// number, whole on both sides. `teams` maps team id to identifier.
pub fn branch_issue(branch: &str, teams: &HashMap<String, String>) -> Option<BranchIssue> {
    let lower = branch.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut best: Option<(usize, BranchIssue)> = None;
    for (team_id, ident) in teams {
        if ident.is_empty() {
            continue;
        }
        let needle = ident.to_ascii_lowercase();
        let mut from = 0;
        while let Some(at) = lower[from..].find(&needle).map(|i| i + from) {
            from = at + 1;
            if at > 0 && bytes[at - 1].is_ascii_alphanumeric() {
                continue;
            }
            let after = at + needle.len();
            if !matches!(bytes.get(after), Some(b'-') | Some(b'_')) {
                continue;
            }
            let digits: String = lower[after + 1..].chars().take_while(char::is_ascii_digit).collect();
            let end = after + 1 + digits.len();
            if digits.is_empty() || bytes.get(end).is_some_and(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            let Ok(number) = digits.parse::<i32>() else { continue };
            if best.as_ref().is_none_or(|(pos, _)| at < *pos) {
                let label = format!("{}-{number}", ident.to_ascii_uppercase());
                best = Some((at, BranchIssue { team_id: team_id.clone(), label, number }));
            }
            break;
        }
    }
    best.map(|(_, b)| b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(records: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for r in records {
            out.extend_from_slice(r.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn reads_branch_and_upstream() {
        let s = parse_status(&z(&[
            "# branch.oid 1234567890abcdef",
            "# branch.head dev",
            "# branch.upstream origin/dev",
            "# branch.ab +2 -1",
        ]));
        assert_eq!(s.head, Some(Head::Branch("dev".into())));
        assert_eq!(s.ahead_behind, Some((2, 1)));
        assert!(s.is_clean());
    }

    #[test]
    fn detached_head_keeps_the_short_commit() {
        let s = parse_status(&z(&["# branch.oid 1234567890abcdef", "# branch.head (detached)"]));
        assert_eq!(s.head, Some(Head::Detached(Some("1234567".into()))));
        assert_eq!(s.ahead_behind, None);
    }

    #[test]
    fn a_file_can_be_staged_and_modified() {
        let s = parse_status(&z(&[
            "# branch.head main",
            "1 MM N... 100644 100644 100644 aaa bbb src/app.rs",
            "1 .M N... 100644 100644 100644 aaa bbb src/with space.rs",
            "1 A. N... 000000 100644 100644 000 bbb new.rs",
            "? notes.md",
        ]));
        let paths = |v: &[FileChange]| v.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        assert_eq!(paths(&s.staged), ["src/app.rs", "new.rs"]);
        assert_eq!(paths(&s.modified), ["src/app.rs", "src/with space.rs"]);
        assert_eq!(paths(&s.untracked), ["notes.md"]);
        assert_eq!(s.staged[1].change, Some(Change::Added));
    }

    #[test]
    fn a_rename_skips_its_original_path() {
        let s = parse_status(&z(&[
            "2 R. N... 100644 100644 100644 aaa bbb R100 src/new.rs",
            "src/old.rs",
            "? after.txt",
        ]));
        assert_eq!(s.staged, vec![FileChange { path: "src/new.rs".into(), change: Some(Change::Renamed), lines: None }]);
        assert_eq!(s.untracked.len(), 1, "the original path isn't read as a record");
    }

    #[test]
    fn unmerged_files_are_conflicts() {
        let s = parse_status(&z(&["u UU N... 100644 100644 100644 100644 a b c src/lib.rs"]));
        assert_eq!(s.conflicted[0].path, "src/lib.rs");
        assert!(s.staged.is_empty() && s.modified.is_empty());
    }

    #[test]
    fn numstat_counts_lines_and_renames() {
        let raw = z(&["3\t1\tsrc/app.rs", "-\t-\tlogo.png", "5\t0\t", "old.rs", "new.rs"]);
        let m = parse_numstat(&raw);
        assert_eq!(m["src/app.rs"], Some((3, 1)));
        assert_eq!(m["logo.png"], None);
        assert_eq!(m["new.rs"], Some((5, 0)));
        assert!(!m.contains_key("old.rs"));
    }

    #[test]
    fn operation_prefers_rebase() {
        assert_eq!(operation(&|n| n == "rebase-merge" || n == "MERGE_HEAD"), Some(Operation::Rebasing));
        assert_eq!(operation(&|n| n == "CHERRY_PICK_HEAD"), Some(Operation::CherryPicking));
        assert_eq!(operation(&|_| false), None);
    }

    #[test]
    fn branch_names_an_issue() {
        let teams: HashMap<String, String> =
            [("t1".to_string(), "JRST".to_string()), ("t2".to_string(), "API".to_string())].into();
        let b = branch_issue("feat/jrst-616-git-bar", &teams).unwrap();
        assert_eq!((b.team_id.as_str(), b.label.as_str(), b.number), ("t1", "JRST-616", 616));
        assert_eq!(branch_issue("API_12", &teams).unwrap().label, "API-12");
        assert_eq!(branch_issue("rapi-12", &teams), None, "not whole at the start");
        assert_eq!(branch_issue("jrst-12a", &teams), None, "not whole at the end");
        assert_eq!(branch_issue("jrst-", &teams), None);
        assert_eq!(branch_issue("dev", &teams), None);
        assert_eq!(branch_issue("api-1-jrst-2", &teams).unwrap().label, "API-1", "the first one wins");
    }

    #[test]
    fn repo_root_walks_up() {
        let dir = std::env::temp_dir().join(format!("jrst616-{}", std::process::id()));
        let deep = dir.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(repo_root(&deep), Some(dir.clone()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_a_real_work_tree() {
        let dir = std::env::temp_dir().join(format!("jrst616-repo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success(), "{args:?}");
        };
        run(&["init", "-q", "-b", "jrst-616-bar"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        run(&["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new").unwrap();
        let s = read(&dir).unwrap();
        assert_eq!(s.head, Some(Head::Branch("jrst-616-bar".into())));
        assert_eq!(s.staged[0].lines, Some((2, 0)));
        assert_eq!(s.modified[0].lines, Some((0, 1)));
        assert_eq!(s.untracked[0].path, "b.txt");
        assert_eq!(s.operation, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn live_cwd_reads_this_process() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        let got = live_cwd(std::process::id()).unwrap().canonicalize().unwrap();
        assert_eq!(got, here);
    }
}
