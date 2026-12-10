//! The engine area: the only code that touches `libghostty-vt` and `portable-pty` (ADR 0002).
//! (Now in `jait-term`.) `emulator.rs` holds all of the `libghostty-vt` work; this file holds the PTY and threads.
//!
//! One Terminal = three plain OS threads:
//! - owner: holds the `Emulator` (`!Send`), applies commands, publishes frames;
//! - PTY reader: polls the PTY, with a 4 MB limit on output the owner hasn't parsed;
//! - PTY writer: writes to the PTY, so a child that stops reading can't stall emulation.
//!
//! Ported from the JRST-328 spike. Nothing here runs on tokio.
pub mod emulator;
pub mod snapshot;

use crate::types::*;
use emulator::{Emulator, SCROLLBACK_ROWS};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Cmd {
    Output(Vec<u8>),
    Exited,
    Key(KeyInput),
    Paste(String),
    Mouse(MouseInput),
    Wheel(WheelInput),
    SelectedText(Sender<Option<String>>),
    Resize { cols: u16, rows: u16, cell_w: f32, cell_h: f32 },
    Theme(TermTheme),
    Visible(bool),
    Shutdown,
    /// Run a closure on the owner thread with the `Emulator`, between two
    /// `Output` commands. The Host takes snapshots with it: whatever the closure
    /// reads is exactly the screen after every byte the [`Tap`] has seen.
    Inspect(Box<dyn FnOnce(&mut Emulator) + Send>),
    /// Test hook: make the owner thread panic.
    #[doc(hidden)]
    Panic,
    /// Test hook: show the top of the scrollback.
    #[doc(hidden)]
    ScrollTop,
}

/// An observer of one Terminal's raw output, called on the owner thread right
/// after the `Emulator` is fed (so it is serialised with [`Cmd::Inspect`]).
/// Keep it quick: it runs inside the parse loop.
pub trait Tap: Send {
    /// A chunk of PTY output, in order, already fed to the `Emulator`.
    fn output(&mut self, bytes: &[u8]);
    /// The `Emulator` and PTY were resized (cell size in whole pixels), in order
    /// with `output`. Default: ignore.
    fn resized(&mut self, _cols: u16, _rows: u16, _cell_w: u16, _cell_h: u16) {}
    /// The PTY closed (the shell is gone). Called at most once.
    fn exited(&mut self);
}

/// The shared "wake pending" flag. Owner threads call `fire`; the owner of the
/// engine calls `ack`. The notify callback runs once, and again only after `ack`,
/// so a slow consumer drops frames instead of queueing messages.
pub struct Wake {
    pending: AtomicBool,
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Wake {
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        Wake { pending: AtomicBool::new(false), notify: Box::new(notify) }
    }

    /// Notify unless a notification not yet taken is outstanding.
    pub fn fire(&self) {
        if !self.pending.swap(true, AcqRel) {
            (self.notify)();
        }
    }

    /// The wake has been taken; the next `fire` may notify again.
    pub fn ack(&self) {
        self.pending.store(false, Release);
    }
}

/// Busy: the shell has handed the foreground to a program, i.e. the
/// foreground group is known and is not the shell's own.
pub fn is_busy(fg_pgid: Option<i32>, shell_pid: i32) -> bool {
    fg_pgid.is_some_and(|fg| fg != shell_pid)
}

/// What the owner thread shares with the API side.
struct Shared {
    frame: Mutex<Arc<Frame>>,
    exited: AtomicBool,
    /// Attention requests (status reports, notifications, bells) the UI hasn't taken.
    signals: Mutex<Vec<Signal>>,
    /// The program's last status report and the foreground pgid it came with.
    report: Mutex<Option<ProgramReport>>,
}

/// Most signals kept for the UI to take; a program ringing the bell in a loop
/// while the UI is slow drops the rest.
const MAX_SIGNALS: usize = 64;

