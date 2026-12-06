//! Gauge figures of a session on screen (Context, Cache hit, estimated cost),
//! kept up to date from the usage records of its main transcript only.
//! Subagent usage never reaches these figures.

use crate::claude::figures::cache::{cache_events, CacheEvent, CacheFigures};
use crate::claude::figures::context::{context_window, figures_for, ContextFigures};
use crate::claude::figures::estimate::{
    compaction_events, context_estimate, CompactionEvent, ContextEstimate, PrefixChars,
};
use std::collections::BTreeMap;

use crate::claude::price::cost::{message_cost, message_cost_parts, CostTotal, UsageRecord as CostRecord};
use crate::claude::transcript::reader::{Fed, UsageRecord};
use crate::claude::transcript::SessionMeta;

/// What decides a model's context window besides its name: the size the
/// status line reported, and the `model` string from Claude Code's settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContextHints {
    pub window_size: Option<u64>,
    pub settings_model: Option<std::sync::Arc<str>>,
}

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
    /// Estimated cost per model, by model id.
    pub by_model: Vec<ModelCost>,
}

/// One model's share of the session's estimated cost (USD at API rates).
/// A model with no price row has `priced == false`: its turns count in
/// `turns` but add nothing, and the view says "cost unavailable".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelCost {
    pub model: String,
    pub turns: u64,
    pub priced: bool,
    pub input: f64,
    pub output: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
    pub web_search: f64,
}

impl ModelCost {
    pub fn total(&self) -> f64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read + self.web_search
    }
}

#[derive(Default)]
pub(super) struct GaugeState {
    /// Counts sidechain records (a Subagent's file) instead of the main thread's.
    sidechain: bool,
    cache: CacheFigures,
    cost: CostTotal,
    /// Model and context total of the last main-thread response.
    last: Option<(String, u64)>,
    /// Deduped main-thread responses in file order (the estimate and the
    /// cache events read them; a few hundred bytes each).
    main: Vec<UsageRecord>,
    chars: PrefixChars,
    models: BTreeMap<String, ModelCost>,
    meta: SessionMeta,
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
        self.chars.observe(&fed.lines);
        self.meta.apply(&fed.lines);
        for u in fed.usage.iter().filter(|u| u.sidechain == self.sidechain) {
            any = true;
            self.cache.add(u);
            let record = CostRecord::from(u);
            self.cost.add(message_cost(&record));
            let m = self.models.entry(u.model.clone()).or_insert_with(|| ModelCost {
                model: u.model.clone(),
                priced: true,
                ..Default::default()
            });
            m.turns += 1;
            match message_cost_parts(&record) {
                Some(p) => {
                    m.input += p.input;
                    m.output += p.output;
                    m.cache_write_5m += p.cache_write_5m;
                    m.cache_write_1h += p.cache_write_1h;
                    m.cache_read += p.cache_read;
                    m.web_search += p.web_search;
                }
                None => m.priced = false,
            }
            self.last = Some((u.model.clone(), u.context_total()));
            self.main.push(u.clone());
        }
        any
    }

    /// The figures if they differ from what was last reported.
    pub fn changed(&mut self, session_id: &str, hints: &ContextHints) -> Option<Gauges> {
        let (model, used) = self.last.as_ref()?;
        let compactions = compaction_events(&self.meta);
        let gauges = Gauges {
            session_id: session_id.to_string(),
            context: Some(figures_for(*used, context_window(model, hints.window_size, hints.settings_model.as_deref()))),
            cache: self.cache,
            cost_usd: (self.cost.unpriced_turns == 0).then_some(self.cost.usd),
            cost_estimate: self.cost.estimate,
            unpriced_turns: self.cost.unpriced_turns,
            detail: GaugeDetail {
                estimate: context_estimate(&self.main, &self.chars),
                cache_events: cache_events(&self.main, &compactions),
                compactions,
                by_model: self.models.values().cloned().collect(),
            },
        };
        if self.emitted.as_ref() == Some(&gauges) {
            return None;
        }
        self.emitted = Some(gauges.clone());
        Some(gauges)
    }
}
