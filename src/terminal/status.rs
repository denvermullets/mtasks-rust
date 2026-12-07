//! What a Terminal is doing: Busy, and the Needs you / Working / Idle state.
//! Plain rules over explicit inputs (foreground program, CPU sample, attention
//! need, the program's own report), with no Iced, no database, no processes
//! and no clock reads: the caller passes `now`. Memory only, never synced.
//!
//! **Needs you** is any Need but a bare bell; **Working** is the program's own
//! report while its process group is still in the foreground, else Busy with
//! CPU in the last window; everything else is **Idle**. Attention signals
//! (bell, OSC 9, 777, 7501) and the focus rule that clears them live in
//! `attention::fold`; its result feeds `StatusInputs::need`.
use std::time::{Duration, Instant};

use super::attention::{default_body, titled};
use super::{Need, ProgramState, Signal};

/// What a Terminal is doing. Declared in the header counts' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Bucket {
    NeedsYou,
    Working,
    Idle,
}

/// What a program last said about itself (OSC 7501), with the foreground
/// process group it came from. Only trusted while that group is still the
/// foreground one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportedState {
    pub state: ProgramState,
    pub pgid: i32,
}

/// The facts the state rules read for one Terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatusInputs {
    pub need: Option<Need>,
    pub busy: bool,
    /// The foreground process group now, if known.
    pub fg_pgid: Option<i32>,
    pub report: Option<ReportedState>,
    /// The latest CPU sample over the foreground group: used enough CPU.
    pub cpu_active: bool,
    /// When the latest *active* CPU sample was taken, if any.
    pub cpu_active_at: Option<Instant>,
}

/// Busy: the shell has handed the foreground to a program, i.e. the
/// foreground group is known and is not the shell's own.
pub fn is_busy(fg_pgid: Option<i32>, shell_pid: i32) -> bool {
    fg_pgid.is_some_and(|fg| fg != shell_pid)
}

/// Why a Terminal is in the bucket the rules give it right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// Needs you, or Idle for want of anything better.
    Plain,
    /// Decided by the program's own report.
    Report,
    /// Decided by the CPU rule.
    Cpu,
}

/// The bucket the stateless rules give these inputs, and what decided it.
pub fn rule(i: &StatusInputs) -> (Bucket, Basis) {
    if matches!(i.need, Some(need) if need != Need::Bell) {
        return (Bucket::NeedsYou, Basis::Plain);
    }
    if let (Some(report), Some(fg)) = (i.report, i.fg_pgid) {
        if report.pgid == fg {
            let bucket = if report.state == ProgramState::Working {
                Bucket::Working
            } else {
                Bucket::Idle
            };
            return (bucket, Basis::Report);
        }
    }
    if i.busy && i.cpu_active {
        (Bucket::Working, Basis::Cpu)
    } else {
        (Bucket::Idle, Basis::Cpu)
    }
}

/// How long a Terminal stays Working under the CPU rule after its last
/// active sample.
pub const WORKING_LINGER: Duration = Duration::from_secs(10);

/// What is remembered about one Terminal between readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusEntry {
    /// The bucket in force, which can lag the rules while Working lingers.
    pub bucket: Bucket,
    /// When `bucket` was entered.
    pub entered: Instant,
    /// The last reading with an active CPU sample.
    pub last_active: Option<Instant>,
}

impl StatusEntry {
    /// Decide the committed state for one Terminal: moves take effect at
    /// once except leaving Working under the CPU rule, which waits for
    /// `WORKING_LINGER` without an active sample. The clock resets only when
    /// a move takes effect. `prev` is `None` the first time it is seen.
    pub fn commit(prev: Option<StatusEntry>, i: &StatusInputs, now: Instant) -> StatusEntry {
        let (raw, basis) = rule(i);
        let active = i.busy && i.cpu_active;
        let mut entry = prev.unwrap_or(StatusEntry { bucket: raw, entered: now, last_active: None });
        if active {
            // The sample's own instant, never later than now and never
            // earlier than one already seen.
            let at = i.cpu_active_at.map_or(now, |at| at.min(now));
            entry.last_active = entry.last_active.max(Some(at));
        }
        let lingering = raw == Bucket::Idle
            && basis == Basis::Cpu
            && entry.bucket == Bucket::Working
            && entry.last_active.is_some_and(|t| now.saturating_duration_since(t) < WORKING_LINGER);
        if raw != entry.bucket && !lingering {
            entry.bucket = raw;
            entry.entered = now;
        }
        entry
    }
}

/// A banner to post about a Terminal. `title` already names the Terminal.
/// Each client delivers it its own way (a Mac banner here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notify {
    pub title: String,
    pub body: String,
}

