//! Busy and Needs you / Working / Idle for every Open Terminal (JRST-804).
//!
//! The Host runs the same rules the app used (`jait_term::{attention, status,
//! activity}`) for each Open Terminal, attached or not, and writes a change to
//! the roster only when `state` or `busy` really differ (one delta per tick).
//!
//! Performance: one Host-wide task. It sleeps on a `Notify` while no Terminal
//! is Open (no timer, no sampling) and ticks every [`TICK`] while any is. It is
//! woken by [`Status::poke`] when a Terminal opens (`Ctx::attach`).
//!
//! Hooks for later tickets: [`Status::need`] and [`Status::clear_need`] (focus
//! clears Needs you, JRST-805); notify events (JRST-806) can read the signals
//! and need changes in [`tick`]. [`tick`] is public so tests drive a fake clock.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use jait_proto::control::{Event, NeedKind, SidebarInfo, TerminalState};
use jait_term::activity::ActivityProbe;
use jait_term::attention::{self, Need};
use jait_term::engine::Foreground;
use jait_term::program::ProgramKind;
use jait_term::status::{notify, Bucket, ReportedState, StatusEntry, StatusInputs};
use jait_term::{Signal, TerminalId};
use tokio::sync::Notify;

use crate::host::Ctx;

/// The sampler cadence (the app's activity tick).
pub const TICK: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Term {
    need: Option<Need>,
    entry: Option<StatusEntry>,
}

#[derive(Default)]
struct Inner {
    ids: HashMap<String, TerminalId>,
    next: u64,
    probe: ActivityProbe,
    terms: HashMap<String, Term>,
    watched: HashSet<String>,
}

/// Per-Terminal status memory and the sampler's wake-up.
#[derive(Default)]
pub struct Status {
    inner: Mutex<Inner>,
    wake: Arc<Notify>,
}

impl Status {
    /// A Terminal opened: wake the sampler (it reads it at once).
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    /// Placeholder seam for focus (JRST-801/805): mark a Terminal as one some
    /// client is looking at (and the app focused), which silences notify
    /// events for it. Nothing calls this until clients report focus.
    pub fn set_watched(&self, id: &str, watched: bool) {
        let mut g = self.lock();
        if watched {
            g.watched.insert(id.to_string());
        } else {
            g.watched.remove(id);
        }
    }

    /// Forget a Terminal that stopped (its need and clocks).
    pub fn forget(&self, id: &str) {
        let mut g = self.lock();
        g.watched.remove(id);
        g.terms.remove(id);
        if let Some(tid) = g.ids.remove(id) {
            g.probe.retain_terminals(|t| t != tid);
        }
    }

    /// How many Terminals the sampler is tracking (0 when none is Open).
    pub fn tracked(&self) -> usize {
        self.lock().terms.len()
    }

    /// What the Terminal needs the person for, if anything.
    pub fn need(&self, id: &str) -> Option<Need> {
        self.lock().terms.get(id).and_then(|t| t.need)
    }

