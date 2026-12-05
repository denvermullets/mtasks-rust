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

#[cfg(test)]
mod tests {
    use super::*;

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
