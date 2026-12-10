//! Self-upgrade (ADR 0008): an app Update replaces `jait-host` inside the bundle but
//! never touches the running Host. The Host notices the newer binary and `exec`s it as
//! soon as no Terminal is Open (screens live only in Host memory, so never earlier).
//!
//! Nothing here polls. A kqueue watch on the binary and its directory wakes the task when
//! the file changes, and roster changes wake it when a Terminal closes. The decision is the
//! pure [`decide`]; the `exec` step is an injected [`ExecFn`] (the real one lives in main.rs).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jait_proto::control::{Event, TerminalState};
use tokio::sync::{broadcast, Notify};
use tokio::task::JoinHandle;

use crate::host::Ctx;
use crate::roster::Roster;

/// Who the binary on disk is, cheap to compare. A rename-replace changes `ino`, an in-place
/// overwrite changes `mtime_ns`/`len`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime_ns: i128,
}

pub fn fingerprint(path: &Path) -> Option<Fingerprint> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some(Fingerprint {
        dev: m.dev(),
        ino: m.ino(),
        len: m.len(),
        mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// No newer binary (or we cannot tell).
    Stay,
    /// A newer binary exists but a Terminal is Open.
    Wait,
    /// A newer binary exists and nothing is Open: exec it now.
    Upgrade,
}

/// Pure decision. `running` is the binary's fingerprint at start-up, `on_disk` its current one.
pub fn decide(running: Option<&Fingerprint>, on_disk: Option<&Fingerprint>, open_terminals: usize) -> Decision {
    match (running, on_disk) {
        (Some(r), Some(d)) if r != d => {
            if open_terminals == 0 {
                Decision::Upgrade
            } else {
                Decision::Wait
            }
        }
        _ => Decision::Stay,
    }
}

/// Open = any roster entry that is not Stopped.
pub fn open_terminals(roster: &Roster) -> usize {
    roster.snapshot().terminals.iter().filter(|t| t.state != TerminalState::Stopped).count()
}

/// Replaces the process with the binary at the path. Returns only on failure.
pub type ExecFn = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct Config {
    pub exe: PathBuf,
    pub exec: ExecFn,
    /// After a file event, wait this long for the file to stop changing (a copy in progress).
    pub settle: Duration,
}

impl Config {
    pub fn new(exe: PathBuf, exec: ExecFn) -> Config {
        Config { exe, exec, settle: Duration::from_secs(2) }
    }
}

/// Handle to the running upgrade task.
pub struct Upgrader {
    kick: Arc<Notify>,
    task: JoinHandle<()>,
    _watch: Watch,
}

impl Upgrader {
    /// Start watching. Fingerprints the binary now as "the running version".
    pub fn spawn(ctx: Arc<Ctx>, config: Config) -> Upgrader {
        let running = fingerprint(&config.exe);
        let kick = Arc::new(Notify::new());
        let watch = Watch::start(&config.exe, kick.clone());
        let events = ctx.events.subscribe();
        let task = tokio::spawn(run(ctx, config, running, kick.clone(), events));
        Upgrader { kick, task, _watch: watch }
    }

    /// Re-evaluate now. ("Restart Terminals to update", JRST-842, just stops the Terminals:
    /// the roster change triggers the check by itself.)
    pub fn check_now(&self) {
        self.kick.notify_one();
    }
}

impl Drop for Upgrader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run(
    ctx: Arc<Ctx>,
    config: Config,
    running: Option<Fingerprint>,
    kick: Arc<Notify>,
    mut events: broadcast::Receiver<Event>,
) {
    loop {
        // Sleep until the file changes, a roster change arrives, or a caller kicks us.
        let file_changed = tokio::select! {
            _ = kick.notified() => true,
            ev = events.recv() => match ev {
                Ok(Event::RosterFull { .. } | Event::RosterDelta { .. }) => false,
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => false,
                Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if file_changed {
            settle(&config).await;
        }
        let on_disk = fingerprint(&config.exe);
        let decision = decide(running.as_ref(), on_disk.as_ref(), open_terminals(&ctx.roster));
        // Clients show "Restart Terminals to update" while a newer Host waits (JRST-842).
        ctx.set_update_waiting(decision != Decision::Stay);
        if decision == Decision::Upgrade {
            if let Err(e) = (config.exec)(&config.exe) {
                eprintln!("jait-host: upgrade exec failed: {e}");
            }
            // Only reached when exec failed (or in tests): wait for the next change.
        }
    }
}

/// Wait until two samples a `settle` apart agree.
async fn settle(config: &Config) {
    loop {
        let a = fingerprint(&config.exe);
        tokio::time::sleep(config.settle).await;
        if fingerprint(&config.exe) == a {
            return;
        }
    }
}

/// kqueue watch on the binary and its directory. A blocked thread, no timers: it wakes only
/// when the kernel reports a change. After each event the watches are reopened by path so a
/// replaced file or a swapped bundle is followed.
struct Watch {
    #[cfg(target_os = "macos")]
    stop_fd: i32,
}

#[cfg(target_os = "macos")]
impl Watch {
    fn start(exe: &Path, kick: Arc<Notify>) -> Watch {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Watch { stop_fd: -1 };
        }
        let (rd, wr) = (fds[0], fds[1]);
        let exe = exe.to_path_buf();
        std::thread::Builder::new()
            .name("jait-host-upgrade-watch".into())
            .spawn(move || {
                watch_loop(&exe, rd, &kick);
                unsafe { libc::close(rd) };
            })
            .ok();
        Watch { stop_fd: wr }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Watch {
    fn drop(&mut self) {
        if self.stop_fd >= 0 {
            unsafe {
                libc::write(self.stop_fd, b"x".as_ptr().cast(), 1);
                libc::close(self.stop_fd);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Watch {
    // No file watch off macOS (the Host is a macOS login item): roster changes still trigger checks.
    fn start(_exe: &Path, _kick: Arc<Notify>) -> Watch {
        Watch {}
    }
}

#[cfg(target_os = "macos")]
fn open_evt(path: &Path) -> i32 {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return -1 };
    unsafe { libc::open(c.as_ptr(), libc::O_EVTONLY) }
}

#[cfg(target_os = "macos")]
fn kev(ident: i32, filter: i16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident: ident as usize,
        filter,
        flags: libc::EV_ADD | libc::EV_CLEAR | libc::EV_ENABLE,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}

#[cfg(target_os = "macos")]
fn watch_loop(exe: &Path, stop_rd: i32, kick: &Notify) {
    let vnode = libc::NOTE_WRITE
        | libc::NOTE_EXTEND
        | libc::NOTE_DELETE
        | libc::NOTE_RENAME
        | libc::NOTE_ATTRIB
        | libc::NOTE_REVOKE;
    loop {
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return;
        }
        let file = open_evt(exe);
        let dir = exe.parent().map(open_evt).unwrap_or(-1);
        let mut changes = vec![kev(stop_rd, libc::EVFILT_READ, 0)];
        for fd in [file, dir] {
            if fd >= 0 {
                changes.push(kev(fd, libc::EVFILT_VNODE, vnode));
            }
        }
        let mut out: libc::kevent = unsafe { std::mem::zeroed() };
        let n = unsafe {
            libc::kevent(kq, changes.as_ptr(), changes.len() as i32, &mut out, 1, std::ptr::null())
        };
        unsafe {
            libc::close(kq);
            for fd in [file, dir] {
                if fd >= 0 {
                    libc::close(fd);
                }
            }
        }
        if n < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
        if n > 0 && out.ident == stop_rd as usize {
            return;
        }
        if n > 0 {
            kick.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roster::Roster;
    use jait_proto::control::RosterEntry;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fp(ino: u64) -> Fingerprint {
        Fingerprint { dev: 1, ino, len: 10, mtime_ns: 5 }
    }

    fn entry(id: &str, state: TerminalState) -> RosterEntry {
        RosterEntry {
            terminal_id: id.into(),
            name: id.into(),
            tab_id: None,
            state,
            busy: false,
            input_holder: None,
            ended: None,
            need: None,
            sidebar: None,
            position: 0,
        }
    }

    #[test]
    fn decide_table() {
        let (a, b) = (fp(1), fp(2));
        assert_eq!(decide(Some(&a), Some(&a), 0), Decision::Stay);
        assert_eq!(decide(Some(&a), Some(&b), 0), Decision::Upgrade);
        assert_eq!(decide(Some(&a), Some(&b), 2), Decision::Wait);
        assert_eq!(decide(Some(&a), None, 0), Decision::Stay);
        assert_eq!(decide(None, Some(&b), 0), Decision::Stay);
    }

    #[test]
    fn open_means_not_stopped() {
        let (tx, _rx) = broadcast::channel(8);
        let r = Roster::with_entries(
            vec![entry("a", TerminalState::Stopped), entry("b", TerminalState::Idle)],
            tx,
        );
        assert_eq!(open_terminals(&r), 1);
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jait-upg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Replace `exe` the way an app Update does: write a sibling, rename over.
    fn replace(exe: &Path, body: &str) {
        let tmp = exe.with_extension("new");
        std::fs::write(&tmp, body).unwrap();
        std::fs::rename(&tmp, exe).unwrap();
    }

    fn counting_exec() -> (ExecFn, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        (
            Arc::new(move |_| {
                n2.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
            n,
        )
    }

    async fn until(n: &AtomicUsize, want: usize) -> bool {
        for _ in 0..100 {
            if n.load(Ordering::SeqCst) >= want {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replacing_the_binary_waits_for_open_terminals_then_execs() {
        let dir = temp("flow");
        let exe = dir.join("jait-host");
        std::fs::write(&exe, "v1").unwrap();
        let host = crate::testing::TestHost::start();
        let ctx = host.host().ctx().clone();
        ctx.roster.upsert(entry("t1", TerminalState::Idle));
        let (exec, count) = counting_exec();
        let mut cfg = Config::new(exe.clone(), exec);
        cfg.settle = Duration::from_millis(50);
        let up = Upgrader::spawn(ctx.clone(), cfg);

        replace(&exe, "v2 longer");
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0, "must wait while a Terminal is Open");

        ctx.roster.update("t1", |e| e.state = TerminalState::Stopped);
        assert!(until(&count, 1).await, "should exec once the last Terminal ended");
        drop(up);
        host.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replacing_with_no_terminal_open_execs_at_once() {
        let dir = temp("idle");
        let exe = dir.join("jait-host");
        std::fs::write(&exe, "v1").unwrap();
        let host = crate::testing::TestHost::start();
        let (exec, count) = counting_exec();
        let mut cfg = Config::new(exe.clone(), exec);
        cfg.settle = Duration::from_millis(50);
        let up = Upgrader::spawn(host.host().ctx().clone(), cfg);
        replace(&exe, "v2 longer");
        // The kqueue watcher arms on its own thread, so the replace can land before it
        // exists. Kick the task so the check does not depend on that race.
        up.check_now();
        assert!(until(&count, 1).await);
        drop(up);
        host.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unchanged_binary_never_execs() {
        let dir = temp("same");
        let exe = dir.join("jait-host");
        std::fs::write(&exe, "v1").unwrap();
        let host = crate::testing::TestHost::start();
        let (exec, count) = counting_exec();
        let up = Upgrader::spawn(host.host().ctx().clone(), Config::new(exe.clone(), exec));
        up.check_now();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
        drop(up);
        host.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    }
}