    /// Clear a Terminal's need (the person looked, JRST-805). The roster
    /// follows on the next [`tick`].
    pub fn clear_need(&self, id: &str) {
        if let Some(t) = self.lock().terms.get_mut(id) {
            t.need = None;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The Need kind as the roster carries it (JRST-868). A blocked program's
/// sub-kind (permission, question, auth) is not sent: no client shows it.
pub fn need_kind(need: Need) -> NeedKind {
    match need {
        Need::Blocked(_) => NeedKind::Blocked,
        Need::Error => NeedKind::Error,
        Need::Done => NeedKind::Done,
        Need::Notified => NeedKind::Notified,
        Need::Bell => NeedKind::Bell,
    }
}

fn state_of(bucket: Bucket) -> TerminalState {
    match bucket {
        Bucket::NeedsYou => TerminalState::NeedsYou,
        Bucket::Working => TerminalState::Working,
        Bucket::Idle => TerminalState::Idle,
    }
}

/// One reading of every Open Terminal: fold queued signals, sample, apply the
/// rules, and write the changes to the roster as one delta.
pub fn tick(ctx: &Ctx, now: Instant) {
    let reads: Vec<(String, Foreground, Vec<Signal>)> = ctx
        .live
        .open_ids()
        .into_iter()
        .filter_map(|id| {
            let (fg, signals) = ctx.live.with_running(&id, |r| (r.engine.foreground(), r.engine.take_signals()))?;
            Some((id, fg, signals))
        })
        .collect();

    let mut updates: Vec<(String, TerminalState, bool, Option<NeedKind>, SidebarInfo)> = Vec::new();
    let mut banners: Vec<Event> = Vec::new();
    {
        let mut g = ctx.status.lock();
        let inner = &mut *g;
        let mut feeds = Vec::new();
        for (id, fg, _) in &reads {
            let next = inner.next;
            let tid = *inner.ids.entry(id.clone()).or_insert(TerminalId(next));
            if tid.0 == next {
                inner.next += 1;
            }
            feeds.push((tid, fg.clone()));
        }
        inner.probe.sample(feeds, now);
        inner.terms.retain(|id, _| reads.iter().any(|(r, ..)| r == id));
        inner.ids.retain(|id, _| reads.iter().any(|(r, ..)| r == id));
        for (id, fg, signals) in &reads {
            let tid = inner.ids[id];
            let term = inner.terms.entry(id.clone()).or_default();
            // Unattached by default: nobody is "watching" (focus is JRST-805).
            // Focus has no client input yet: `watched` is the placeholder seam.
            let watched = inner.watched.contains(id);
            let name = ctx.roster.get(id).map(|e| e.name).unwrap_or_default();
            for s in signals {
                let prev = term.need;
                term.need = attention::fold(prev, s, watched);
                if let Some(n) = notify(prev, term.need, s, &name, watched, watched) {
                    banners.push(Event::Notify { terminal_id: id.clone(), title: n.title, body: n.body });
                }
            }
            let act = inner.probe.get(tid);
            let inputs = StatusInputs {
                need: term.need,
                busy: fg.busy,
                fg_pgid: fg.pgid,
                report: fg.report.as_ref().map(|r| ReportedState { state: r.state, pgid: r.pgid }),
                cpu_active: act.is_some_and(|a| a.cpu_active),
                cpu_active_at: act.and_then(|a| a.cpu_active_at),
            };
            let entry = StatusEntry::commit(term.entry, &inputs, now);
            term.entry = Some(entry);
            let program = SidebarInfo {
                title: fg.report.as_ref().map(|r| r.title.clone()).unwrap_or_default(),
                program: act.and_then(|a| a.name.clone()).or_else(|| fg.report.as_ref().map(|r| r.app.clone())).unwrap_or_default(),
                claude: act.is_some_and(|a| a.kind == ProgramKind::Claude),
                branch: None,
            };
            updates.push((id.clone(), state_of(entry.bucket), fg.busy, term.need.map(need_kind), program));
        }
    }
    for b in banners {
        ctx.broadcast(b);
    }
    if updates.is_empty() {
        return;
    }
    ctx.roster.modify(|e| {
        let Some((_, state, busy, need, program)) = updates.iter().find(|u| u.0 == e.terminal_id) else { return };
        if e.state == TerminalState::Stopped {
            return;
        }
        e.state = *state;
        e.busy = *busy;
        e.need = *need;
        // The branch is the git watcher's: keep it, replace the rest.
        let branch = e.sidebar.take().and_then(|s| s.branch);
        e.sidebar = SidebarInfo { branch, ..program.clone() }.or_none();
    });
}

/// Start the Host-wide sampler task. Holds the Host weakly.
pub fn spawn(ctx: &Arc<Ctx>) {
    let wake = ctx.status.wake.clone();
    let ctx: Weak<Ctx> = Arc::downgrade(ctx);
    tokio::spawn(async move {
        loop {
            {
                let Some(ctx) = ctx.upgrade() else { return };
                if !ctx.live.open_ids().is_empty() {
                    tick(&ctx, Instant::now());
                    drop(ctx);
                    tokio::time::sleep(TICK).await;
                    continue;
                }
            }
            // Nothing Open: no timer, no sampling, until a Terminal opens.
            wake.notified().await;
        }
    });
}
