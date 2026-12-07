//! A small harness over `Engine::spawn` for the engine tests: real `/bin/sh`
//! shells, no window, no database. Each test binary does `mod common;`.
#![allow(dead_code)]
use jait_term::engine::{Cmd, Engine, Wake};
use jait_term::{CloseReport, Frame, KeyInput, KeyMods, SpawnConfig, TermKey, TermTheme};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn theme() -> TermTheme {
    TermTheme {
        fg: [200; 3],
        bg: [20; 3],
        cursor: [200; 3],
        selection: [60; 3],
        light: false,
        ansi: [[128; 3]; 16],
    }
}

pub fn sh_config(team: &str) -> SpawnConfig {
    SpawnConfig {
        team: team.into(),
        cols: 200,
        rows: 40,
        theme: theme(),
        cwd: None,
        // /bin/sh keeps the tests clear of the developer's zsh startup files.
        program: Some(("/bin/sh".into(), vec![])),
    }
}

/// An `Engine` plus the wake plumbing: how many times the wake notified, and the
/// handle to take it (`ack`), as the app does after handling one.
pub struct Rig {
    pub engine: Engine,
    pub wake: Arc<Wake>,
    pub wakes: Arc<AtomicUsize>,
}

impl Rig {
    pub fn spawn(config: SpawnConfig) -> Rig {
        Rig::try_spawn(config).unwrap()
    }

    pub fn try_spawn(config: SpawnConfig) -> std::io::Result<Rig> {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let wake = Arc::new(Wake::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }));
        let engine = Engine::spawn(config, wake.clone())?;
        Ok(Rig { engine, wake, wakes })
    }

    pub fn wakes(&self) -> usize {
        self.wakes.load(Ordering::SeqCst)
    }

    pub fn ack_wake(&self) {
        self.wake.ack();
    }

    pub fn frame(&self) -> Arc<Frame> {
        self.engine.frame()
    }

    pub fn pid(&self) -> u32 {
        self.engine.pid()
    }

    pub fn send_key(&self, key: KeyInput) {
        self.engine.send(Cmd::Key(key));
    }

    pub fn set_visible(&self, visible: bool) {
        self.engine.send(Cmd::Visible(visible));
    }

    pub fn set_theme(&self, theme: TermTheme) {
        self.engine.send(Cmd::Theme(theme));
    }

    pub fn crash_owner(&self) {
        self.engine.send(Cmd::Panic);
    }

    pub fn type_line(&self, line: &str) {
        for c in line.chars() {
            self.send_key(key(c));
        }
        self.send_key(enter());
    }

    /// Poll until `check` holds for the latest frame, or panic after 30 s.
    pub fn wait_for(&self, what: &str, check: impl Fn(&Frame) -> bool) -> Arc<Frame> {
        // Generous: a loaded machine runs many shells at once.
        self.wait_for_secs(30, what, check)
    }

    pub fn wait_for_secs(&self, secs: u64, what: &str, check: impl Fn(&Frame) -> bool) -> Arc<Frame> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let f = self.frame();
            if check(&f) {
                return f;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for {what}; screen was:\n{}", f.lines().join("\n"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait for a shell prompt (the `$` of `/bin/sh`) and a cursor.
    pub fn wait_for_prompt(&self) -> Arc<Frame> {
        self.wait_for("a prompt", |f| f.cursor.is_some() && f.lines().iter().any(|l| l.contains('$')))
    }

    /// Close it like the app does: shutdown on its own thread.
    pub fn close(self) -> Closing {
        close(self.engine)
    }

    /// Close and wait for the report.
    pub fn finish(self) -> CloseReport {
        self.close().wait()
    }
}

pub fn key(c: char) -> KeyInput {
    KeyInput { key: TermKey::Char(c), mods: KeyMods::default(), text: Some(c.to_string()), option_as_alt: true }
}

pub fn enter() -> KeyInput {
    KeyInput { key: TermKey::Enter, mods: KeyMods::default(), text: None, option_as_alt: true }
}

pub fn ctrl_c() -> KeyInput {
    KeyInput {
        key: TermKey::Char('c'),
        mods: KeyMods { ctrl: true, ..KeyMods::default() },
        text: None,
        option_as_alt: true,
    }
}

/// A close in flight: `Engine::shutdown` blocks up to seconds, so it runs on its own thread.
pub struct Closing {
    handle: std::thread::JoinHandle<CloseReport>,
}

impl Closing {
    pub fn is_done(&self) -> bool {
        self.handle.is_finished()
    }

    pub fn wait(self) -> CloseReport {
        self.handle.join().unwrap_or(CloseReport { escalated_to_sigkill: false, threads_exited: 0, reaped: false })
    }
}

pub fn close(engine: Engine) -> Closing {
    Closing { handle: std::thread::spawn(move || engine.shutdown()) }
}

/// Wait for closes to finish, but never longer than `limit` in all. Returns the
/// reports of the closes that finished.
pub fn wait_all(closings: Vec<Closing>, limit: Duration) -> Vec<CloseReport> {
    let deadline = Instant::now() + limit;
    while !closings.iter().all(Closing::is_done) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    closings.into_iter().filter(Closing::is_done).map(Closing::wait).collect()
}

pub fn process_exists(pid: u32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

pub fn group_exists(pgid: u32) -> bool {
    unsafe { libc::killpg(pgid as libc::pid_t, 0) == 0 }
}
