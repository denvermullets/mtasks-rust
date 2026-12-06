//! Gauge figures of a session on screen (Context, Cache hit, estimated cost),
//! kept up to date from the usage records of its main transcript only.
//! Subagent usage never reaches these figures.

use crate::claude::figures::cache::{cache_events, CacheEvent, CacheFigures};
use crate::claude::figures::context::{context_window, figures_for, ContextFigures};
use crate::claude::figures::estimate::{
    compaction_events, context_estimate, CompactionEvent, ContextEstimate, PrefixChars,
};
use crate::claude::price::cost::{message_cost, CostTotal, UsageRecord as CostRecord};
use crate::claude::transcript::reader::{Fed, UsageRecord};
use crate::claude::transcript::SessionMeta;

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
    /// What the open gauge details need beyond the strip's figures.
    pub detail: GaugeDetail,
}

/// Figures only the gauge details show. Sent with the gauges (and only when
/// something changed), so the view never reads a transcript itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GaugeDetail {
    /// Estimated Context categories; `None` until the main thread responded.
    pub estimate: Option<ContextEstimate>,
    /// Compactions in file order.
    pub compactions: Vec<CompactionEvent>,
    /// Cache misses (rewrite after idle, drop after compaction).
    pub cache_events: Vec<CacheEvent>,
}

#[derive(Default)]
pub(super) struct GaugeState {
    cache: CacheFigures,
    cost: CostTotal,
    /// Model and context total of the last main-thread response.
    last: Option<(String, u64)>,
    /// Deduped main-thread responses in file order (the estimate and the
    /// cache events read them; a few hundred bytes each).
    main: Vec<UsageRecord>,
    chars: PrefixChars,
    meta: SessionMeta,
    emitted: Option<Gauges>,
}

impl GaugeState {
    /// Folds in the main transcript's new usage records. True if any counted.
    pub fn ingest(&mut self, fed: &Fed) -> bool {
        let mut any = false;
        self.chars.observe(&fed.lines);
        self.meta.apply(&fed.lines);
        for u in fed.usage.iter().filter(|u| !u.sidechain) {
            any = true;
            self.cache.add(u);
            self.cost.add(message_cost(&CostRecord::from(u)));
            self.last = Some((u.model.clone(), u.context_total()));
            self.main.push(u.clone());
        }
        any
    }

    /// The figures if they differ from what was last reported.
    pub fn changed(&mut self, session_id: &str, window_size: Option<u64>) -> Option<Gauges> {
        let (model, used) = self.last.as_ref()?;
        let compactions = compaction_events(&self.meta);
        let gauges = Gauges {
            session_id: session_id.to_string(),
            context: Some(figures_for(*used, context_window(model, window_size, None))),
            cache: self.cache,
            cost_usd: (self.cost.unpriced_turns == 0).then_some(self.cost.usd),
            cost_estimate: self.cost.estimate,
            unpriced_turns: self.cost.unpriced_turns,
            detail: GaugeDetail {
                estimate: context_estimate(&self.main, &self.chars),
                cache_events: cache_events(&self.main, &compactions),
                compactions,
            },
        };
        if self.emitted.as_ref() == Some(&gauges) {
            return None;
        }
        self.emitted = Some(gauges.clone());
        Some(gauges)
    }
}
