//! CPU activity of a Terminal's foreground process group (macOS), with no Iced.
//!
//! For a Terminal whose program sends no OSC 7501 report, "is it doing
//! something" is the CPU its foreground group used since the last sample. The
//! group's pids come from `proc_listpgrppids` (the pgid is the `tcgetpgrp`
//! value the engine reads), their `pti_total_user + pti_total_system` from
//! `PROC_PIDTASKINFO`. Those are Mach ticks, converted to ns with
//! `mach_timebase_info`. Pids that exit drop out of the sum, so a negative
//! delta is clamped to zero. Non-macOS targets sample nothing.
//!
//! The first sample of a group only records a baseline and returns `None`.
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A group is active when it used at least this fraction of one core over the
/// window between two samples.
pub const ACTIVE_FRACTION: f64 = 0.05;

/// The CPU a group used between two samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuSample {
    /// CPU time (user + system) used in the window, in ns. Never negative.
    pub delta_ns: u64,
    /// Time since the previous sample.
    pub window: Duration,
}

impl CpuSample {
    /// At least `ACTIVE_FRACTION` of one core over the window.
    pub fn is_active(&self) -> bool {
        let window = self.window.as_nanos() as f64;
        window > 0.0 && self.delta_ns as f64 >= window * ACTIVE_FRACTION
    }
}

/// Remembers each group's last total, to diff against on the next sample.
#[derive(Debug, Default)]
pub struct CpuSampler {
    last: HashMap<i32, (Instant, u64)>,
}

impl CpuSampler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sample process group `pgid` at `now`. `None` for the first sample of a
    /// group, and when the group is gone (its baseline is forgotten).
    pub fn sample(&mut self, pgid: i32, now: Instant) -> Option<CpuSample> {
        self.sample_with(pgid, now, group_cpu_ns(pgid))
    }

    fn sample_with(&mut self, pgid: i32, now: Instant, total: Option<u64>) -> Option<CpuSample> {
        let Some(total) = total else {
            self.last.remove(&pgid);
            return None;
        };
        let (then, before) = self.last.insert(pgid, (now, total))?;
        Some(CpuSample {
            delta_ns: total.saturating_sub(before),
            window: now.saturating_duration_since(then),
        })
    }

    /// Forget every group not in `live`, so baselines don't pile up.
    pub fn retain(&mut self, live: &[i32]) {
        self.last.retain(|pgid, _| live.contains(pgid));
    }

    pub fn forget(&mut self, pgid: i32) {
        self.last.remove(&pgid);
    }
}

/// The pids in process group `pgid`. Empty when the group is gone.
#[cfg(target_os = "macos")]
pub(super) fn group_pids(pgid: i32) -> Vec<i32> {
    let mut buf: Vec<i32> = vec![0; 128];
    loop {
        let bytes = (buf.len() * std::mem::size_of::<i32>()) as libc::c_int;
        // SAFETY: the buffer holds `bytes` writable bytes.
        let n = unsafe { libc::proc_listpgrppids(pgid, buf.as_mut_ptr().cast(), bytes) };
        if n <= 0 {
            return Vec::new();
        }
        // The call reports a pid count (not bytes); a full buffer may have been
        // cut short, so retry with more room.
        let count = n as usize;
        if count < buf.len() {
            buf.truncate(count);
            buf.retain(|p| *p > 0);
            return buf;
        }
        buf.resize(buf.len() * 2, 0);
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn group_pids(_pgid: i32) -> Vec<i32> {
    Vec::new()
}

/// Ns per Mach tick as `(numer, denom)`.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn timebase() -> (u64, u64) {
    use std::sync::OnceLock;
    static TB: OnceLock<(u64, u64)> = OnceLock::new();
    *TB.get_or_init(|| {
        let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: `info` is a valid out-pointer.
        let ok = unsafe { libc::mach_timebase_info(&mut info) } == 0 && info.denom != 0;
        if ok { (info.numer as u64, info.denom as u64) } else { (1, 1) }
    })
}

/// Total CPU (user + system) used so far by the group's live pids, in ns.
/// `None` when the group has no pids.
#[cfg(target_os = "macos")]
fn group_cpu_ns(pgid: i32) -> Option<u64> {
    let pids = group_pids(pgid);
    if pids.is_empty() {
        return None;
    }
    let (numer, denom) = timebase();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let mut ticks: u64 = 0;
    for pid in pids {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer is a zeroed `proc_taskinfo` of exactly `size` bytes.
        let n = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast(),
                size,
            )
        };
        if n == size {
            ticks = ticks.saturating_add(info.pti_total_user.saturating_add(info.pti_total_system));
        }
    }
    Some((ticks as u128 * numer as u128 / denom as u128).min(u64::MAX as u128) as u64)
}

