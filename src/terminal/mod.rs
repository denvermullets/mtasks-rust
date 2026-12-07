//! Terminals: real shells with a plain-data API (ADR 0002).
//!
//! `Terminals` is the set the app holds, keyed by a local `TerminalId`. Each
//! Terminal runs three plain OS threads (owner, PTY reader, PTY writer) and
//! publishes its latest `Frame` to a shared slot; nothing runs on tokio. Only
//! the engine area (`engine.rs` and `engine/`) touches `libghostty-vt` and
//! `portable-pty`, and no type from either crate appears here.
//!
//! The UI learns about new frames through one shared "wake pending" flag: the
//! notify callback fires once, and fires again only after `ack_wake`, so a slow
//! UI drops frames instead of queueing messages.
// Parts of the API (paste, close, pid, ...) wait for later tickets.
#![allow(dead_code)]

pub mod activity;
pub mod age;
pub mod attention;
mod chip_drag;
pub mod claude_panel;
mod engine;
pub mod git;
mod input;
pub mod links;
mod palette;
pub mod pane_tree;
pub mod panel;
pub mod pointer;
pub mod program;
pub mod sampler;
pub mod status;
mod roster;
mod state;
mod types;

pub use attention::Need;
pub use engine::Foreground;
pub use palette::active_term_theme;
pub use state::{TerminalMessage, TerminalState};
pub use types::*;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

/// The shared "wake pending" flag. Owner threads call `fire`; the app calls `ack`.
pub(crate) struct Wake {
    pending: AtomicBool,
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Wake {
    /// Notify the UI unless a notification it hasn't taken yet is outstanding.
    pub(crate) fn fire(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            (self.notify)();
        }
    }

    fn ack(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

struct Entry {
    team: String,
    engine: engine::Engine,
    /// The grid size (cols, rows) the engine has been told to use.
    size: (u16, u16),
}

/// A close in progress. `close` returns at once; `wait` blocks until the
/// process is reaped and all three threads have exited.
pub struct Closing {
    handle: JoinHandle<CloseReport>,
}

impl Closing {
    pub fn is_done(&self) -> bool {
        self.handle.is_finished()
    }

    pub fn wait(self) -> CloseReport {
        self.handle.join().unwrap_or(CloseReport {
            escalated_to_sigkill: false,
            threads_exited: 0,
            reaped: false,
        })
    }
}

/// Wait for closes to finish, but never longer than `limit` in all. Returns the
/// reports of the closes that finished; one still running at the limit is
/// left to finish on its own thread (the caller is about to exit). A close
/// whose owner thread panicked still reports, because the engine catches it.
/// A folder for a message: under home it reads "~/dev/api".
pub fn display_path(dir: &std::path::Path) -> String {
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if !home.as_os_str().is_empty() => match dir.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => dir.display().to_string(),
        },
        _ => dir.display().to_string(),
    }
}

pub fn wait_all(closings: Vec<Closing>, limit: std::time::Duration) -> Vec<CloseReport> {
    let deadline = std::time::Instant::now() + limit;
    while !closings.iter().all(Closing::is_done) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    closings.into_iter().filter(Closing::is_done).map(Closing::wait).collect()
}

pub struct Terminals {
    next_id: u64,
    entries: HashMap<TerminalId, Entry>,
    wake: Arc<Wake>,
    /// A drag is in progress: `resize` is held back (see `begin_drag`).
    dragging: bool,
    /// While dragging, the latest resize asked for each Terminal.
    held: HashMap<TerminalId, HeldResize>,
}

/// A resize held back during a drag: cols, rows, cell width and height.
#[derive(Clone, Copy)]
struct HeldResize(u16, u16, f32, f32);

/// A pending `selected_text` answer from a Terminal's owner thread.
pub struct SelectionRequest(std::sync::mpsc::Receiver<Option<String>>);

impl SelectionRequest {
    /// The selected text; `None` for no selection, or no answer within 500 ms.
    pub fn wait(self) -> Option<String> {
        self.0.recv_timeout(std::time::Duration::from_millis(500)).ok().flatten()
    }

    /// `wait` on a plain OS thread, answered through a oneshot: a Task can
    /// await this without blocking `update` or a tokio worker. Nothing here
    /// runs on tokio (ADR 0002). The 500 ms limit still applies.
    pub async fn wait_off_thread(self) -> Option<String> {
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::Builder::new()
            .name("term-copy".into())
            .spawn(move || {
                let _ = tx.send(self.wait());
            })
            .ok()?;
        rx.await.ok().flatten()
    }
}

