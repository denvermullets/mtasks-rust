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
// The sidebar, palette and Cmd+P tickets build on this API.
#![allow(dead_code)]

use crate::tabs::TabId;
use crate::terminal::{Need, ProgramState, TerminalId};

/// Which group a Terminal sits in. Declared in display order.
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
pub struct ProgramReport {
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
    pub report: Option<ProgramReport>,
    /// The latest CPU sample over the foreground group: used enough CPU.
    pub cpu_active: bool,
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

/// The bucket the rules give a snapshot at this instant, before any
/// hysteresis.
pub fn bucket_for(snap: &TerminalSnapshot) -> Bucket {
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
        }
    }

    fn report(state: ProgramState, pgid: i32) -> Option<ProgramReport> {
        Some(ProgramReport { state, pgid })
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
}
