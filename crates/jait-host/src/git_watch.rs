//! Git bar data for attached Terminals only (JRST-807, ADR 0007).
//!
//! The Host reads git for a Terminal only while at least one client is
//! attached to it, and pushes `Event::Git` only when the value changes. With
//! nobody attached nothing runs: no timer, no `git`, no folder lookups.
//!
//! Cadence is the app's (`GIT_POLL`): each tick (1 s) follows the shell's
//! folder; git is read when the folder moved to another work tree, a program
//! just gave the prompt back, or [`GIT_POLL`] has passed. Probes block, so
//! they run on `spawn_blocking`. A Terminal outside a repo yields
//! `Event::Git { repo: None }` once, not an error.
//!
//! Hooks: [`GitWatch::poke`] (attach calls it: resend the current value and
//! wake the task), [`GitWatch::runs`] (how many git reads ran, for tests),
//! [`tick`] is public so tests drive it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use jait_proto::control::{Event, GitBar, TerminalState};
use jait_term::git::{self, GitStatus, Head};
use tokio::sync::Notify;

use crate::host::Ctx;

/// How often the shell's folder is checked while someone is attached.
pub const TICK: Duration = Duration::from_secs(1);
/// How long between git reads when nothing else prompts one.
pub const GIT_POLL: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Term {
    root: Option<PathBuf>,
    read_at: Option<Instant>,
    busy: bool,
    /// What clients were last told (`None` = nothing yet).
    sent: Option<Option<GitBar>>,
}

/// Per-Terminal git memory and the watcher's wake-up.
#[derive(Default)]
pub struct GitWatch {
    terms: Mutex<HashMap<String, Term>>,
    wake: Arc<Notify>,
    runs: AtomicU64,
}

impl GitWatch {
    /// A client attached: it gets the current value on the next tick, even if
    /// unchanged, and the watcher wakes.
    pub fn poke(&self, id: &str) {
        if let Some(t) = self.lock().get_mut(id) {
            t.sent = None;
        }
        self.wake.notify_one();
    }

    /// How many `git` reads have run (0 while nothing was ever attached).
    pub fn runs(&self) -> u64 {
        self.runs.load(Ordering::Relaxed)
    }

    /// How many Terminals are being followed.
    pub fn tracked(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Term>> {
        self.terms.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// (id, shell pid, busy) of every Terminal with a client attached.
fn attached(ctx: &Ctx) -> Vec<(String, u32, bool)> {
    ctx.live
        .open_ids()
        .into_iter()
        .filter_map(|id| {
            let (pid, busy, any) = ctx.live.with_running(&id, |r| {
                let any = !r.stream.lock().unwrap_or_else(|p| p.into_inner()).sessions.is_empty();
                (r.engine.pid(), r.engine.busy(), any)
            })?;
            any.then_some((id, pid, busy))
        })
        .collect()
}

/// The bar for a git status.
pub fn bar(root: &std::path::Path, s: &GitStatus) -> GitBar {
    let (branch, commit) = match &s.head {
        Some(Head::Branch(b)) => (Some(b.clone()), None),
        Some(Head::Detached(c)) => (None, c.clone()),
        None => (None, None),
    };
    GitBar {
        root: root.to_string_lossy().into_owned(),
        branch,
        commit,
        ahead: s.ahead_behind.map(|(a, _)| a),
        behind: s.ahead_behind.map(|(_, b)| b),
        staged: s.staged.len() as u32,
        modified: s.modified.len() as u32,
        untracked: s.untracked.len() as u32,
        conflicted: s.conflicted.len() as u32,
        operation: s.operation.map(|o| o.label().to_string()),
    }
}

struct Probe {
    root: Option<PathBuf>,
    /// `Some(value)` when git was read (`None` inside = no repo); `None` when
    /// nothing was read or the read failed (keep what was sent).
    value: Option<Option<GitBar>>,
    ran: bool,
}

/// Blocking: follow the shell's folder and read git if due.
fn probe(pid: u32, prev_root: Option<PathBuf>, due: bool) -> Probe {
    let root = match git::live_cwd(pid) {
        Some(cwd) => git::repo_root(&cwd),
        None => prev_root.clone(),
    };
    let moved = root != prev_root;
    let Some(r) = root.clone() else {
        // Outside a repo: report "no repo" when due or just moved out.
        return Probe { root, value: (due || moved).then_some(None), ran: false };
    };
    if !(due || moved) {
        return Probe { root, value: None, ran: false };
    }
    let value = git::read(&r).map(|s| Some(bar(&r, &s)));
    Probe { root, value, ran: true }
}

/// Put (or clear) the branch on the Terminal's roster entry.
fn set_branch(ctx: &Ctx, id: &str, branch: Option<String>) {
    ctx.roster.update(id, |e| {
        if e.state == TerminalState::Stopped {
            return;
        }
        let mut info = e.sidebar.take().unwrap_or_default();
        info.branch = branch;
        e.sidebar = info.or_none();
    });
}

/// One pass over the attached Terminals. Pushes `Event::Git` for each whose
/// value changed.
pub async fn tick(ctx: &Ctx, now: Instant) {
    let list = attached(ctx);
    // Terminals nobody is attached to forget their memory (a re-attach resends).
    ctx.git.lock().retain(|id, _| list.iter().any(|(l, ..)| l == id));
    for (id, pid, busy) in list {
        let (prev_root, due) = {
            let mut g = ctx.git.lock();
            let t = g.entry(id.clone()).or_default();
            let finished = t.busy && !busy;
            t.busy = busy;
            let due = finished || t.sent.is_none() || t.read_at.is_none_or(|at| now.duration_since(at) >= GIT_POLL);
            (t.root.clone(), due)
        };
        let p = tokio::task::spawn_blocking(move || probe(pid, prev_root, due)).await;
        let Ok(p) = p else { continue };
        if p.ran {
            ctx.git.runs.fetch_add(1, Ordering::Relaxed);
        }
        let event = {
            let mut g = ctx.git.lock();
            // Detached while the probe ran: nothing to record.
            let Some(t) = g.get_mut(&id) else { continue };
            t.root = p.root;
            if p.value.is_some() || due {
                t.read_at = Some(now);
            }
            match p.value {
                Some(v) if t.sent.as_ref() != Some(&v) => {
                    t.sent = Some(v.clone());
                    Some(Event::Git { terminal_id: id.clone(), repo: v })
                }
                _ => None,
            }
        };
        if let Some(e) = event {
            // The Terminals-section row shows the branch (JRST-830): the roster
            // entry carries it, so it is sent only when it changes.
            if let Event::Git { repo, .. } = &e {
                set_branch(ctx, &id, repo.as_ref().and_then(|r| r.branch.clone()));
            }
            ctx.broadcast(e);
        }
    }
}

/// The Host-wide watcher: sleeps on a `Notify` while nothing is attached.
pub fn spawn(ctx: &Arc<Ctx>) {
    let wake = ctx.git.wake.clone();
    let ctx: Weak<Ctx> = Arc::downgrade(ctx);
    tokio::spawn(async move {
        loop {
            {
                let Some(ctx) = ctx.upgrade() else { return };
                if !attached(&ctx).is_empty() {
                    tick(&ctx, Instant::now()).await;
                    drop(ctx);
                    tokio::time::sleep(TICK).await;
                    continue;
                }
                ctx.git.lock().clear();
            }
            wake.notified().await;
        }
    });
}