impl Shared {
    /// Queue a signal and wake the UI, hidden or not: a hidden Terminal is
    /// exactly the one whose program needs to reach the person.
    /// Keep (or, for `Clear`, forget) a status report, with the PTY's
    /// foreground pgid right now.
    fn keep_report(&self, signal: &Signal, pgid: Option<libc::pid_t>) {
        let Signal::Status { state, app, title, .. } = signal else { return };
        let mut r = self.report.lock().unwrap_or_else(|p| p.into_inner());
        *r = match (state, pgid) {
            (ProgramState::Clear, _) | (_, None) => None,
            (state, Some(pgid)) => {
                Some(ProgramReport { state: *state, app: app.clone(), title: title.clone(), pgid })
            }
        };
    }

    fn signal(&self, signal: Signal, wake: &Wake) {
        let mut q = self.signals.lock().unwrap_or_else(|p| p.into_inner());
        if q.len() < MAX_SIGNALS {
            q.push(signal);
        }
        drop(q);
        wake.fire();
    }
}

/// The stored report as it may be read now. The foreground group `fg` is
/// what it is checked against: a different group means the program ended, so
/// the report is dropped for good. An unreadable group (`None`) is a
/// transient failure: keep the report, but don't trust it for this read.
fn judge_report(stored: &mut Option<ProgramReport>, fg: Option<i32>) -> Option<ProgramReport> {
    let fg = fg?;
    if stored.as_ref().is_some_and(|rep| rep.pgid != fg) {
        *stored = None;
    }
    stored.clone()
}

/// One read of a Terminal's foreground: the group, whether the shell has
/// given the foreground to a program, and the report if it still holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub pgid: Option<i32>,
    pub busy: bool,
    pub report: Option<ProgramReport>,
}

pub struct Engine {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
    pid: u32,
    child: Box<dyn Child + Send + Sync>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    /// Lets `shutdown` read the master even when the reader thread is gone.
    drain_fd: OwnedFd,
    /// Writing a byte here wakes the reader out of `poll` so it can exit.
    stop_w: OwnedFd,
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

/// Back-pressure: at most 4 MB of output the owner hasn't parsed yet.
const MAX_INFLIGHT: u64 = 4 << 20;
/// How long a shell gets to obey SIGHUP before SIGKILL.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// How long to keep waiting for the shell to be reaped after SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(5);
const OPENPTY_RETRIES: u32 = 8;
const FRAME: Duration = Duration::from_millis(16);

fn dup_cloexec(fd: RawFd) -> std::io::Result<OwnedFd> {
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(n) })
}

/// `open("/dev/ptmx")` fails now and then with errno -6 (not a real errno) when other
/// threads or processes open PTYs at the same moment. The same call succeeds a moment
/// later, so retry a few times before reporting an error.
fn open_pty_with_retry(size: PtySize) -> Result<portable_pty::PtyPair, anyhow_like::Error> {
    let mut attempt = 0;
    loop {
        match native_pty_system().openpty(size) {
            Ok(pair) => return Ok(pair),
            Err(e) if attempt < OPENPTY_RETRIES => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(5 * attempt as u64));
                drop(e);
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Throw away whatever the shell has written that nobody has read. Never blocks.
fn drain_master(fd: RawFd) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut p, 1, 0) } <= 0 || p.revents & libc::POLLIN == 0 {
            return;
        }
        if unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } <= 0 {
            return;
        }
    }
}

fn cloexec_pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Owns a freshly started shell until `Engine` takes it over. Any failure
/// between the two drops the guard, which kills and reaps the shell so a failed
/// spawn leaves no orphan.
struct ChildGuard {
    child: Option<Box<dyn Child + Send + Sync>>,
    /// Its own copy of the master, so the guard can drain output while it reaps.
    drain: OwnedFd,
}

impl ChildGuard {
    fn child(&self) -> &(dyn Child + Send + Sync) {
        self.child.as_deref().expect("guard holds the child until disarmed")
    }

    /// Hand the shell over: it is `Engine`'s to shut down now.
    fn disarm(mut self) -> Box<dyn Child + Send + Sync> {
        self.child.take().expect("guard holds the child until disarmed")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if let Some(pid) = child.process_id() {
                // The shell leads its own session; take its foreground jobs too.
                unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
            }
            let _ = child.kill();
            // Never a blocking wait: macOS holds an exiting process until its
            // PTY output drains, and nothing else reads the master yet.
            let deadline = Instant::now() + KILL_GRACE;
            loop {
                drain_master(self.drain.as_raw_fd());
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() >= deadline => break,
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        }
    }
}

