//! What the activity tick learns about each Terminal's foreground program: its
//! name and kind (cached per pgid, so cheap even for a shell at its prompt)
//! and, for a Busy Terminal only, whether its CPU is in use. No Iced. Memory
//! only, never synced. Fed by `ActivityProbe::sample`, read by the
//! Terminals section's snapshot code.
use std::collections::HashMap;
use std::time::Instant;

use super::program::{ProgramKind, ProgramKinds, ProgramNames};
use super::sampler::CpuSampler;
use super::engine::Foreground;
use super::TerminalId;

/// The latest reading of one Terminal's foreground program.
#[derive(Debug, Clone)]
pub struct Activity {
    /// The latest CPU sample was active (Busy Terminals only).
    pub cpu_active: bool,
    /// When that sample was taken, if it was active.
    pub cpu_active_at: Option<Instant>,
    /// The program's name; a shell at a prompt gives the shell's name.
    pub name: Option<String>,
    pub kind: ProgramKind,
}

/// The sampler, name and kind adapters, with the latest reading per Terminal.
#[derive(Debug, Default)]
pub struct ActivityProbe {
    sampler: CpuSampler,
    names: ProgramNames,
    kinds: ProgramKinds,
    latest: HashMap<TerminalId, Activity>,
}

impl ActivityProbe {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: TerminalId) -> Option<&Activity> {
        self.latest.get(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.latest.is_empty()
    }

    /// One tick, given each Open Terminal's foreground read: read the program name and kind of every Open Terminal that
    /// has a foreground group, and sample the CPU of the Busy ones only.
    /// Terminals that are gone, and groups that are gone, are forgotten.
    pub fn sample(&mut self, foregrounds: impl IntoIterator<Item = (TerminalId, Foreground)>, now: Instant) {
        let mut fresh = HashMap::new();
        let mut live = Vec::new();
        let mut busy_pgids = Vec::new();
        for (id, fg) in foregrounds {
            let Some(pgid) = fg.pgid else { continue };
            live.push(pgid);
            let app = fg.report.as_ref().map(|p| p.app.as_str()).filter(|a| !a.is_empty());
            let mut cpu_active = false;
            if fg.busy {
                busy_pgids.push(pgid);
                cpu_active = self.sampler.sample(pgid, now).is_some_and(|s| s.is_active());
            }
            let name = self.names.name(pgid);
            let kind = self.kinds.kind(pgid, app);
            fresh.insert(id, Activity { cpu_active, cpu_active_at: cpu_active.then_some(now), name, kind });
        }
        self.sampler.retain(&busy_pgids);
        self.names.retain(&live);
        self.kinds.retain(&live);
        self.latest = fresh;
    }

    /// Drop the readings of every Terminal not in `keep`, at once.
    pub fn retain_terminals(&mut self, keep: impl Fn(TerminalId) -> bool) {
        self.latest.retain(|id, _| keep(*id));
    }

    /// For tests (the app's included) that need a reading without real processes.
    #[doc(hidden)]
    pub fn insert(&mut self, id: TerminalId, activity: Activity) {
        self.latest.insert(id, activity);
    }
}
