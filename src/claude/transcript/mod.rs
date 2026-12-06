//! Transcript parser: tolerant reading of Claude Code's JSONL transcripts.
//! See `crate::claude` module docs.
//!
//! - `reader`: complete-line reading, tolerant parsing, usage deduped by `message.id`.
//! - `meta`: session metadata: title, first prompt, version, branch, compactions.
//! - `subagent`: Subagents and per-agent totals, kept out of the parent's.
//! - `rows`: compact display rows: turns, steps, Subagent rows.

pub mod meta;
pub mod reader;
pub mod rows;
pub mod subagent;

pub use meta::{Compaction, SessionMeta};
pub use reader::{Fed, TranscriptReader, UsageRecord};
pub use subagent::{SessionTally, Subagent, SubagentMeta, Totals};