/// Test seam: lets a test fail the setup that follows a successful start.
/// Thread-local and inert unless a test sets it.
#[doc(hidden)]
pub mod seam {
    use std::cell::Cell;
    thread_local! {
        pub static FAIL_AFTER_START: Cell<bool> = const { Cell::new(false) };
        pub static LAST_PID: Cell<u32> = const { Cell::new(0) };
        /// Lets the shell write before the injected failure, so its output sits unread.
        pub static DELAY_AFTER_START_MS: Cell<u64> = const { Cell::new(0) };
    }
}

fn after_start(pid: u32) -> std::io::Result<()> {
    {
        seam::LAST_PID.with(|p| p.set(pid));
        let delay = seam::DELAY_AFTER_START_MS.with(|d| d.get());
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if seam::FAIL_AFTER_START.with(|f| f.get()) {
            return Err(std::io::Error::other("injected failure after the shell started"));
        }
    }
    let _ = pid;
    Ok(())
}

impl Engine {
    pub fn spawn(config: SpawnConfig, wake: Arc<Wake>) -> std::io::Result<Engine> {
        Engine::spawn_tapped(config, wake, None)
    }

    /// Like [`Engine::spawn`], with a [`Tap`] that sees every output chunk.
    pub fn spawn_tapped(
        config: SpawnConfig,
        wake: Arc<Wake>,
        tap: Option<Box<dyn Tap>>,
    ) -> std::io::Result<Engine> {
        let io = |e: anyhow_like::Error| std::io::Error::other(e.0);
        let size = PtySize { rows: config.rows, cols: config.cols, pixel_width: 0, pixel_height: 0 };
        let pty = open_pty_with_retry(size).map_err(io)?;
        let master_fd = pty.master.as_raw_fd().ok_or_else(|| std::io::Error::other("no pty fd"))?;
        // portable-pty doesn't set IUTF8; without it the line editor erases bytes, not characters.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(master_fd, &mut t) == 0 {
                t.c_iflag |= libc::IUTF8;
                libc::tcsetattr(master_fd, libc::TCSANOW, &t);
            }
        }
        let mut cmd = match &config.program {
            Some((prog, args)) => {
                let mut c = CommandBuilder::new(prog);
                c.args(args);
                c
            }
            None => CommandBuilder::new_default_prog(),
        };
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "jait");
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        if let Some(dir) = config.cwd.filter(|p| p.is_dir()).or(home) { cmd.cwd(dir) }
        let guard_fd = dup_cloexec(master_fd)?;
        let child = ChildGuard {
            child: Some(pty.slave.spawn_command(cmd).map_err(|e| io(e.into()))?),
            drain: guard_fd,
        };
        drop(pty.slave);
        let pid = child.child().process_id().unwrap_or(0);
        after_start(pid)?;
        let master = Arc::new(Mutex::new(pty.master));

        let read_fd = dup_cloexec(master_fd)?;
        let write_fd = dup_cloexec(master_fd)?;
        let drain_fd = dup_cloexec(master_fd)?;
        let (stop_r, stop_w) = cloexec_pipe()?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            frame: Mutex::new(Arc::new(Frame::default())),
            exited: AtomicBool::new(false),
            signals: Mutex::new(Vec::new()),
            report: Mutex::new(None),
        });
        let inflight = Arc::new(AtomicU64::new(0));
        let (tx, rx) = channel::<Cmd>();
        let (wtx, wrx) = channel::<Vec<u8>>();
        let mut threads = Vec::with_capacity(3);

        threads.push(
            std::thread::Builder::new().name("term-write".into()).spawn(move || {
                let mut file = std::fs::File::from(write_fd);
                while let Ok(b) = wrx.recv() {
                    if file.write_all(&b).is_err() {
                        break;
                    }
                }
            })?,
        );
        {
            let (tx, inflight, stop) = (tx.clone(), inflight.clone(), stop.clone());
            threads.push(
                std::thread::Builder::new()
                    .name("term-read".into())
                    .spawn(move || reader(read_fd, stop_r, tx, inflight, stop))?,
            );
        }
        {
            let (shared, master, theme) = (shared.clone(), master.clone(), config.theme);
            let (cols, rows) = (config.cols, config.rows);
            threads.push(std::thread::Builder::new().name("term-owner".into()).spawn(move || {
                let guard = shared.clone();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    owner(cols, rows, theme, rx, wtx, master, shared, inflight, wake.clone(), tap);
                }));
                if result.is_err() {
                    // Only this Terminal dies: publish a dead frame and let `close` clean up.
                    let mut f = guard.frame.lock().unwrap_or_else(|p| p.into_inner());
                    let mut dead = (**f).clone();
                    dead.dead = true;
                    dead.exited = true;
                    *f = Arc::new(dead);
                    drop(f);
                    guard.exited.store(true, Release);
                    wake.fire();
                }
            })?);
        }
        Ok(Engine { tx, shared, pid, child: child.disarm(), master, drain_fd, stop_w, stop, threads })
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn frame(&self) -> Arc<Frame> {
        self.shared.frame.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The PTY's foreground process group isn't the shell's own.
    pub fn busy(&self) -> bool {
        let fg = self.master.lock().ok().and_then(|m| m.process_group_leader());
        fg.is_some_and(|fg| fg != self.pid as libc::pid_t)
    }

    /// The PTY's foreground process group now, if it can be read.
    pub fn foreground_pgid(&self) -> Option<i32> {
        self.master.lock().ok().and_then(|m| m.process_group_leader())
    }

    pub fn exited(&self) -> bool {
        self.shared.exited.load(Acquire)
    }

    /// The program's last status report, unless the foreground process group
    /// changed since it arrived (the program ended): then it is dropped. When
    /// the foreground group can't be read just now the report is kept but not
    /// trusted for this read (`None`), so a transient failure loses nothing.
    pub fn report(&self) -> Option<ProgramReport> {
        let fg = self.foreground_pgid();
        self.report_for(fg)
    }

    fn report_for(&self, fg: Option<i32>) -> Option<ProgramReport> {
        let mut r = self.shared.report.lock().unwrap_or_else(|p| p.into_inner());
        judge_report(&mut r, fg)
    }

    /// The foreground group, whether it is the shell's, and the still-valid
    /// report, all from one `tcgetpgrp`.
    pub fn foreground(&self) -> Foreground {
        let pgid = self.foreground_pgid();
        let busy = is_busy(pgid, self.pid as i32);
        Foreground { pgid, busy, report: self.report_for(pgid) }
    }

    /// The attention signals queued since the last call, oldest first.
    pub fn take_signals(&self) -> Vec<Signal> {
        std::mem::take(&mut *self.shared.signals.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// SIGHUP the shell and its foreground process group, SIGKILL them if the shell
    /// is still there after 2 seconds, reap it, and end all three threads.
    pub fn shutdown(mut self) -> CloseReport {
        let fg = self.master.lock().ok().and_then(|m| m.process_group_leader());
        let pid = self.pid as libc::pid_t;
        let signal_all = |sig: libc::c_int| unsafe {
            if let Some(fg) = fg {
                libc::killpg(fg, sig);
            }
            libc::killpg(pid, sig);
        };
        signal_all(libc::SIGHUP);
        signal_all(libc::SIGCONT);
        let mut deadline = Instant::now() + CLOSE_GRACE;
        let mut escalated = false;
        let mut reaped = true;
        loop {
            // macOS keeps an exiting process in the kernel until the PTY's output
            // queue drains into the master, so keep reading while we wait.
            drain_master(self.drain_fd.as_raw_fd());
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            if Instant::now() >= deadline {
                if !escalated {
                    escalated = true;
                    signal_all(libc::SIGKILL);
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    deadline = Instant::now() + KILL_GRACE;
                } else {
                    // Never block the app on a process the kernel won't release.
                    reaped = false;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        // Dropping isn't enough: the owner and reader hold channel senders, so tell
        // each thread to stop and join them.
        self.stop.store(true, Release);
        let _ = self.tx.send(Cmd::Shutdown);
        unsafe { libc::write(self.stop_w.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
        drop(self.tx);
        let threads_exited = self.threads.drain(..).filter_map(|t| t.join().ok()).count();
        CloseReport { escalated_to_sigkill: escalated, threads_exited, reaped }
    }
}

mod anyhow_like {
    /// portable-pty errors are `anyhow::Error`; keep that crate out of our imports.
    pub struct Error(pub String);
    impl<E: std::fmt::Display> From<E> for Error {
        fn from(e: E) -> Self {
            Error(e.to_string())
        }
    }
}

fn reader(fd: OwnedFd, stop_r: OwnedFd, tx: Sender<Cmd>, inflight: Arc<AtomicU64>, stop: Arc<AtomicBool>) {
    let mut file = std::fs::File::from(fd);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        while inflight.load(Relaxed) > MAX_INFLIGHT {
            if stop.load(Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        let mut fds = [
            libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: stop_r.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if transient(&e) {
                continue;
            }
            eprintln!("jait-term: PTY poll failed, treating the shell as exited: {e}");
            let _ = tx.send(Cmd::Exited);
            return;
        }
        if fds[1].revents != 0 || stop.load(Acquire) {
            return;
        }
        if fds[0].revents == 0 {
            continue;
        }
        match file.read(&mut buf) {
            // A signal or a busy machine can interrupt the read; that is not the shell ending.
            Err(e) if transient(&e) => continue,
            Ok(0) => {
                let _ = tx.send(Cmd::Exited);
                return;
            }
            Err(e) => {
                // EIO is how macOS reports the shell's side closing; anything
                // else ending a Terminal is worth a line when it happens.
                if e.raw_os_error() != Some(libc::EIO) {
                    eprintln!("jait-term: PTY read failed, treating the shell as exited: {e}");
                }
                let _ = tx.send(Cmd::Exited);
                return;
            }
            Ok(n) => {
                inflight.fetch_add(n as u64, Relaxed);
                if tx.send(Cmd::Output(buf[..n].to_vec())).is_err() {
                    return;
                }
            }
        }
    }
}

/// A `poll`/`read` failure that says nothing about the shell: a signal
/// interrupted it (EINTR), or the kernel was briefly out of resources or the
/// wake-up was spurious (EAGAIN). Retried after a breath, never an exit.
fn transient(e: &std::io::Error) -> bool {
    match e.kind() {
        std::io::ErrorKind::Interrupted => true,
        std::io::ErrorKind::WouldBlock => {
            std::thread::sleep(Duration::from_millis(1));
            true
        }
        _ => false,
    }
}

/// The owner thread: applies commands to the `Emulator`, keeps the PTY's size
/// in step, and publishes frames.
#[allow(clippy::too_many_arguments)]
fn owner(
    cols: u16,
    rows: u16,
    theme: TermTheme,
    rx: Receiver<Cmd>,
    wtx: Sender<Vec<u8>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    shared: Arc<Shared>,
    inflight: Arc<AtomicU64>,
    wake: Arc<Wake>,
    mut tap: Option<Box<dyn Tap>>,
) {
    let reply = wtx.clone();
    let (sh, wk, m) = (shared.clone(), wake.clone(), master.clone());
    let mut emu = Emulator::new(
        cols,
        rows,
        SCROLLBACK_ROWS,
        &theme,
        move |bytes| {
            let _ = reply.send(bytes);
        },
        move |signal| {
            let pgid = m.lock().ok().and_then(|m| m.process_group_leader());
            sh.keep_report(&signal, pgid);
            sh.signal(signal, &wk);
        },
    );

    let mut exited = false;
    let mut visible = true;
    let mut dirty = true;
    let mut last_frame = Instant::now() - Duration::from_secs(1);

    loop {
        // Block until there's work, or until the pending frame is due. A hidden
        // Terminal has no frame to wait for.
        let waiting_for_frame = dirty && visible;
        // A drag held outside the pane also wakes the loop to scroll it.
        let timeout = [waiting_for_frame.then(|| FRAME.saturating_sub(last_frame.elapsed())), emu.autoscroll_wait()]
            .into_iter()
            .flatten()
            .min();
        let first = if let Some(wait) = timeout {
            match rx.recv_timeout(wait) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };
        let mut next = first;
        let batch_start = Instant::now();
        while let Some(c) = next.take() {
            match c {
                Cmd::Shutdown => return,
                Cmd::Panic => panic!("test: owner thread panic"),
                Cmd::ScrollTop => emu.scroll_top(),
                Cmd::Inspect(f) => f(&mut emu),
                Cmd::Output(b) => {
                    emu.feed(&b);
                    if let Some(t) = tap.as_mut() {
                        t.output(&b);
                    }
                    inflight.fetch_sub(b.len() as u64, Relaxed);
                }
                Cmd::Exited => {
                    exited = true;
                    if let Some(mut t) = tap.take() {
                        t.exited();
                    }
                    // An exit leaves the screen clean but the frame must say so.
                    emu.invalidate();
                    shared.exited.store(true, Release);
                    // A hidden Terminal still reports the one change that affects the screen.
                    if !visible {
                        wake.fire();
                    }
                }
                Cmd::Key(k) => emu.key(&k),
                Cmd::Mouse(m) => emu.mouse(m),
                Cmd::SelectedText(reply) => {
                    let _ = reply.send(emu.selection_text());
                }
                Cmd::Wheel(w) => emu.wheel(w),
                Cmd::Paste(s) => emu.paste(s),
                Cmd::Resize { cols, rows, cell_w, cell_h } => {
                    let (pw, ph) = emu.resize(cols, rows, cell_w, cell_h);
                    if let Some(t) = tap.as_mut() {
                        t.resized(cols, rows, pw.min(u16::MAX as u32) as u16, ph.min(u16::MAX as u32) as u16);
                    }
                    if let Ok(m) = master.lock() {
                        let _ = m.resize(PtySize {
                            rows,
                            cols,
                            pixel_width: cols.saturating_mul(pw as u16),
                            pixel_height: rows.saturating_mul(ph as u16),
                        });
                    }
                }
                Cmd::Theme(t) => emu.set_theme(&t),
                Cmd::Visible(v) => {
                    if v && !visible {
                        // Build a full frame at once on becoming visible.
                        emu.invalidate();
                        last_frame = Instant::now() - FRAME;
                    }
                    visible = v;
                }
            }
            dirty = true;
            // Drain what's queued, but keep the frame deadline honest under a flood.
            if batch_start.elapsed() < FRAME {
                next = rx.try_recv().ok();
            }
        }

        if emu.tick_autoscroll() {
            dirty = true;
        }

        if dirty && visible && last_frame.elapsed() >= FRAME {
            if let Some(f) = emu.frame(exited) {
                // Only a real frame starts the 16 ms budget (a spike bug restarted it on empty checks).
                last_frame = Instant::now();
                *shared.frame.lock().unwrap_or_else(|p| p.into_inner()) = Arc::new(f);
                wake.fire();
            }
            dirty = false;
        }
    }
}

#[cfg(test)]
mod report_tests {
    use super::*;

    fn rep(pgid: i32) -> Option<ProgramReport> {
        Some(ProgramReport { state: ProgramState::Working, app: String::new(), title: String::new(), pgid })
    }

    #[test]
    fn a_report_is_kept_while_its_group_is_in_the_foreground() {
        let mut stored = rep(5);
        assert_eq!(judge_report(&mut stored, Some(5)), rep(5));
    }

    #[test]
    fn a_different_foreground_group_drops_the_report_for_good() {
        let mut stored = rep(5);
        assert_eq!(judge_report(&mut stored, Some(9)), None);
        assert_eq!(judge_report(&mut stored, Some(5)), None, "gone, not just hidden");
    }

    #[test]
    fn an_unreadable_foreground_keeps_the_report_but_does_not_return_it() {
        let mut stored = rep(5);
        assert_eq!(judge_report(&mut stored, None), None);
        assert_eq!(judge_report(&mut stored, Some(5)), rep(5), "back once the group reads again");
    }
}

#[cfg(test)]
mod busy_tests {
    use super::is_busy;

    #[test]
    fn busy_is_a_foreground_group_that_is_not_the_shells() {
        assert!(!is_busy(Some(10), 10), "shell at its prompt");
        assert!(is_busy(Some(11), 10), "a program running");
        assert!(!is_busy(None, 10), "unreadable foreground");
    }
}