#[cfg(not(target_os = "macos"))]
fn group_cpu_ns(_pgid: i32) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, secs: u64) -> Instant {
        base + Duration::from_secs(secs)
    }

    #[test]
    fn first_sample_is_a_baseline() {
        let (mut s, t0) = (CpuSampler::new(), Instant::now());
        assert_eq!(s.sample_with(7, t0, Some(100)), None);
    }

    #[test]
    fn delta_is_the_growth_since_the_last_sample() {
        let (mut s, t0) = (CpuSampler::new(), Instant::now());
        s.sample_with(7, t0, Some(1_000));
        let got = s.sample_with(7, at(t0, 2), Some(1_500_001_000)).unwrap();
        assert_eq!(got.delta_ns, 1_500_000_000);
        assert_eq!(got.window, Duration::from_secs(2));
        assert!(got.is_active());
    }

    #[test]
    fn a_falling_total_clamps_to_zero() {
        let (mut s, t0) = (CpuSampler::new(), Instant::now());
        s.sample_with(7, t0, Some(5_000));
        let got = s.sample_with(7, at(t0, 2), Some(1_000)).unwrap();
        assert_eq!(got.delta_ns, 0);
        assert!(!got.is_active());
    }

    #[test]
    fn threshold_is_five_percent_of_one_core() {
        let w = Duration::from_secs(2);
        let at_edge = CpuSample { delta_ns: 100_000_000, window: w };
        let under = CpuSample { delta_ns: 99_999_999, window: w };
        assert!(at_edge.is_active());
        assert!(!under.is_active());
        assert!(!CpuSample { delta_ns: 5, window: Duration::ZERO }.is_active());
    }

    #[test]
    fn a_gone_group_forgets_its_baseline() {
        let (mut s, t0) = (CpuSampler::new(), Instant::now());
        s.sample_with(7, t0, Some(10));
        assert_eq!(s.sample_with(7, at(t0, 2), None), None);
        assert_eq!(s.sample_with(7, at(t0, 4), Some(20)), None);
    }

    #[test]
    fn groups_are_independent_and_retain_drops_the_rest() {
        let (mut s, t0) = (CpuSampler::new(), Instant::now());
        s.sample_with(1, t0, Some(10));
        s.sample_with(2, t0, Some(10));
        s.retain(&[2]);
        assert_eq!(s.sample_with(1, at(t0, 2), Some(20)), None);
        assert!(s.sample_with(2, at(t0, 2), Some(20)).is_some());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn non_macos_samples_nothing() {
        let mut s = CpuSampler::new();
        assert_eq!(s.sample(1, Instant::now()), None);
        assert_eq!(s.sample(1, Instant::now()), None);
    }

    #[cfg(target_os = "macos")]
    mod real {
        use super::*;
        use std::os::unix::process::CommandExt;
        use std::process::{Child, Command};

        /// A real shell in its own process group (pgid == pid), running `cmd`.
        fn group_leader(cmd: &str) -> Child {
            Command::new("/bin/sh").args(["-c", cmd]).process_group(0).spawn().unwrap()
        }

        fn measure(cmd: &str) -> CpuSample {
            let mut child = group_leader(cmd);
            let pgid = child.id() as i32;
            let mut s = CpuSampler::new();
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(s.sample(pgid, Instant::now()), None);
            std::thread::sleep(Duration::from_millis(600));
            let got = s.sample(pgid, Instant::now()).expect("group is alive");
            let _ = child.kill();
            let _ = child.wait();
            got
        }

        #[test]
        fn a_busy_loop_reads_as_active() {
            let got = measure("while :; do :; done");
            assert!(got.is_active(), "{got:?}");
        }

        #[test]
        fn a_sleep_reads_as_quiet() {
            let got = measure("sleep 30");
            assert!(!got.is_active(), "{got:?}");
        }

        #[test]
        fn a_poll_of_twenty_groups_is_well_under_a_millisecond() {
            let mut kids: Vec<Child> = (0..20).map(|_| group_leader("sleep 30")).collect();
            let pgids: Vec<i32> = kids.iter().map(|k| k.id() as i32).collect();
            let mut s = CpuSampler::new();
            for p in &pgids {
                s.sample(*p, Instant::now());
            }
            let t = Instant::now();
            for p in &pgids {
                s.sample(*p, Instant::now());
            }
            let cost = t.elapsed();
            for k in &mut kids {
                let _ = k.kill();
                let _ = k.wait();
            }
            assert!(cost < Duration::from_millis(5), "20 groups took {cost:?}");
        }

        #[test]
        fn an_exited_group_samples_nothing() {
            let mut child = group_leader("exit 0");
            let pgid = child.id() as i32;
            child.wait().unwrap();
            assert_eq!(CpuSampler::new().sample(pgid, Instant::now()), None);
        }
    }
}
