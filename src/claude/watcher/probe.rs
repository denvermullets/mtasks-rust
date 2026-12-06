//! Is this pid a live process, and when did it start? Injected so tests
//! never depend on real processes.

use chrono::{Local, NaiveDateTime, TimeZone, Utc};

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

/// `procStart` as candidate epoch seconds. Claude Code writes a `ps` style
/// date in UTC ("Sun Dec  6 14:21:17 2026"; checked on 2.1.337). The format
/// is undocumented, so the same text read as local time is a fallback
/// candidate, and a bare number (seconds or milliseconds) is accepted too.
pub fn parse_proc_start(text: &str) -> Vec<i64> {
    let text = text.trim();
    if let Ok(n) = text.parse::<i64>() {
        return vec![if n > 100_000_000_000 { n / 1000 } else { n }];
    }
    let single_spaced = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Ok(naive) = NaiveDateTime::parse_from_str(&single_spaced, "%a %b %d %H:%M:%S %Y") else {
        return Vec::new();
    };
    let mut out = vec![Utc.from_utc_datetime(&naive).timestamp()];
    out.extend(Local.from_local_datetime(&naive).earliest().map(|t| t.timestamp()));
    out
}

/// Whether the pid file's `procStart` text names the process the OS says
/// started at `os_epoch`.
pub fn proc_start_matches(text: &str, os_epoch: i64) -> bool {
    parse_proc_start(text).into_iter().any(|written| same_start(written, os_epoch))
}

/// Writes `epoch` the way Claude Code writes `procStart` (UTC).
#[cfg(test)]
pub fn format_proc_start(epoch: i64) -> String {
    Utc.timestamp_opt(epoch, 0)
        .single()
        .map(|t| t.format("%a %b %e %H:%M:%S %Y").to_string())
        .unwrap_or_default()
}

/// Start times differ by a second at most between the pid file and the OS.
pub fn same_start(pid_file_epoch: i64, os_epoch: i64) -> bool {
    (pid_file_epoch - os_epoch).abs() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    // Claude Code 2.1.337 wrote this for a process that `ps` (local, UTC-5)
    // reports as started "Sun Dec  6 09:21:17 2026", i.e. 14:21:17 UTC.
    const WRITTEN: &str = "Sun Dec  6 14:21:17 2026";
    const OS_EPOCH: i64 = 1_796_566_877;

    #[test]
    fn proc_start_is_read_as_utc() {
        assert!(proc_start_matches(WRITTEN, OS_EPOCH));
    }

    #[test]
    fn a_different_process_does_not_match() {
        assert!(!proc_start_matches(WRITTEN, OS_EPOCH + 3600));
    }

    #[test]
    fn a_bare_epoch_still_matches() {
        assert!(proc_start_matches("1796566877", OS_EPOCH));
        assert!(proc_start_matches("1796566877000", OS_EPOCH));
    }
}
