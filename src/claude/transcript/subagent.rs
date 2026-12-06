//! Subagents: their lines (`isSidechain` + `agentId`), their `meta.json` sidecar and their
//! own token totals. Subagent usage is never folded into the parent session's totals.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::reader::{str_at, timestamp_of, Fed, UsageRecord};

/// Token totals over deduped usage records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub web_search_requests: u64,
    /// Deduped API responses counted.
    pub requests: u64,
    /// Some record had no 5m/1h split, so cache-write cost is an estimate.
    pub cache_write_estimated: bool,
}

impl Totals {
    pub fn add(&mut self, u: &UsageRecord) {
        self.input += u.input;
        self.output += u.output;
        self.cache_write_5m += u.cache_write_5m;
        self.cache_write_1h += u.cache_write_1h;
        self.cache_read += u.cache_read;
        self.web_search_requests += u.web_search_requests;
        self.requests += 1;
        self.cache_write_estimated |= u.cache_write_estimated;
    }

    pub fn total_tokens(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }
}

/// `agent-<id>.meta.json`. Every field may be missing; `Default` is "all empty".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubagentMeta {
    pub agent_type: Option<String>,
    pub description: Option<String>,
    pub model: Option<String>,
    /// Id of the parent's `Agent` tool_use that started this Subagent.
    pub tool_use_id: Option<String>,
    pub finished: bool,
}

