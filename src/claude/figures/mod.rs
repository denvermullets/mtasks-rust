//! Context and Cache figures (pure). See `crate::claude` module docs.
//!
//! - `context`: Used / Autocompact buffer / Free from the last main-thread usage.
//! - `cache`: hit %, per-type totals with estimated cost, cache-miss events.
//! - `estimate`: the "~" category split of the fixed prefix, and compaction events.

pub mod cache;
pub mod context;
pub mod estimate;

pub use cache::{cache_events, cache_figures, CacheEvent, CacheEventKind, CacheFigures, TypeTotal};
pub use context::{context_figures, context_window, ContextFigures, ContextWindow};
pub use estimate::{
    compaction_events, context_estimate, Category, CompactionEvent, ContextEstimate, EstimatedCategory, PrefixChars,
};
