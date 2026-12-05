//! The Terminals section's rows: the pure module that turns one snapshot of
//! every Open Terminal into the ordered list the sidebar, the palette and
//! Cmd+P all read. No Iced, no database, no processes; the caller passes the
//! facts it gathered and `now` (never read here). Status is in memory only
//! and never synced.
//!
//! Buckets (spec "Buckets"): **Needs you** is any Need but a bare bell;
//! **Working** is the program's own report while its process group is still
//! in the foreground, else Busy with CPU in the last window; everything else
//! is **Idle**.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::tabs::TabId;
use crate::terminal::{Need, ProgramState, TerminalId};

pub use crate::terminal::program::ProgramKind;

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

/// Everything the list needs to know about one Open Terminal in an open Tab.
#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub id: TerminalId,
    pub tab_id: TabId,
    pub tab_title: String,
    pub name: String,
    /// On screen and focused.
    pub current: bool,
    pub need: Option<Need>,
    pub busy: bool,
    /// The foreground process group now, if known.
    pub fg_pgid: Option<i32>,
    pub report: Option<ReportedState>,
    /// The latest CPU sample over the foreground group: used enough CPU.
    pub cpu_active: bool,
    /// When the latest *active* CPU sample was taken, if any. The Working
    /// linger counts from here, not from when the list was rebuilt.
    pub cpu_active_at: Option<Instant>,
    /// The title the program set in its OSC 7501 report; empty if none.
    pub program_title: String,
    /// The issue identifier from the Terminal's branch, if any.
    pub branch_issue: Option<String>,
    /// The foreground program's name (a shell at a prompt: the shell).
    pub program_name: String,
    pub kind: ProgramKind,
}

/// The colour of a row's state dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    /// Needs you (amber).
    NeedsYou,
    /// Needs you because the program failed (red).
    NeedsYouError,
    /// Working (accent).
    Working,
    /// Idle (muted).
    Idle,
}

/// Why a Terminal is in the bucket the rules give it right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Basis {
    /// Needs you, or Idle for want of anything better.
    Plain,
    /// Decided by the program's own report.
    Report,
    /// Decided by the CPU rule.
    Cpu,
}

/// The bucket the stateless rules give a snapshot, and what decided it.
pub(crate) fn rule(snap: &TerminalSnapshot) -> (Bucket, Basis) {
    if matches!(snap.need, Some(need) if need != Need::Bell) {
        return (Bucket::NeedsYou, Basis::Plain);
    }
    if let (Some(report), Some(fg)) = (snap.report, snap.fg_pgid) {
        if report.pgid == fg {
            let bucket = if report.state == ProgramState::Working {
                Bucket::Working
            } else {
                Bucket::Idle
            };
            return (bucket, Basis::Report);
        }
    }
    if snap.busy && snap.cpu_active {
        (Bucket::Working, Basis::Cpu)
    } else {
        (Bucket::Idle, Basis::Cpu)
    }
}

/// How long a Terminal stays Working under the CPU rule after its last
/// active sample.
pub const WORKING_LINGER: Duration = Duration::from_secs(10);

/// What the list remembers about one Terminal between snapshots. Plain data,
/// in memory only; drop it when the Terminal stops, closes or its Tab closes
/// (`TerminalListState::build` also drops any Terminal missing from a
/// snapshot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalListEntry {
    /// The bucket in force, which can lag the rules while Working lingers.
    bucket: Bucket,
    /// When `bucket` was entered: the row's time in bucket.
    entered: Instant,
    /// The last snapshot with an active CPU sample.
    last_active: Option<Instant>,
}

/// The state kept between snapshots, per Terminal.
#[derive(Debug, Default)]
pub struct TerminalListState {
    entries: HashMap<TerminalId, TerminalListEntry>,
}

impl TerminalListState {
    /// How many Terminals the state remembers.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Fold a snapshot taken at `now` into the state and return the rows.
    pub fn build(&mut self, snaps: &[TerminalSnapshot], now: Instant) -> TerminalList {
        self.entries.retain(|id, _| snaps.iter().any(|s| s.id == *id));
        // Rows keep the snapshot's order (Tab bar order, then strip order) and
        // never move when a Terminal changes bucket; the dot shows the state.
        let rows: Vec<TerminalRow> = snaps
            .iter()
            .map(|snap| {
                let entry = self.commit(snap, now);
                TerminalRow::new(snap, entry.bucket, entry.entered)
            })
            .collect();
        let mut counts = BucketCounts::default();
        for row in &rows {
            match row.bucket {
                Bucket::NeedsYou => counts.needs_you += 1,
                Bucket::Working => counts.working += 1,
                Bucket::Idle => counts.idle += 1,
            }
        }
        TerminalList { rows, counts }
    }

