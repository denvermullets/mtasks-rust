//! The foreground program of a Terminal (macOS), with no Iced.
//!
//! `ProgramNames` reports the name of a foreground process group's program: the
//! `proc_name` of the group leader (pid == pgid), or of the lowest live pid in
//! the group once the leader is gone. The answer is cached per (pgid, leader),
//! so a poll only re-reads when the group or its leader changed. Non-macOS
//! targets report nothing.
use std::collections::HashMap;

use super::sampler::group_pids;

/// Reads and caches foreground program names.
#[derive(Debug, Default)]
pub struct ProgramNames {
    /// pgid -> (leader pid, its name).
    cache: HashMap<i32, (i32, String)>,
}

impl ProgramNames {
    pub fn new() -> Self {
        Self::default()
    }

    /// The name of the program in foreground group `pgid`. `None` when the
    /// group is gone or its name can't be read.
    pub fn name(&mut self, pgid: i32) -> Option<String> {
        let leader = leader_of(pgid)?;
        if let Some((cached, name)) = self.cache.get(&pgid) {
            if *cached == leader {
                return Some(name.clone());
            }
        }
        let name = proc_name(leader)?;
        self.cache.insert(pgid, (leader, name.clone()));
        Some(name)
    }

    /// Forget every group not in `live`.
    pub fn retain(&mut self, live: &[i32]) {
        self.cache.retain(|pgid, _| live.contains(pgid));
    }
}

/// The group's leader if it is still alive, else the lowest live pid in it.
fn leader_of(pgid: i32) -> Option<i32> {
    if pgid > 0 && pid_alive(pgid) && group_pids(pgid).contains(&pgid) {
        return Some(pgid);
    }
    group_pids(pgid).into_iter().min()
}

#[cfg(target_os = "macos")]
fn pid_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 || *libc::__error() == libc::EPERM }
}

#[cfg(not(target_os = "macos"))]
fn pid_alive(_pid: i32) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn proc_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer holds 256 writable bytes.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    let name = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
    Some(name).filter(|n| !n.is_empty())
}

#[cfg(not(target_os = "macos"))]
fn proc_name(_pid: i32) -> Option<String> {
    None
}

/// Which mark a Terminal's program gets in the Terminals section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramKind {
    /// Claude Code (shows up as `node` by name).
    Claude,
    /// Anything else.
    Generic,
}

/// Decide the kind. A reported app name (OSC 7501 `app`) takes precedence.
/// Otherwise `exe_path` and `argv` (as read from the foreground process) are
/// looked at: a `claude` executable, or a `claude` / Claude Code package
/// script among the first non-flag arguments (`node …/claude-code/cli.js`).
pub fn recognise(reported_app: Option<&str>, exe_path: &str, argv: &[String]) -> ProgramKind {
    if let Some(app) = reported_app.map(str::trim).filter(|a| !a.is_empty()) {
        return if is_claude_app(app) { ProgramKind::Claude } else { ProgramKind::Generic };
    }
    let looks_claude = |p: &str| {
        p.contains("@anthropic-ai/claude-code")
            || p.contains("/claude-code/")
            || matches!(basename(p), "claude" | "claude-code")
    };
    // argv[0] is the program, then the script: flags (`--inspect`) are skipped,
    // and only the first couple of operands count, so `node app.js claude`
    // (an argument to the script) stays generic.
    let operands = argv.iter().filter(|a| !a.starts_with('-')).take(2);
    if looks_claude(exe_path) || operands.into_iter().any(|a| looks_claude(a)) {
        ProgramKind::Claude
    } else {
        ProgramKind::Generic
    }
}

fn is_claude_app(app: &str) -> bool {
    matches!(app.to_ascii_lowercase().as_str(), "claude-code" | "claude")
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// Split a `KERN_PROCARGS2` buffer into the executable path and argv.
/// Layout: `argc: i32`, the exec path, NUL padding, then `argc` NUL-terminated
/// argument strings (the environment follows and is ignored).
fn parse_procargs2(buf: &[u8]) -> Option<(String, Vec<String>)> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let mut rest = buf.get(4..)?.split(|b| *b == 0);
    let path = String::from_utf8_lossy(rest.next()?).into_owned();
    // The padding NULs show up as empty pieces before argv[0].
    let mut argv = Vec::new();
    for piece in rest.skip_while(|p| p.is_empty()) {
        if argv.len() >= argc.max(0) as usize {
            break;
        }
        argv.push(String::from_utf8_lossy(piece).into_owned());
    }
    Some((path, argv))
}

