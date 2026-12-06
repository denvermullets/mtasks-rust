//! Line reader: only complete lines (up to the last newline), tolerant parsing,
//! usage deduped by `message.id`. Order is file order, never timestamps.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde_json::Value;

/// One deduped API response's usage (one per `message.id`).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRecord {
    pub message_id: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    /// 5m cache write. When the transcript has no `cache_creation` breakdown this holds the
    /// whole write and `cache_write_estimated` is true.
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    /// True when the 5m / 1h split was missing and the whole write was counted as 5m.
    pub cache_write_estimated: bool,
    pub cache_read: u64,
    pub speed: Option<String>,
    pub inference_geo: Option<String>,
    pub web_search_requests: u64,
    pub sidechain: bool,
    /// Subagent id for lines written by a Subagent.
    pub agent_id: Option<String>,
    pub timestamp: Option<DateTime<Utc>>,
}

impl UsageRecord {
    /// Prompt tokens as the context window sees them: input + cache write + cache read.
    pub fn context_total(&self) -> u64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }
}

/// What one `feed` call produced.
#[derive(Debug, Default)]
pub struct Fed {
    /// Bytes consumed from the input: the offset just past the last complete line.
    pub consumed: usize,
    /// Every parsed JSON line, in file order (malformed lines are dropped).
    pub lines: Vec<Value>,
    /// Usage records first seen in this call, in file order.
    pub usage: Vec<UsageRecord>,
}

/// Stateful reader for one transcript file. Keeps the seen `message.id`s so that a response
/// written as several lines (one per content block) yields a single usage record, also
/// across `feed` calls.
#[derive(Debug, Default)]
pub struct TranscriptReader {
    seen: HashSet<String>,
}

/// Offset just past the last `\n` in `bytes` (0 when there is none).
pub fn complete_len(bytes: &[u8]) -> usize {
    bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1)
}

impl TranscriptReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the complete lines of `bytes` (a slice starting at a line boundary).
    /// The caller advances its cursor by `consumed` and re-offers the rest later.
    pub fn feed(&mut self, bytes: &[u8]) -> Fed {
        let consumed = complete_len(bytes);
        let mut fed = Fed { consumed, ..Fed::default() };
        for raw in bytes[..consumed].split(|b| *b == b'\n') {
            let Ok(value) = serde_json::from_slice::<Value>(raw) else { continue };
            if !value.is_object() {
                continue;
            }
            if let Some(u) = usage_of(&value) {
                if u.message_id.is_empty() || self.seen.insert(u.message_id.clone()) {
                    fed.usage.push(u);
                }
            }
            fed.lines.push(value);
        }
        fed
    }
}