    /// Decide the committed bucket for one Terminal: moves take effect at
    /// once except leaving Working under the CPU rule, which waits for
    /// `WORKING_LINGER` without an active sample. The clock resets only when
    /// a move takes effect.
    fn commit(&mut self, snap: &TerminalSnapshot, now: Instant) -> TerminalListEntry {
        let (raw, basis) = rule(snap);
        let active = snap.busy && snap.cpu_active;
        let entry = self.entries.entry(snap.id).or_insert(TerminalListEntry {
            bucket: raw,
            entered: now,
            last_active: None,
        });
        if active {
            // The sample's own instant, never later than now and never
            // earlier than one already seen.
            let at = snap.cpu_active_at.map_or(now, |at| at.min(now));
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
        *entry
    }
}

/// One row of the Terminals section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRow {
    pub id: TerminalId,
    pub tab_id: TabId,
    pub bucket: Bucket,
    /// When the Terminal entered its bucket; the row shows `now - entered`.
    pub entered: Instant,
    pub kind: ProgramKind,
    pub dot: Dot,
    pub name: String,
    pub tab_title: String,
    /// What the Terminal is on: the program's title, else the branch's
    /// issue, else the foreground program's name.
    pub middle: String,
    /// On screen and focused.
    pub current: bool,
}

impl TerminalRow {
    fn new(snap: &TerminalSnapshot, bucket: Bucket, entered: Instant) -> Self {
        let dot = match bucket {
            Bucket::NeedsYou if snap.need == Some(Need::Error) => Dot::NeedsYouError,
            Bucket::NeedsYou => Dot::NeedsYou,
            Bucket::Working => Dot::Working,
            Bucket::Idle => Dot::Idle,
        };
        TerminalRow {
            id: snap.id,
            tab_id: snap.tab_id,
            bucket,
            entered,
            kind: snap.kind,
            dot,
            name: snap.name.clone(),
            tab_title: snap.tab_title.clone(),
            middle: middle_text(snap),
            current: snap.current,
        }
    }
}

/// The second line's tail: program title, else branch issue, else program
/// name. Empty values fall through.
fn middle_text(snap: &TerminalSnapshot) -> String {
    let title = snap.program_title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    match snap.branch_issue.as_deref().map(str::trim) {
        Some(issue) if !issue.is_empty() => issue.to_string(),
        _ => snap.program_name.clone(),
    }
}

/// How many Terminals sit in each bucket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BucketCounts {
    pub needs_you: usize,
    pub working: usize,
    pub idle: usize,
}

impl BucketCounts {
    #[cfg(test)]
    pub fn get(&self, bucket: Bucket) -> usize {
        match bucket {
            Bucket::NeedsYou => self.needs_you,
            Bucket::Working => self.working,
            Bucket::Idle => self.idle,
        }
    }
}

/// The rows in display order (Needs you, Working, Idle; newest move first
/// within each), and the count per bucket.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalList {
    pub rows: Vec<TerminalRow>,
    pub counts: BucketCounts,
}

impl TerminalList {
    /// The Terminal Cmd+P goes to: the first Needs-you row in list order that
    /// is not the focused Terminal (the palette leaves that one out too, so
    /// the shortcut and its palette row always agree).
    pub fn first_needing_you(&self) -> Option<TerminalId> {
        self.rows.iter().find(|r| r.bucket == Bucket::NeedsYou && !r.current).map(|r| r.id)
    }
}