/// Is a banner due now that `signal` moved a Terminal's need from `prev` to
/// `next` (see `attention::fold`)? `name` is the Terminal's name. `looked_at`:
/// the Terminal is in a pane on screen; `app_focused`: the window has focus.
/// Only both together count as the person watching, and then nothing posts.
///
/// A banner goes out when a program status first reaches blocked, done or
/// error (the same need again posts nothing), and for each desktop
/// notification unless a status already flagged the Terminal: a program that
/// sends both for one event gets one banner. A bell never banners.
pub fn notify(
    prev: Option<Need>,
    next: Option<Need>,
    signal: &Signal,
    name: &str,
    looked_at: bool,
    app_focused: bool,
) -> Option<Notify> {
    if looked_at && app_focused {
        return None;
    }
    match signal {
        Signal::Status { title, message, .. } => {
            let next = next.filter(|n| n.set_by_status() && prev != Some(*n))?;
            Some(Notify {
                title: titled(name, title),
                body: if message.trim().is_empty() { default_body(next).to_string() } else { message.clone() },
            })
        }
        Signal::Notification { title, body } => {
            if prev.is_some_and(Need::set_by_status) {
                return None;
            }
            Some(Notify {
                title: titled(name, title),
                body: if body.trim().is_empty() {
                    default_body(Need::Notified).to_string()
                } else {
                    body.clone()
                },
            })
        }
        Signal::Bell => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::attention;
    use super::super::{BlockKind, Signal};
    use super::*;

    fn at(base: Instant, s: u64) -> Instant {
        base + Duration::from_secs(s)
    }

    fn working_report(pgid: i32) -> Option<ReportedState> {
        Some(ReportedState { state: ProgramState::Working, pgid })
    }

    #[test]
    fn busy_is_a_foreground_group_that_is_not_the_shells() {
        assert!(!is_busy(Some(10), 10), "shell at its prompt");
        assert!(is_busy(Some(11), 10), "a program running");
        assert!(!is_busy(None, 10), "unreadable foreground");
    }

    #[test]
    fn bucket_rules() {
        let base = StatusInputs { fg_pgid: Some(100), ..Default::default() };
        let rep = |state, pgid| Some(ReportedState { state, pgid });
        let cases = [
            ("blocked", StatusInputs { need: Some(Need::Blocked(BlockKind::Permission)), ..base }, Bucket::NeedsYou),
            ("error", StatusInputs { need: Some(Need::Error), ..base }, Bucket::NeedsYou),
            ("done", StatusInputs { need: Some(Need::Done), ..base }, Bucket::NeedsYou),
            ("notified", StatusInputs { need: Some(Need::Notified), ..base }, Bucket::NeedsYou),
            ("bell only", StatusInputs { need: Some(Need::Bell), ..base }, Bucket::Idle),
            ("need beats report", StatusInputs { need: Some(Need::Done), report: working_report(100), ..base }, Bucket::NeedsYou),
            ("need beats cpu", StatusInputs { need: Some(Need::Done), busy: true, cpu_active: true, ..base }, Bucket::NeedsYou),
            ("bell keeps working", StatusInputs { need: Some(Need::Bell), busy: true, cpu_active: true, ..base }, Bucket::Working),
            ("working report", StatusInputs { report: working_report(100), ..base }, Bucket::Working),
            ("report beats quiet cpu", StatusInputs { busy: true, report: working_report(100), ..base }, Bucket::Working),
            ("idle report beats cpu", StatusInputs { busy: true, cpu_active: true, report: rep(ProgramState::Idle, 100), ..base }, Bucket::Idle),
            ("other report state", StatusInputs { busy: true, cpu_active: true, report: rep(ProgramState::Done, 100), ..base }, Bucket::Idle),
            ("stale report ignored", StatusInputs { report: working_report(99), ..base }, Bucket::Idle),
            ("stale report falls to cpu", StatusInputs { busy: true, cpu_active: true, report: rep(ProgramState::Idle, 99), ..base }, Bucket::Working),
            ("unknown fg ignores report", StatusInputs { fg_pgid: None, report: working_report(100), ..base }, Bucket::Idle),
            ("busy and cpu active", StatusInputs { busy: true, cpu_active: true, ..base }, Bucket::Working),
            ("busy and quiet", StatusInputs { busy: true, ..base }, Bucket::Idle),
            ("shell at prompt with cpu", StatusInputs { cpu_active: true, ..base }, Bucket::Idle),
            ("plain shell", base, Bucket::Idle),
        ];
        for (name, inputs, want) in cases {
            assert_eq!(rule(&inputs).0, want, "{name}");
        }
    }

    #[test]
    fn working_lingers_ten_seconds_without_an_active_sample() {
        let t0 = Instant::now();
        let quiet = StatusInputs { busy: true, fg_pgid: Some(100), ..Default::default() };
        let active = StatusInputs { cpu_active: true, cpu_active_at: Some(at(t0, 2)), ..quiet };
        let e = StatusEntry::commit(None, &quiet, at(t0, 0));
        assert_eq!(e.bucket, Bucket::Idle);
        let e = StatusEntry::commit(Some(e), &active, at(t0, 2));
        assert_eq!((e.bucket, e.entered), (Bucket::Working, at(t0, 2)));
        let e = StatusEntry::commit(Some(e), &quiet, at(t0, 11));
        assert_eq!(e.bucket, Bucket::Working, "9 s quiet");
        let e = StatusEntry::commit(Some(e), &quiet, at(t0, 12));
        assert_eq!((e.bucket, e.entered), (Bucket::Idle, at(t0, 12)), "10 s quiet");
    }

    #[test]
    fn a_report_and_a_need_move_at_once_with_no_linger() {
        let t0 = Instant::now();
        let active = StatusInputs {
            busy: true,
            cpu_active: true,
            cpu_active_at: Some(t0),
            fg_pgid: Some(100),
            ..Default::default()
        };
        let e = StatusEntry::commit(None, &active, t0);
        assert_eq!(e.bucket, Bucket::Working);
        let idle_report = StatusInputs { report: Some(ReportedState { state: ProgramState::Idle, pgid: 100 }), ..active };
        let e = StatusEntry::commit(Some(e), &idle_report, at(t0, 1));
        assert_eq!(e.bucket, Bucket::Idle, "the program says idle: no linger");
        let needy = StatusInputs { need: Some(Need::Done), ..active };
        let e = StatusEntry::commit(Some(e), &needy, at(t0, 2));
        assert_eq!(e.bucket, Bucket::NeedsYou);
        let quiet = StatusInputs { busy: true, fg_pgid: Some(100), ..Default::default() };
        let e = StatusEntry::commit(Some(e), &quiet, at(t0, 3));
        assert_eq!(e.bucket, Bucket::Idle, "cleared with no CPU: straight to Idle");
    }

    fn sig_status(state: ProgramState) -> Signal {
        Signal::Status { state, app: "claude".into(), title: String::new(), message: String::new() }
    }

    /// Fold `signal` into attention, then read the resulting bucket.
    fn bucket_after(signal: &Signal, watching: bool) -> Bucket {
        let need = attention::fold(None, signal, watching);
        rule(&StatusInputs { need, fg_pgid: Some(1), ..Default::default() }).0
    }

    #[test]
    fn each_attention_signal_moves_the_state_unless_watched() {
        let notif = Signal::Notification { title: String::new(), body: String::new() };
        assert_eq!(bucket_after(&Signal::Bell, false), Bucket::Idle, "bell is badge only");
        assert_eq!(bucket_after(&notif, false), Bucket::NeedsYou, "OSC 9 / 777");
        assert_eq!(bucket_after(&sig_status(ProgramState::Done), false), Bucket::NeedsYou, "OSC 7501 done");
        assert_eq!(bucket_after(&sig_status(ProgramState::Error), false), Bucket::NeedsYou);
        assert_eq!(
            bucket_after(&sig_status(ProgramState::Blocked(BlockKind::Permission)), false),
            Bucket::NeedsYou
        );
        for s in [&notif, &sig_status(ProgramState::Done), &Signal::Bell] {
            assert_eq!(bucket_after(s, true), Bucket::Idle, "watching clears / suppresses");
        }
        // A program moving on (working / clear) drops the need.
        let need = attention::fold(Some(Need::Done), &sig_status(ProgramState::Working), false);
        assert_eq!(need, None);
    }

    fn notify_for(prev: Option<Need>, signal: &Signal, looked_at: bool, app_focused: bool) -> Option<Notify> {
        let next = attention::fold(prev, signal, looked_at && app_focused);
        notify(prev, next, signal, "api", looked_at, app_focused)
    }

    #[test]
    fn notify_on_a_move_into_needs_you() {
        let blocked = sig_status(ProgramState::Blocked(BlockKind::Permission));
        let n = notify_for(None, &blocked, false, true).expect("a banner");
        assert_eq!((n.title.as_str(), n.body.as_str()), ("api", "Needs your permission"));
        assert!(notify_for(Some(Need::Blocked(BlockKind::Permission)), &sig_status(ProgramState::Done), false, true)
            .is_some());
    }

    #[test]
    fn no_notify_while_the_terminal_is_being_looked_at() {
        let done = sig_status(ProgramState::Done);
        assert_eq!(notify_for(None, &done, true, true), None);
        // On screen but the app is in the background, or focused on another pane: still due.
        assert!(notify_for(None, &done, true, false).is_some());
        assert!(notify_for(None, &done, false, true).is_some());
    }

    #[test]
    fn no_repeat_for_the_same_need() {
        let blocked = sig_status(ProgramState::Blocked(BlockKind::Question));
        assert_eq!(notify_for(Some(Need::Blocked(BlockKind::Question)), &blocked, false, true), None);
        let notif = Signal::Notification { title: String::new(), body: "x".into() };
        assert_eq!(notify_for(Some(Need::Done), &notif, false, true), None, "a status already flagged it");
        assert_eq!(notify_for(None, &Signal::Bell, false, true), None);
        assert_eq!(notify_for(Some(Need::Done), &sig_status(ProgramState::Idle), false, true), None);
    }
}