/// Tolerant: malformed JSON yields an empty meta.
pub fn parse_meta(json: &str) -> SubagentMeta {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return SubagentMeta::default() };
    SubagentMeta {
        agent_type: str_at(&v, "agentType"),
        description: str_at(&v, "description"),
        model: str_at(&v, "model"),
        tool_use_id: str_at(&v, "toolUseId"),
        finished: v.get("finished").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// `…/agent-<id>.jsonl` -> `…/agent-<id>.meta.json`.
pub fn meta_path_for(jsonl: &Path) -> PathBuf {
    jsonl.with_extension("meta.json")
}

/// `…/agent-<id>.jsonl` -> `<id>`.
pub fn agent_id_from_path(jsonl: &Path) -> Option<String> {
    let stem = jsonl.file_stem()?.to_str()?;
    Some(crate::claude::transcript_path::agent_id_from_stem(stem).to_owned())
}

/// Read a sidecar from disk; a missing or unreadable file is an empty meta.
pub fn read_meta_file(path: &Path) -> SubagentMeta {
    std::fs::read_to_string(path).map(|s| parse_meta(&s)).unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Subagent {
    pub agent_id: String,
    pub meta: SubagentMeta,
    /// Model seen in its own usage records (used when `meta.model` is empty).
    pub observed_model: Option<String>,
    pub totals: Totals,
    /// First and last record timestamps in file order.
    pub started: Option<DateTime<Utc>>,
    pub ended: Option<DateTime<Utc>>,
}

impl Subagent {
    pub fn model(&self) -> Option<&str> {
        self.meta.model.as_deref().or(self.observed_model.as_deref())
    }

    pub fn duration_ms(&self) -> Option<u64> {
        let ms = (self.ended? - self.started?).num_milliseconds();
        Some(ms.max(0) as u64)
    }
}

/// A session's totals split into the main thread and each Subagent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionTally {
    /// Main-thread usage only.
    pub main: Totals,
    pub subagents: BTreeMap<String, Subagent>,
}

impl SessionTally {
    fn agent(&mut self, id: &str) -> &mut Subagent {
        self.subagents
            .entry(id.to_owned())
            .or_insert_with(|| Subagent { agent_id: id.to_owned(), ..Subagent::default() })
    }

    pub fn set_meta(&mut self, agent_id: &str, meta: SubagentMeta) {
        self.agent(agent_id).meta = meta;
    }

    /// Fold in one `feed` of the main file or of any Subagent file. Lines and usage route by
    /// `agentId`; sidechain lines without an `agentId` count nowhere.
    pub fn ingest(&mut self, fed: &Fed) {
        for line in &fed.lines {
            if let Some(id) = sidechain_agent(line) {
                let a = self.agent(&id);
                if let Some(ts) = timestamp_of(line) {
                    a.started.get_or_insert(ts);
                    a.ended = Some(ts);
                }
            }
        }
        for u in &fed.usage {
            match (u.sidechain, u.agent_id.as_deref()) {
                (false, _) => self.main.add(u),
                (true, Some(id)) => {
                    let a = self.agent(id);
                    a.totals.add(u);
                    if a.observed_model.is_none() && !u.model.is_empty() {
                        a.observed_model = Some(u.model.clone());
                    }
                }
                (true, None) => {}
            }
        }
    }
}

/// The Subagent a line belongs to: `isSidechain` + `agentId`.
pub fn sidechain_agent(line: &Value) -> Option<String> {
    if line.get("isSidechain").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    str_at(line, "agentId")
}

#[cfg(test)]
mod tests {
    use super::super::reader::fixtures::assistant;
    use super::super::reader::TranscriptReader;
    use super::*;

    fn sidechain(id: &str, agent: &str, ts: &str, input: u64) -> String {
        let l = assistant(id, ts, input, 1, 0, 0);
        l.replacen(r#"{"type":"assistant","#, &format!(r#"{{"isSidechain":true,"agentId":"{agent}","type":"assistant","#), 1)
    }

    #[test]
    fn subagent_lines_keep_their_own_totals_out_of_the_parent() {
        let main = format!("{}\n", assistant("p1", "2026-12-01T10:00:00Z", 10, 1, 0, 0));
        let sub_a = format!(
            "{}\n{}\n",
            sidechain("a1", "A", "2026-12-01T10:01:00Z", 100),
            sidechain("a2", "A", "2026-12-01T10:03:00Z", 200)
        );
        let sub_b = format!("{}\n", sidechain("b1", "B", "2026-12-01T10:02:00Z", 7));

        let mut tally = SessionTally::default();
        tally.set_meta(
            "A",
            parse_meta(r#"{"agentType":"general-purpose","description":"find things","model":"claude-sonnet-5-5","toolUseId":"toolu_1","finished":true}"#),
        );
        for bytes in [main, sub_a, sub_b] {
            tally.ingest(&TranscriptReader::new().feed(bytes.as_bytes()));
        }

        assert_eq!(tally.main.input, 10);
        assert_eq!(tally.main.requests, 1);
        let a = &tally.subagents["A"];
        assert_eq!(a.totals.input, 300);
        assert_eq!(a.totals.requests, 2);
        assert_eq!(a.meta.agent_type.as_deref(), Some("general-purpose"));
        assert_eq!(a.meta.description.as_deref(), Some("find things"));
        assert_eq!(a.model(), Some("claude-sonnet-5-5"));
        assert_eq!(a.meta.tool_use_id.as_deref(), Some("toolu_1"));
        assert!(a.meta.finished);
        assert_eq!(a.duration_ms(), Some(120_000));
        // No sidecar: still a Subagent, with the model it was seen using.
        let b = &tally.subagents["B"];
        assert_eq!(b.totals.input, 7);
        assert_eq!(b.meta, SubagentMeta::default());
        assert_eq!(b.model(), Some("claude-opus-5-5"));
    }

    #[test]
    fn malformed_or_missing_meta_is_empty() {
        assert_eq!(parse_meta("{not json"), SubagentMeta::default());
        assert_eq!(parse_meta("[]"), SubagentMeta::default());
        assert_eq!(parse_meta(r#"{"agentType":7,"finished":"yes"}"#), SubagentMeta::default());
        assert_eq!(read_meta_file(Path::new("/nonexistent/agent-x.meta.json")), SubagentMeta::default());
    }

    #[test]
    fn meta_file_round_trip_from_a_temp_dir() {
        let dir = std::env::temp_dir().join(format!("jait-sub-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let jsonl = dir.join("agent-abc123.jsonl");
        std::fs::write(meta_path_for(&jsonl), r#"{"agentType":"Explore","finished":false}"#).unwrap();
        assert_eq!(agent_id_from_path(&jsonl).as_deref(), Some("abc123"));
        let m = read_meta_file(&meta_path_for(&jsonl));
        assert_eq!(m.agent_type.as_deref(), Some("Explore"));
        assert!(!m.finished);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sidechain_without_agent_id_counts_nowhere() {
        let l = assistant("x", "2026-12-01T10:00:00Z", 5, 1, 0, 0)
            .replacen(r#"{"type":"assistant","#, r#"{"isSidechain":true,"type":"assistant","#, 1);
        let mut tally = SessionTally::default();
        tally.ingest(&TranscriptReader::new().feed(format!("{l}\n").as_bytes()));
        assert_eq!(tally.main, Totals::default());
        assert!(tally.subagents.is_empty());
    }
}