/// The bucket the rules give a snapshot at this instant, before any
/// hysteresis.
#[cfg(test)]
fn bucket_for(snap: &TerminalSnapshot) -> Bucket {
    rule(snap).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::BlockKind;

    fn snap() -> TerminalSnapshot {
        TerminalSnapshot {
            id: TerminalId(1),
            tab_id: TabId::new(),
            tab_title: "Tab".into(),
            name: "zsh".into(),
            current: false,
            need: None,
            busy: false,
            fg_pgid: Some(100),
            report: None,
            cpu_active: false,
            cpu_active_at: None,
            program_title: String::new(),
            branch_issue: None,
            program_name: "zsh".into(),
            kind: ProgramKind::Generic,
        }
    }

    fn report(state: ProgramState, pgid: i32) -> Option<ReportedState> {
        Some(ReportedState { state, pgid })
    }

    #[test]
    fn bucket_rules() {
        let blocked = Some(Need::Blocked(BlockKind::Permission));
        let cases: Vec<(&str, TerminalSnapshot, Bucket)> = vec![
            ("blocked needs you", TerminalSnapshot { need: blocked, ..snap() }, Bucket::NeedsYou),
            ("error needs you", TerminalSnapshot { need: Some(Need::Error), ..snap() }, Bucket::NeedsYou),
            ("done needs you", TerminalSnapshot { need: Some(Need::Done), ..snap() }, Bucket::NeedsYou),
            ("notified needs you", TerminalSnapshot { need: Some(Need::Notified), ..snap() }, Bucket::NeedsYou),
            ("a bell does not count", TerminalSnapshot { need: Some(Need::Bell), ..snap() }, Bucket::Idle),
            ("a need wins over a working report", TerminalSnapshot { need: Some(Need::Done), report: report(ProgramState::Working, 100), ..snap() }, Bucket::NeedsYou),
            ("a need wins over cpu", TerminalSnapshot { need: Some(Need::Done), busy: true, cpu_active: true, ..snap() }, Bucket::NeedsYou),
            ("a bell does not hide working", TerminalSnapshot { need: Some(Need::Bell), busy: true, cpu_active: true, ..snap() }, Bucket::Working),
            ("working report on the foreground pgid", TerminalSnapshot { report: report(ProgramState::Working, 100), ..snap() }, Bucket::Working),
            ("working report wins over quiet cpu", TerminalSnapshot { busy: true, report: report(ProgramState::Working, 100), ..snap() }, Bucket::Working),
            ("idle report beats cpu", TerminalSnapshot { busy: true, cpu_active: true, report: report(ProgramState::Idle, 100), ..snap() }, Bucket::Idle),
            ("any other report state is not working", TerminalSnapshot { busy: true, cpu_active: true, report: report(ProgramState::Done, 100), ..snap() }, Bucket::Idle),
            ("stale report pgid is ignored (idle)", TerminalSnapshot { report: report(ProgramState::Working, 99), ..snap() }, Bucket::Idle),
            ("stale report pgid falls back to cpu", TerminalSnapshot { busy: true, cpu_active: true, report: report(ProgramState::Idle, 99), ..snap() }, Bucket::Working),
            ("unknown foreground pgid ignores the report", TerminalSnapshot { fg_pgid: None, report: report(ProgramState::Working, 100), ..snap() }, Bucket::Idle),
            ("busy and cpu active", TerminalSnapshot { busy: true, cpu_active: true, ..snap() }, Bucket::Working),
            ("busy and quiet", TerminalSnapshot { busy: true, ..snap() }, Bucket::Idle),
            ("not busy is idle even with cpu", TerminalSnapshot { cpu_active: true, ..snap() }, Bucket::Idle),
            ("plain shell", snap(), Bucket::Idle),
        ];
        for (name, s, want) in cases {
            assert_eq!(bucket_for(&s), want, "{name}");
        }
    }

    /// A fake clock: a fixed base plus seconds.
    struct Clock(Instant);
    impl Clock {
        fn at(&self, secs: u64) -> Instant {
            self.0 + Duration::from_secs(secs)
        }
    }

    fn row_of(list: &TerminalList, id: u64) -> TerminalRow {
        list.rows.iter().find(|r| r.id == TerminalId(id)).cloned().unwrap()
    }

    fn busy(cpu_active: bool) -> TerminalSnapshot {
        TerminalSnapshot { busy: true, cpu_active, ..snap() }
    }

    #[test]
    fn working_on_first_active_sample_and_lingers_ten_seconds() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        let r = state.build(&[busy(false)], clock.at(0));
        assert_eq!(row_of(&r, 1).bucket, Bucket::Idle);
        let r = state.build(&[busy(true)], clock.at(2));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Working, clock.at(2)));
        let r = state.build(&[busy(false)], clock.at(11));
        assert_eq!(row_of(&r, 1).bucket, Bucket::Working, "9 s quiet");
        let r = state.build(&[busy(false)], clock.at(12));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Idle, clock.at(12)), "10 s quiet");
    }

    #[test]
    fn the_linger_counts_from_the_last_active_sample_not_the_rebuild() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        // One active sample at t=2, then rebuilds (mouse moves) that still
        // carry it: they must not push the window out.
        let sampled = TerminalSnapshot { cpu_active_at: Some(clock.at(2)), ..busy(true) };
        for t in [2, 3, 5, 7, 9] {
            state.build(&[sampled.clone()], clock.at(t));
        }
        let r = state.build(&[busy(false)], clock.at(11));
        assert_eq!(row_of(&r, 1).bucket, Bucket::Working, "9 s since the sample");
        let r = state.build(&[busy(false)], clock.at(12));
        assert_eq!(row_of(&r, 1).bucket, Bucket::Idle, "10 s since the sample");
    }

    #[test]
    fn flicker_inside_the_window_keeps_the_clock() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        state.build(&[busy(true)], clock.at(0));
        state.build(&[busy(false)], clock.at(4));
        let r = state.build(&[busy(true)], clock.at(6));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Working, clock.at(0)));
        // The window restarts from the latest active sample.
        let r = state.build(&[busy(false)], clock.at(15));
        assert_eq!(row_of(&r, 1).bucket, Bucket::Working);
        let r = state.build(&[busy(false)], clock.at(16));
        assert_eq!(row_of(&r, 1).bucket, Bucket::Idle);
    }

    #[test]
    fn first_snapshot_starts_the_clock() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        let r = state.build(&[busy(true)], clock.at(30));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Working, clock.at(30)));
        let r = state.build(&[busy(true)], clock.at(60));
        assert_eq!(row_of(&r, 1).entered, clock.at(30), "staying put keeps the clock");
    }

    #[test]
    fn a_report_applies_immediately_both_ways() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        state.build(&[snap()], clock.at(0));
        let working = TerminalSnapshot { report: report(ProgramState::Working, 100), ..snap() };
        let r = state.build(&[working.clone()], clock.at(1));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Working, clock.at(1)));
        // The CPU is still active, but the program says it is idle: no linger.
        let idle = TerminalSnapshot {
            busy: true,
            cpu_active: true,
            report: report(ProgramState::Idle, 100),
            ..snap()
        };
        let r = state.build(&[idle], clock.at(2));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Idle, clock.at(2)));
    }

    #[test]
    fn a_report_that_drops_does_not_linger_without_cpu() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        let working = TerminalSnapshot { report: report(ProgramState::Working, 100), ..snap() };
        state.build(&[working], clock.at(0));
        // The program left the foreground: its report is stale, CPU quiet.
        let gone = TerminalSnapshot { fg_pgid: Some(200), report: report(ProgramState::Working, 100), ..snap() };
        let r = state.build(&[gone], clock.at(1));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Idle, clock.at(1)));
    }

    #[test]
    fn needs_you_moves_are_immediate() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        state.build(&[busy(true)], clock.at(0));
        let need = TerminalSnapshot { need: Some(Need::Done), ..busy(true) };
        let r = state.build(&[need], clock.at(1));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::NeedsYou, clock.at(1)));
        // Cleared with no CPU: straight to Idle, not back to lingering Working.
        let r = state.build(&[busy(false)], clock.at(2));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Idle, clock.at(2)));
        // Cleared while CPU is active: Working at once.
        let need = TerminalSnapshot { need: Some(Need::Error), ..busy(true) };
        state.build(&[need], clock.at(3));
        let r = state.build(&[busy(true)], clock.at(4));
        assert_eq!((row_of(&r, 1).bucket, row_of(&r, 1).entered), (Bucket::Working, clock.at(4)));
    }

    #[test]
    fn a_stopped_terminal_is_forgotten() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        state.build(&[busy(true)], clock.at(0));
        state.build(&[], clock.at(1));
        let r = state.build(&[busy(true)], clock.at(5));
        assert_eq!(row_of(&r, 1).entered, clock.at(5));
    }

    fn ids(list: &TerminalList) -> Vec<u64> {
        list.rows.iter().map(|r| r.id.0).collect()
    }

    fn with(id: u64, s: TerminalSnapshot) -> TerminalSnapshot {
        TerminalSnapshot { id: TerminalId(id), ..s }
    }

    #[test]
    fn rows_keep_the_snapshot_order_whatever_their_bucket() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        let need = |id| with(id, TerminalSnapshot { need: Some(Need::Done), ..snap() });
        let work = |id| with(id, busy(true));
        let idle = |id| with(id, snap());
        // Seen at distinct times, each in its bucket from the start.
        state.build(&[idle(1)], clock.at(0));
        state.build(&[idle(1), work(2)], clock.at(1));
        state.build(&[idle(1), work(2), need(3)], clock.at(2));
        state.build(&[idle(1), work(2), need(3), idle(4)], clock.at(3));
        state.build(&[idle(1), work(2), need(3), idle(4), work(5)], clock.at(4));
        let list = state.build(&[idle(1), work(2), need(3), idle(4), work(5), need(6)], clock.at(5));
        assert_eq!(ids(&list), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(list.counts, BucketCounts { needs_you: 2, working: 2, idle: 2 });
    }

    #[test]
    fn a_move_to_another_bucket_does_not_reorder_rows() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        state.build(&[busy_id(1, false), busy_id(2, false)], clock.at(0));
        let need = with(2, TerminalSnapshot { need: Some(Need::Done), ..snap() });
        let list = state.build(&[busy_id(1, true), need], clock.at(5));
        assert_eq!(ids(&list), vec![1, 2]);
        assert_eq!(list.rows[1].bucket, Bucket::NeedsYou);
    }

    fn busy_id(id: u64, active: bool) -> TerminalSnapshot {
        with(id, busy(active))
    }

    fn only_row(s: TerminalSnapshot) -> TerminalRow {
        let mut state = TerminalListState::default();
        state.build(&[s], Instant::now()).rows.remove(0)
    }

    #[test]
    fn middle_text_falls_back_title_then_issue_then_program() {
        let issue = Some("JRST-624".to_string());
        let cases = [
            ("title wins", "Fixing tests", issue.clone(), "Fixing tests"),
            ("title is trimmed", "  Fixing  ", None, "Fixing"),
            ("empty title falls to the issue", "", issue.clone(), "JRST-624"),
            ("blank title falls to the issue", "   ", issue.clone(), "JRST-624"),
            ("no issue falls to the program", "", None, "zsh"),
            ("empty issue falls to the program", "", Some(String::new()), "zsh"),
        ];
        for (name, title, branch_issue, want) in cases {
            let row = only_row(TerminalSnapshot { program_title: title.into(), branch_issue, ..snap() });
            assert_eq!(row.middle, want, "{name}");
        }
    }

    #[test]
    fn dot_follows_the_bucket_and_error_is_red() {
        let cases = [
            ("blocked", TerminalSnapshot { need: Some(Need::Blocked(BlockKind::Question)), ..snap() }, Dot::NeedsYou),
            ("error", TerminalSnapshot { need: Some(Need::Error), ..snap() }, Dot::NeedsYouError),
            ("done", TerminalSnapshot { need: Some(Need::Done), ..snap() }, Dot::NeedsYou),
            ("notified", TerminalSnapshot { need: Some(Need::Notified), ..snap() }, Dot::NeedsYou),
            ("working", busy(true), Dot::Working),
            ("idle", snap(), Dot::Idle),
            ("bell is idle", TerminalSnapshot { need: Some(Need::Bell), ..snap() }, Dot::Idle),
        ];
        for (name, s, want) in cases {
            assert_eq!(only_row(s).dot, want, "{name}");
        }
    }

    #[test]
    fn identity_kind_and_current_pass_through() {
        let s = TerminalSnapshot {
            id: TerminalId(9),
            name: "agent".into(),
            tab_title: "JRST-624".into(),
            current: true,
            kind: ProgramKind::Claude,
            ..snap()
        };
        let tab = s.tab_id;
        let row = only_row(s);
        assert_eq!(
            (row.id, row.tab_id, row.name.as_str(), row.tab_title.as_str(), row.current, row.kind),
            (TerminalId(9), tab, "agent", "JRST-624", true, ProgramKind::Claude)
        );
        let row = only_row(snap());
        assert_eq!((row.current, row.kind), (false, ProgramKind::Generic));
    }

    #[test]
    fn cmd_p_skips_the_focused_terminal_even_when_it_needs_you() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        let need = |id, current| with(id, TerminalSnapshot { need: Some(Need::Done), current, ..snap() });
        // Only the focused Terminal needs you: nothing to go to.
        let list = state.build(&[need(1, true), with(2, snap())], clock.at(0));
        assert_eq!(list.counts.needs_you, 1);
        assert_eq!(list.first_needing_you(), None);
        // Another one needs you too; rows stay in snapshot order.
        let list = state.build(&[need(1, true), with(2, snap()), need(3, false)], clock.at(1));
        assert_eq!(ids(&list), vec![1, 2, 3]);
        assert_eq!(list.first_needing_you(), Some(TerminalId(3)));
        let list = state.build(&[need(1, true), need(3, false)], clock.at(2));
        assert_eq!(list.first_needing_you(), Some(TerminalId(3)));
    }

    #[test]
    fn ties_keep_the_snapshot_order_and_empty_buckets_count_zero() {
        let clock = Clock(Instant::now());
        let mut state = TerminalListState::default();
        let list = state.build(&[with(7, snap()), with(3, snap()), with(5, snap())], clock.at(0));
        assert_eq!(ids(&list), vec![7, 3, 5]);
        assert_eq!(list.counts, BucketCounts { needs_you: 0, working: 0, idle: 3 });
        assert_eq!(list.counts.get(Bucket::Idle), 3);
        let empty = state.build(&[], clock.at(1));
        assert!(empty.rows.is_empty());
        assert_eq!(empty.counts, BucketCounts::default());
    }
}
