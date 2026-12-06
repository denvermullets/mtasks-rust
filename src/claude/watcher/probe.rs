//! Is this pid a live process, and when did it start? Injected so tests
//! never depend on real processes.

use chrono::{Local, NaiveDateTime, TimeZone};

/// Asks the OS about a process. `None` means the pid is not running.
pub trait ProcessProbe: Send + Sync {
    /// The process's start time, epoch seconds.
    fn start_time(&self, pid: i32) -> Option<i64>;
}

/// The real thing: `proc_pidinfo` on macOS (a couple of microseconds a pid,
/// no permission needed for the user's own processes). Never `lsof`.
pub struct SystemProbe;

impl ProcessProbe for SystemProbe {
    #[cfg(target_os = "macos")]
    fn start_time(&self, pid: i32) -> Option<i64> {
        // SAFETY: an all-zero proc_bsdinfo is a valid (plain data) value.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a writable proc_bsdinfo of exactly `size` bytes.
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        (n == size).then_some(info.pbi_start_tvsec as i64)
    }

    #[cfg(not(target_os = "macos"))]
    fn start_time(&self, _pid: i32) -> Option<i64> {
        None
    }
}

/// `procStart` as epoch seconds. Accepts the `ps` style local date Claude
/// Code writes ("Sun Dec  6 02:39:35 2026") and, tolerantly, a bare number
/// (seconds or milliseconds).
pub fn parse_proc_start(text: &str) -> Option<i64> {
    let text = text.trim();
    if let Ok(n) = text.parse::<i64>() {
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    let single_spaced = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let naive = NaiveDateTime::parse_from_str(&single_spaced, "%a %b %d %H:%M:%S %Y").ok()?;
    Local.from_local_datetime(&naive).earliest().map(|t| t.timestamp())
}

/// Writes `epoch` the way Claude Code writes `procStart`.
#[cfg(test)]
pub fn format_proc_start(epoch: i64) -> String {
    Local
        .timestamp_opt(epoch, 0)
        .single()
        .map(|t| t.format("%a %b %e %H:%M:%S %Y").to_string())
        .unwrap_or_default()
}

/// Start times differ by a second at most between the pid file and the OS.
pub fn same_start(pid_file_epoch: i64, os_epoch: i64) -> bool {
    (pid_file_epoch - os_epoch).abs() <= 1
}