/// The executable path and argv of `pid`.
#[cfg(target_os = "macos")]
fn read_args(pid: i32) -> Option<(String, Vec<String>)> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len: libc::size_t = 0;
    // SAFETY: a null buffer asks for the size.
    let rc = unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0)
    };
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` holds `len` writable bytes.
    let rc = unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    parse_procargs2(&buf)
}

#[cfg(not(target_os = "macos"))]
fn read_args(_pid: i32) -> Option<(String, Vec<String>)> {
    None
}

/// Decides each foreground group's `ProgramKind`, reading its path and argv
/// only when the group (or its leader) changes, never on a repeat poll.
#[derive(Debug, Default)]
pub struct ProgramKinds {
    /// pgid -> (leader pid, kind from the process, not from a report).
    cache: HashMap<i32, (i32, ProgramKind)>,
}

impl ProgramKinds {
    pub fn new() -> Self {
        Self::default()
    }

    /// The kind for foreground group `pgid`, given the app name its program
    /// reported (if any). Non-macOS targets (and a gone group) are `Generic`.
    pub fn kind(&mut self, pgid: i32, reported_app: Option<&str>) -> ProgramKind {
        if reported_app.is_some_and(|a| !a.trim().is_empty()) {
            return recognise(reported_app, "", &[]);
        }
        let Some(leader) = leader_of(pgid) else {
            return ProgramKind::Generic;
        };
        self.kind_for(pgid, leader, || read_args(leader))
    }

    fn kind_for(
        &mut self,
        pgid: i32,
        leader: i32,
        read: impl FnOnce() -> Option<(String, Vec<String>)>,
    ) -> ProgramKind {
        if let Some((cached, kind)) = self.cache.get(&pgid) {
            if *cached == leader {
                return *kind;
            }
        }
        let kind = match read() {
            Some((path, argv)) => recognise(None, &path, &argv),
            None => ProgramKind::Generic,
        };
        self.cache.insert(pgid, (leader, kind));
        kind
    }

    /// Forget every group not in `live`.
    pub fn retain(&mut self, live: &[i32]) {
        self.cache.retain(|pgid, _| live.contains(pgid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_claude_executable_is_claude() {
        let p = "/Users/x/.local/share/claude/versions/2.0.1/claude";
        assert_eq!(recognise(None, p, &argv(&["claude"])), ProgramKind::Claude);
    }

    #[test]
    fn node_running_the_claude_code_package_is_claude() {
        let a = argv(&["node", "/opt/lib/node_modules/@anthropic-ai/claude-code/cli.js", "--resume"]);
        assert_eq!(recognise(None, "/opt/bin/node", &a), ProgramKind::Claude);
        let a = argv(&["node", "--no-warnings", "/usr/local/bin/claude"]);
        assert_eq!(recognise(None, "/usr/local/bin/node", &a), ProgramKind::Claude);
    }

    #[test]
    fn plain_node_and_other_programs_are_generic() {
        let node = |a: &[&str]| recognise(None, "/opt/bin/node", &argv(a));
        assert_eq!(node(&["node"]), ProgramKind::Generic);
        assert_eq!(node(&["node", "server.js"]), ProgramKind::Generic);
        // `claude` as an argument to some other script isn't Claude Code.
        assert_eq!(node(&["node", "app.js", "build", "claude"]), ProgramKind::Generic);
        assert_eq!(node(&["node", "app.js", "--name", "claude"]), ProgramKind::Generic);
        assert_eq!(recognise(None, "/bin/sleep", &argv(&["sleep", "30"])), ProgramKind::Generic);
        assert_eq!(recognise(None, "", &[]), ProgramKind::Generic);
    }

    #[test]
    fn a_reported_app_name_takes_precedence() {
        let claude_argv = argv(&["claude"]);
        assert_eq!(recognise(Some("claude-code"), "/opt/bin/node", &[]), ProgramKind::Claude);
        assert_eq!(recognise(Some("Claude-Code"), "/bin/sleep", &[]), ProgramKind::Claude);
        // A different reported app wins over a claude-looking process.
        assert_eq!(recognise(Some("aider"), "/x/claude", &claude_argv), ProgramKind::Generic);
        // An empty name is no report.
        assert_eq!(recognise(Some(" "), "/x/claude", &claude_argv), ProgramKind::Claude);
    }

    #[test]
    fn procargs2_splits_path_and_argv() {
        let mut buf = 3i32.to_ne_bytes().to_vec();
        buf.extend(b"/opt/bin/node\0\0\0");
        buf.extend(b"node\0--inspect\0/x/cli.js\0");
        buf.extend(b"HOME=/Users/x\0PATH=/bin\0");
        let (path, args) = parse_procargs2(&buf).unwrap();
        assert_eq!(path, "/opt/bin/node");
        assert_eq!(args, argv(&["node", "--inspect", "/x/cli.js"]));
        assert_eq!(parse_procargs2(&[1, 0]), None);
    }

    #[test]
    fn args_are_read_only_when_the_group_or_leader_changes() {
        let mut kinds = ProgramKinds::new();
        let mut reads = 0;
        let mut read = |path: &str, a: &[&str]| {
            reads += 1;
            Some((path.to_string(), argv(a)))
        };
        assert_eq!(kinds.kind_for(10, 10, || read("/x/claude", &["claude"])), ProgramKind::Claude);
        assert_eq!(kinds.kind_for(10, 10, || panic!("repeat poll must not read")), ProgramKind::Claude);
        // A new leader in the same group, and a new pgid, read afresh.
        assert_eq!(kinds.kind_for(10, 11, || read("/bin/sleep", &["sleep"])), ProgramKind::Generic);
        assert_eq!(kinds.kind_for(12, 12, || read("/x/claude", &["claude"])), ProgramKind::Claude);
        assert_eq!(reads, 3);
        kinds.retain(&[12]);
        assert!(!kinds.cache.contains_key(&10));
    }

    #[test]
    fn a_reported_name_skips_the_read_entirely() {
        let mut kinds = ProgramKinds::new();
        assert_eq!(kinds.kind(1, Some("claude-code")), ProgramKind::Claude);
        assert!(kinds.cache.is_empty());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn non_macos_is_generic() {
        assert_eq!(ProgramKinds::new().kind(1, None), ProgramKind::Generic);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_real_process_reads_its_own_path_and_argv() {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("/bin/sleep").arg("30").process_group(0).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let pgid = c.id() as i32;
        let (path, args) = read_args(pgid).unwrap();
        assert!(path.ends_with("/sleep"), "{path}");
        assert_eq!(args, argv(&["/bin/sleep", "30"]));
        assert_eq!(ProgramKinds::new().kind(pgid, None), ProgramKind::Generic);
        let _ = c.kill();
        let _ = c.wait();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_real_claude_named_executable_reads_as_claude() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::process::CommandExt;
        // A script named `claude` stands in for the Claude Code launcher: the
        // process is `/bin/sh` and its argv names the script.
        let dir = std::env::temp_dir().join(format!("jait-claude-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("claude");
        std::fs::write(&exe, "#!/bin/sh\nwhile :; do sleep 1; done\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut c = std::process::Command::new(&exe).process_group(0).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let kind = ProgramKinds::new().kind(c.id() as i32, None);
        let _ = c.kill();
        let _ = c.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kind, ProgramKind::Claude);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn non_macos_reports_nothing() {
        assert_eq!(ProgramNames::new().name(1), None);
    }

    #[cfg(target_os = "macos")]
    mod real {
        use super::*;
        use std::os::unix::process::CommandExt;
        use std::process::{Child, Command};
        use std::time::Duration;

        fn spawn(program: &str, args: &[&str]) -> Child {
            let c = Command::new(program).args(args).process_group(0).spawn().unwrap();
            std::thread::sleep(Duration::from_millis(150));
            c
        }

        fn stop(mut c: Child) {
            let _ = c.kill();
            let _ = c.wait();
        }

        #[test]
        fn a_shell_reads_as_its_shell_name() {
            let c = spawn("/bin/zsh", &["-fc", "while :; do sleep 1; done"]);
            assert_eq!(ProgramNames::new().name(c.id() as i32).as_deref(), Some("zsh"));
            stop(c);
        }

        #[test]
        fn a_sleep_in_the_foreground_reads_as_sleep() {
            let c = spawn("/bin/sleep", &["30"]);
            assert_eq!(ProgramNames::new().name(c.id() as i32).as_deref(), Some("sleep"));
            stop(c);
        }

        #[test]
        fn the_leader_gone_falls_back_to_the_lowest_live_pid() {
            // The shell leads the group; it backgrounds a `sleep` in the same
            // group and exits, leaving `sleep` as the only member.
            let c = spawn("/bin/sh", &["-c", "sleep 30 & exit 0"]);
            let pgid = c.id() as i32;
            let mut c = c;
            c.wait().unwrap();
            let name = ProgramNames::new().name(pgid);
            assert_eq!(name.as_deref(), Some("sleep"));
            let _ = Command::new("/usr/bin/pkill").args(["-g", &pgid.to_string()]).status();
        }

        #[test]
        fn a_gone_group_reads_as_nothing() {
            let mut c = spawn("/usr/bin/true", &[]);
            c.wait().unwrap();
            assert_eq!(ProgramNames::new().name(c.id() as i32), None);
        }

        #[test]
        fn the_name_is_cached_per_pgid_and_leader() {
            let c = spawn("/bin/sleep", &["30"]);
            let pgid = c.id() as i32;
            let mut names = ProgramNames::new();
            names.name(pgid);
            // Plant a marker: a cache hit for the same leader returns it as is.
            names.cache.get_mut(&pgid).unwrap().1 = "cached".into();
            assert_eq!(names.name(pgid).as_deref(), Some("cached"));
            // A different leader under the same pgid reads afresh.
            names.cache.get_mut(&pgid).unwrap().0 = pgid + 1;
            assert_eq!(names.name(pgid).as_deref(), Some("sleep"));
            // A new pgid reads afresh, and `retain` drops the old entry.
            let d = spawn("/bin/sleep", &["31"]);
            let other = d.id() as i32;
            assert_eq!(names.name(other).as_deref(), Some("sleep"));
            names.retain(&[other]);
            assert!(!names.cache.contains_key(&pgid));
            stop(c);
            stop(d);
        }
    }
}
