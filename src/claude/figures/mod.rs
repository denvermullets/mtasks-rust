//! Context and Cache figures (pure). See `crate::claude` module docs.
//!
//! - `context`: Used / Autocompact buffer / Free from the last main-thread usage.

pub mod context;

pub use context::{context_figures, context_window, ContextFigures, ContextWindow};