impl Terminals {
    /// `notify` is called from an owner thread when a frame is ready and no
    /// earlier wake is still pending. It must be cheap and must not block.
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        Terminals {
            next_id: 1,
            entries: HashMap::new(),
            dragging: false,
            held: HashMap::new(),
            wake: Arc::new(Wake {
                pending: AtomicBool::new(false),
                notify: Box::new(notify),
            }),
        }
    }

    /// The app has taken the wake; the next published frame may notify again.
    pub fn ack_wake(&self) {
        self.wake.ack();
    }

    /// Start a shell in a new Terminal.
    pub fn spawn(&mut self, config: SpawnConfig) -> std::io::Result<TerminalId> {
        let team = config.team.clone();
        let size = (config.cols, config.rows);
        let engine = engine::Engine::spawn(config, self.wake.clone())?;
        let id = TerminalId(self.next_id);
        self.next_id += 1;
        self.entries.insert(id, Entry { team, engine, size });
        Ok(id)
    }

    pub fn send_key(&self, id: TerminalId, key: KeyInput) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Key(key));
        }
    }

    /// A pointer event. It goes to the program only while the program tracks the mouse.
    pub fn mouse(&self, id: TerminalId, event: MouseInput) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Mouse(event));
        }
    }

    /// The text under the current selection, or `None` when nothing is selected.
    /// Soft-wrapped lines are joined and trailing blanks trimmed, as when copying
    /// from any terminal. It asks the Terminal's owner thread, so it waits
    /// briefly (at most half a second): off the UI thread, use `selection_request`.
    pub fn selected_text(&self, id: TerminalId) -> Option<String> {
        self.selection_request(id)?.wait()
    }

    /// Ask for the selected text without waiting. Cmd+C (JRST-386) takes the
    /// answer on a blocking thread, so a stuck Terminal never stalls `update`.
    pub fn selection_request(&self, id: TerminalId) -> Option<SelectionRequest> {
        let e = self.entries.get(&id)?;
        let (tx, rx) = std::sync::mpsc::channel();
        e.engine.send(engine::Cmd::SelectedText(tx));
        Some(SelectionRequest(rx))
    }

    /// Wheel or trackpad movement: goes to a program that tracks the mouse, as
    /// arrow keys to a full-screen program that doesn't, and otherwise scrolls
    /// back through output.
    pub fn wheel(&self, id: TerminalId, event: WheelInput) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Wheel(event));
        }
    }

    pub fn paste(&self, id: TerminalId, text: String) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Paste(text));
        }
    }

    /// Resize the grid and the PTY to the pane showing this Terminal. While a
    /// drag is in progress (`begin_drag`) nothing is sent: the latest size is
    /// kept and applied once when the drag ends.
    pub fn resize(&mut self, id: TerminalId, cols: u16, rows: u16, cell_w: f32, cell_h: f32) {
        if !self.entries.contains_key(&id) {
            return;
        }
        if self.dragging {
            self.held.insert(id, HeldResize(cols, rows, cell_w, cell_h));
            return;
        }
        self.apply_resize(id, HeldResize(cols, rows, cell_w, cell_h));
    }

    fn apply_resize(&mut self, id: TerminalId, HeldResize(cols, rows, cell_w, cell_h): HeldResize) {
        if let Some(e) = self.entries.get_mut(&id) {
            e.size = (cols, rows);
            e.engine.send(engine::Cmd::Resize {
                cols,
                rows,
                cell_w,
                cell_h,
            });
        }
    }

    /// A drag (a chip, or the panel's grip) started: hold every Terminal's
    /// resize so programs aren't sent a SIGWINCH per edge crossing.
    /// Starting again while held changes nothing.
    pub fn begin_drag(&mut self) {
        self.dragging = true;
    }

    /// The drag ended, dropped or cancelled alike: release the hold. Each
    /// Terminal whose last asked-for size differs from the one it has gets
    /// exactly one resize; one that ended where it started gets none.
    /// Does nothing when no drag is in progress.
    pub fn end_drag(&mut self) {
        self.dragging = false;
        let mut held: Vec<_> = self.held.drain().collect();
        held.sort_by_key(|(id, _)| id.0);
        for (id, r) in held {
            if self.entries.get(&id).is_some_and(|e| e.size != (r.0, r.1)) {
                self.apply_resize(id, r);
            }
        }
    }

    /// Whether a drag is holding resizes back.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn set_theme(&self, id: TerminalId, theme: TermTheme) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Theme(theme));
        }
    }

    /// A hidden Terminal keeps parsing but builds no frames and sends no wakes
    /// (except for its shell exiting). Showing it builds a full frame at once.
    pub fn set_visible(&self, id: TerminalId, visible: bool) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Visible(visible));
        }
    }

    /// The latest published frame.
    pub fn frame(&self, id: TerminalId) -> Option<Arc<Frame>> {
        self.entries.get(&id).map(|e| e.engine.frame())
    }

    /// The shell's process id, while the Terminal exists.
    pub fn pid(&self, id: TerminalId) -> Option<u32> {
        self.entries.get(&id).map(|e| e.engine.pid())
    }

    pub fn is_exited(&self, id: TerminalId) -> bool {
        self.entries.get(&id).is_none_or(|e| e.engine.exited())
    }

    /// Busy: a program other than the shell is in the foreground (`tcgetpgrp`
    /// on the PTY differs from the shell's process). A job the shell
    /// backgrounded doesn't count (known gap). An exited Terminal isn't busy.
    pub fn is_busy(&self, id: TerminalId) -> bool {
        self.entries.get(&id).is_some_and(|e| !e.engine.exited() && e.engine.busy())
    }

    /// The Terminal's foreground process group now. `None` when it is gone,
    /// exited or unreadable.
    pub fn foreground_pgid(&self, id: TerminalId) -> Option<i32> {
        self.entries.get(&id).filter(|e| !e.engine.exited()).and_then(|e| e.engine.foreground_pgid())
    }

    /// The foreground group, busy flag and valid report in one read (a single
    /// `tcgetpgrp`). `None` when the Terminal is gone or exited.
    pub fn foreground(&self, id: TerminalId) -> Option<Foreground> {
        self.entries.get(&id).filter(|e| !e.engine.exited()).map(|e| e.engine.foreground())
    }

    /// Whether any Terminal, on any team and shown or hidden, is busy.
    pub fn any_busy(&self) -> bool {
        self.entries.keys().any(|&id| self.is_busy(id))
    }

    /// How many of the team's Terminals have a live shell.
    pub fn open_count(&self, team: &str) -> usize {
        self.entries
            .values()
            .filter(|e| e.team == team && !e.engine.exited())
            .count()
    }

    /// The program's last OSC 7501 report in this Terminal with the foreground
    /// pgid it came with. `None` when it sent none, sent `clear`, the foreground
    /// process group has changed since (the program exited), or the Terminal
    /// is gone or exited. Memory only.
    pub fn program_report(&self, id: TerminalId) -> Option<ProgramReport> {
        self.entries.get(&id).filter(|e| !e.engine.exited()).and_then(|e| e.engine.report())
    }

    /// Every Terminal's attention signals since the last call, by Terminal
    /// in id order, each Terminal's oldest first.
    pub fn take_signals(&self) -> Vec<(TerminalId, Signal)> {
        self.ids()
            .into_iter()
            .flat_map(|id| {
                let signals = self.entries.get(&id).map(|e| e.engine.take_signals()).unwrap_or_default();
                signals.into_iter().map(move |s| (id, s))
            })
            .collect()
    }

    pub fn ids(&self) -> Vec<TerminalId> {
        let mut ids: Vec<_> = self.entries.keys().copied().collect();
        ids.sort();
        ids
    }

    /// Stop a Terminal: SIGHUP to the shell and its foreground process group,
    /// SIGKILL after 2 seconds, reap the child, and end all three threads.
    /// Returns at once; the Terminal is gone from the set immediately.
    pub fn close(&mut self, id: TerminalId) -> Option<Closing> {
        let entry = self.entries.remove(&id)?;
        let handle = std::thread::Builder::new()
            .name("term-close".into())
            .spawn(move || entry.engine.shutdown())
            .ok()?;
        Some(Closing { handle })
    }

    /// Close every Terminal on every team with the explicit close.
    pub fn close_all(&mut self) -> Vec<Closing> {
        let ids = self.ids();
        ids.into_iter().filter_map(|id| self.close(id)).collect()
    }

    /// Test hook: show the top of the scrollback.
    #[cfg(test)]
    fn scroll_top(&self, id: TerminalId) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::ScrollTop);
        }
    }

    /// Test hook: make the owner thread panic.
    #[cfg(test)]
    fn crash_owner(&self, id: TerminalId) {
        if let Some(e) = self.entries.get(&id) {
            e.engine.send(engine::Cmd::Panic);
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod selection_wait {
    use super::SelectionRequest;
    use std::time::{Duration, Instant};

    #[test]
    fn the_off_thread_wait_returns_the_answer() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Some("hello".to_string())).unwrap();
        let got = iced::futures::executor::block_on(SelectionRequest(rx).wait_off_thread());
        assert_eq!(got.as_deref(), Some("hello"));
    }

    #[test]
    fn the_off_thread_wait_gives_up_after_500_ms_and_the_caller_never_blocks_on_it() {
        let (_tx, rx) = std::sync::mpsc::channel::<Option<String>>();
        let started = Instant::now();
        let fut = SelectionRequest(rx).wait_off_thread();
        // Building the future does no waiting: only awaiting it does.
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(iced::futures::executor::block_on(fut), None);
        assert!(started.elapsed() >= Duration::from_millis(450));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