fn u64_at(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(crate) fn str_at(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

pub fn timestamp_of(line: &Value) -> Option<DateTime<Utc>> {
    let s = line.get("timestamp")?.as_str()?;
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

/// Usage of an `assistant` line, if it has any.
fn usage_of(line: &Value) -> Option<UsageRecord> {
    if line.get("type")?.as_str()? != "assistant" {
        return None;
    }
    let msg = line.get("message")?;
    let usage = msg.get("usage").filter(|u| u.is_object())?;
    let (w5, w1, estimated) = match usage.get("cache_creation").filter(|c| c.is_object()) {
        Some(c) => (u64_at(c, "ephemeral_5m_input_tokens"), u64_at(c, "ephemeral_1h_input_tokens"), false),
        None => (u64_at(usage, "cache_creation_input_tokens"), 0, true),
    };
    Some(UsageRecord {
        message_id: str_at(msg, "id").unwrap_or_default(),
        model: str_at(msg, "model").unwrap_or_default(),
        input: u64_at(usage, "input_tokens"),
        output: u64_at(usage, "output_tokens"),
        cache_write_5m: w5,
        cache_write_1h: w1,
        cache_write_estimated: estimated,
        cache_read: u64_at(usage, "cache_read_input_tokens"),
        speed: str_at(usage, "speed"),
        inference_geo: str_at(usage, "inference_geo"),
        web_search_requests: usage
            .get("server_tool_use")
            .map_or(0, |s| u64_at(s, "web_search_requests")),
        sidechain: line.get("isSidechain").and_then(Value::as_bool).unwrap_or(false),
        agent_id: str_at(line, "agentId"),
        timestamp: timestamp_of(line),
    })
}

/// Shared fixture helpers for transcript tests (in-memory; never the real `~/.claude`).
#[cfg(test)]
pub(crate) mod fixtures {
    /// One assistant line (one content block of response `id`).
    pub fn assistant(id: &str, ts: &str, input: u64, output: u64, write: u64, read: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","message":{{"id":"{id}","model":"claude-opus-5-5","content":[{{"type":"text","text":"x"}}],"usage":{{"input_tokens":{input},"output_tokens":{output},"cache_creation_input_tokens":{write},"cache_read_input_tokens":{read},"cache_creation":{{"ephemeral_5m_input_tokens":{write},"ephemeral_1h_input_tokens":0}}}}}}}}"#
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::assistant;
    use super::*;

    #[test]
    fn partial_last_line_is_not_consumed() {
        let mut text = format!("{}\n", assistant("m1", "2026-12-01T10:00:00Z", 1, 2, 3, 4));
        let complete = text.len();
        text.push_str(r#"{"type":"assistant","mess"#);
        let fed = TranscriptReader::new().feed(text.as_bytes());
        assert_eq!(fed.consumed, complete);
        assert_eq!(fed.usage.len(), 1);
        // Once the rest arrives, feeding from the cursor picks it up.
        let rest = format!("{}\n", assistant("m2", "2026-12-01T10:00:01Z", 1, 2, 3, 4));
        let mut r = TranscriptReader::new();
        r.feed(text[..complete].as_bytes());
        assert_eq!(r.feed(rest.as_bytes()).usage.len(), 1);
    }

    #[test]
    fn no_newline_consumes_nothing() {
        let fed = TranscriptReader::new().feed(b"{\"type\":\"user\"}");
        assert_eq!(fed.consumed, 0);
        assert!(fed.lines.is_empty());
    }

    #[test]
    fn duplicate_content_block_lines_yield_one_usage() {
        let l = assistant("m1", "2026-12-01T10:00:00Z", 2, 310, 20047, 23483);
        let text = format!("{l}\n{l}\n{l}\n{}\n", assistant("m2", "2026-12-01T10:00:05Z", 1, 1, 0, 5));
        let mut r = TranscriptReader::new();
        let fed = r.feed(text.as_bytes());
        assert_eq!(fed.usage.len(), 2);
        assert_eq!(fed.lines.len(), 4);
        assert_eq!(fed.usage[0].cache_read, 23483);
        // Dedupe also holds across feeds.
        assert!(r.feed(format!("{l}\n").as_bytes()).usage.is_empty());
    }

    #[test]
    fn unknown_missing_and_malformed_lines_are_skipped() {
        let text = [
            "not json at all".to_string(),
            r#"{"type":"brand-new-record","x":1}"#.to_string(),
            r#"[1,2,3]"#.to_string(),
            r#"{"type":"assistant"}"#.to_string(),
            r#"{"type":"assistant","message":{"id":"a"}}"#.to_string(),
            r#"{"type":"assistant","message":{"id":"b","usage":{"input_tokens":"nope"}}}"#.to_string(),
            "".to_string(),
            assistant("ok", "2026-12-01T10:00:00Z", 1, 1, 1, 1),
        ]
        .join("\n")
            + "\n";
        let fed = TranscriptReader::new().feed(text.as_bytes());
        let ids: Vec<_> = fed.usage.iter().map(|u| u.message_id.as_str()).collect();
        assert_eq!(ids, ["b", "ok"]);
        assert_eq!(fed.usage[0].input, 0);
    }

    #[test]
    fn non_monotonic_timestamps_keep_file_order() {
        let text = format!(
            "{}\n{}\n{}\n",
            assistant("m1", "2026-12-01T10:00:09Z", 1, 1, 0, 0),
            assistant("m2", "2026-12-01T10:00:01Z", 1, 1, 0, 0),
            assistant("m3", "2026-12-01T10:00:05Z", 1, 1, 0, 0),
        );
        let fed = TranscriptReader::new().feed(text.as_bytes());
        let ids: Vec<_> = fed.usage.iter().map(|u| u.message_id.as_str()).collect();
        assert_eq!(ids, ["m1", "m2", "m3"]);
    }

    #[test]
    fn missing_cache_creation_breakdown_is_5m_and_estimated() {
        let text = r#"{"type":"assistant","message":{"id":"m","model":"claude-opus-5-5","usage":{"input_tokens":1,"output_tokens":2,"cache_creation_input_tokens":500,"cache_read_input_tokens":7,"speed":"fast","inference_geo":"us","server_tool_use":{"web_search_requests":3}}},"isSidechain":true,"agentId":"a1"}"#
            .to_string()
            + "\n";
        let u = TranscriptReader::new().feed(text.as_bytes()).usage.remove(0);
        assert_eq!((u.cache_write_5m, u.cache_write_1h, u.cache_write_estimated), (500, 0, true));
        assert_eq!(u.speed.as_deref(), Some("fast"));
        assert_eq!(u.inference_geo.as_deref(), Some("us"));
        assert_eq!(u.web_search_requests, 3);
        assert!(u.sidechain);
        assert_eq!(u.agent_id.as_deref(), Some("a1"));
        assert_eq!(u.timestamp, None);
    }

    #[test]
    fn split_breakdown_is_exact() {
        let text = r#"{"type":"assistant","timestamp":"2026-12-03T22:55:27.622Z","message":{"id":"m","usage":{"cache_creation_input_tokens":30,"cache_creation":{"ephemeral_5m_input_tokens":10,"ephemeral_1h_input_tokens":20}}}}"#
            .to_string()
            + "\n";
        let u = TranscriptReader::new().feed(text.as_bytes()).usage.remove(0);
        assert_eq!((u.cache_write_5m, u.cache_write_1h, u.cache_write_estimated), (10, 20, false));
        assert!(u.timestamp.is_some());
    }
}
