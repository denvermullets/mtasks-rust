//! Gauge figures of a session on screen (Context, Cache hit, estimated cost),
//! kept up to date from the usage records of its main transcript only.
//! Subagent usage never reaches these figures.

use crate::claude::figures::cache::CacheFigures;
use crate::claude::figures::context::{context_window, figures_for, ContextFigures};
use crate::claude::price::cost::{message_cost, CostTotal, UsageRecord as CostRecord};
use crate::claude::transcript::reader::Fed;

/// The figures the Claude pane's gauge strip shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Gauges {
    pub session_id: String,
    /// `None` until the main thread has had a response.
    pub context: Option<ContextFigures>,
    /// Totals by token type (`hit_percent()` is the Cache gauge).
    pub cache: CacheFigures,
    /// Estimated cost at API rates over deduped main-thread messages; `None`
    /// ("cost unavailable") when any message's model has no price.
    pub cost_usd: Option<f64>,
    /// Some contributing cost was an estimate (no TTL split, alias match).
    pub cost_estimate: bool,
    /// Messages whose model has no price.
    pub unpriced_turns: u64,
}

#[derive(Default)]
pub(super) struct GaugeState {
    /// Counts sidechain records (a Subagent's file) instead of the main thread's.
    sidechain: bool,
    cache: CacheFigures,
    cost: CostTotal,
    /// Model and context total of the last main-thread response.
    last: Option<(String, u64)>,
    emitted: Option<Gauges>,
}

impl GaugeState {
    /// For a Subagent's own file: its figures, never the session's.
    pub fn for_subagent() -> Self {
        GaugeState { sidechain: true, ..Self::default() }
    }

    /// Folds in the main transcript's new usage records. True if any counted.
    pub fn ingest(&mut self, fed: &Fed) -> bool {
        let mut any = false;
        for u in fed.usage.iter().filter(|u| u.sidechain == self.sidechain) {
            any = true;
            self.cache.add(u);
            self.cost.add(message_cost(&CostRecord::from(u)));
            self.last = Some((u.model.clone(), u.context_total()));
        }
        any
    }

    /// The figures if they differ from what was last reported.
    pub fn changed(&mut self, session_id: &str, window_size: Option<u64>) -> Option<Gauges> {
        let (model, used) = self.last.as_ref()?;
        let gauges = Gauges {
            session_id: session_id.to_string(),
            context: Some(figures_for(*used, context_window(model, window_size, None))),
            cache: self.cache,
            cost_usd: (self.cost.unpriced_turns == 0).then_some(self.cost.usd),
            cost_estimate: self.cost.estimate,
            unpriced_turns: self.cost.unpriced_turns,
        };
        if self.emitted.as_ref() == Some(&gauges) {
            return None;
        }
        self.emitted = Some(gauges.clone());
        Some(gauges)
    }
}
