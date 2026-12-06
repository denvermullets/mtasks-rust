//! The estimated part of the Context detail (pure). Only the total, window and buffer are
//! exact (see `context`); the category split is an estimate and every value here is marked
//! as one (`estimated`), shown with a "~".
//!
//! Fixed prefix = the first main-thread request's usage total (exact, but lumped).
//! Messages = latest total - fixed prefix. The fixed prefix is split by character share of
//! the system / tools / attachment rows seen before the first request.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::claude::transcript::{SessionMeta, UsageRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    System,
    Tools,
    Skills,
    Memory,
    Agents,
    Mcp,
    /// The whole fixed prefix as one lump, when the rows to split it are missing.
    FixedPrefix,
    Messages,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::System => "System",
            Category::Tools => "Tools",
            Category::Skills => "Skills",
            Category::Memory => "Memory",
            Category::Agents => "Agents",
            Category::Mcp => "MCP",
            Category::FixedPrefix => "Fixed prefix",
            Category::Messages => "Messages",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EstimatedCategory {
    pub category: Category,
    pub tokens: u64,
    /// Always true: nothing in the split is exact.
    pub estimated: bool,
}

/// Characters of the rows that make up the fixed prefix, gathered from transcript lines
/// before the first main-thread response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefixChars {
    pub system: u64,
    pub tools: u64,
    pub skills: u64,
    pub memory: u64,
    pub agents: u64,
    pub mcp: u64,
    first_request_seen: bool,
}

impl PrefixChars {
    /// Fold in lines in file order. Rows after the first main-thread response and
    /// sidechain rows are ignored.
    pub fn observe(&mut self, lines: &[Value]) {
        for line in lines {
            if self.first_request_seen || line.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            match line.get("type").and_then(Value::as_str) {
                Some("assistant") if line.get("message").is_some_and(|m| m.get("usage").is_some()) => {
                    self.first_request_seen = true;
                }
                Some("api-request-shape") => {
                    self.system += chars_of_key(line, "system");
                    self.tools += chars_of_key(line, "tools");
                }
                Some("attachment") => {
                    let Some(a) = line.get("attachment") else { continue };
                    let n = json_len(a);
                    match a.get("type").and_then(Value::as_str) {
                        Some("instructions") => self.memory += n,
                        Some("skill_listing") => self.skills += n,
                        Some("agent_listing_delta") => self.agents += n,
                        Some("mcp_instructions_delta") => self.mcp += n,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn parts(&self) -> [(Category, u64); 6] {
        [
            (Category::System, self.system),
            (Category::Tools, self.tools),
            (Category::Skills, self.skills),
            (Category::Memory, self.memory),
            (Category::Agents, self.agents),
            (Category::Mcp, self.mcp),
        ]
    }
}

fn json_len(v: &Value) -> u64 {
    match v {
        Value::String(s) => s.chars().count() as u64,
        other => other.to_string().chars().count() as u64,
    }
}

/// Characters of `key` on the line or one object level down (where it sits isn't documented).
fn chars_of_key(line: &Value, key: &str) -> u64 {
    if let Some(v) = line.get(key) {
        return json_len(v);
    }
    line.as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .find_map(|v| v.get(key))
        .map_or(0, json_len)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextEstimate {
    /// The latest main-thread total (exact); the categories sum to it.
    pub total: u64,
    pub fixed_prefix: u64,
    pub messages: u64,
    /// Fixed-prefix categories (or the single lump) then Messages. All estimated.
    pub categories: Vec<EstimatedCategory>,
}

/// `None` until the main thread has a response. `usage` is deduped, in file order.
pub fn context_estimate(usage: &[UsageRecord], chars: &PrefixChars) -> Option<ContextEstimate> {
    let mut main = usage.iter().filter(|u| !u.sidechain);
    let first = main.next()?;
    let last = usage.iter().rev().find(|u| !u.sidechain).unwrap_or(first);
    let total = last.context_total();
    // Compaction can shrink the context below the first request's size.
    let fixed = first.context_total().min(total);
    let messages = total - fixed;

    let mut categories = Vec::new();
    let has_system_or_tools = chars.system + chars.tools > 0;
    if fixed > 0 {
        if has_system_or_tools {
            let parts: Vec<(Category, u64)> = chars.parts().into_iter().filter(|(_, c)| *c > 0).collect();
            for (category, tokens) in apportion(fixed, &parts) {
                categories.push(EstimatedCategory { category, tokens, estimated: true });
            }
        } else {
            categories.push(EstimatedCategory { category: Category::FixedPrefix, tokens: fixed, estimated: true });
        }
    }
    categories.push(EstimatedCategory { category: Category::Messages, tokens: messages, estimated: true });
    Some(ContextEstimate { total, fixed_prefix: fixed, messages, categories })
}

/// Split `amount` by weight with largest-remainder rounding so the parts sum exactly.
fn apportion(amount: u64, parts: &[(Category, u64)]) -> Vec<(Category, u64)> {
    let weight: u128 = parts.iter().map(|(_, w)| *w as u128).sum();
    let mut out: Vec<(Category, u64, u128)> = parts
        .iter()
        .map(|(c, w)| {
            let scaled = amount as u128 * *w as u128;
            (*c, (scaled / weight) as u64, scaled % weight)
        })
        .collect();
    let mut left = amount - out.iter().map(|(_, t, _)| *t).sum::<u64>();
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by(|a, b| out[*b].2.cmp(&out[*a].2).then(a.cmp(b)));
    for i in order {
        if left == 0 {
            break;
        }
        out[i].1 += 1;
        left -= 1;
    }
    out.into_iter().map(|(c, t, _)| (c, t)).collect()
}

/// One compaction: when, and context tokens before -> after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionEvent {
    pub time: Option<DateTime<Utc>>,
    pub before: Option<u64>,
    pub after: Option<u64>,
}

/// Compaction events in file order.
pub fn compaction_events(meta: &SessionMeta) -> Vec<CompactionEvent> {
    meta.compactions
        .iter()
        .map(|c| CompactionEvent { time: c.timestamp, before: c.pre_tokens, after: c.post_tokens })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::context::usage;
    use super::*;
    use crate::claude::transcript::reader::TranscriptReader;

    fn lines(text: &str) -> Vec<Value> {
        TranscriptReader::new().feed(text.as_bytes()).lines
    }

    fn shape(system: usize, tools: usize) -> String {
        format!(
            r#"{{"type":"api-request-shape","shape":{{"system":"{}","tools":"{}"}}}}"#,
            "s".repeat(system),
            "t".repeat(tools)
        ) + "\n"
    }

    fn attachment(kind: &str, n: usize) -> String {
        format!(r#"{{"type":"attachment","attachment":{{"type":"{kind}","content":"{}"}}}}"#, "c".repeat(n)) + "\n"
    }

    fn usages() -> Vec<UsageRecord> {
        vec![
            usage("1", false, 3, 0, 40_000, 0), // first request: 40_003
            usage("x", true, 9, 9, 9, 9),       // sidechain: ignored
            usage("2", false, 5, 100, 0, 90_000),
        ]
    }

    fn tokens(e: &ContextEstimate, c: Category) -> Option<u64> {
        e.categories.iter().find(|x| x.category == c).map(|x| x.tokens)
    }

    #[test]
    fn categories_sum_to_the_latest_total() {
        let text = shape(1000, 3000)
            + &attachment("instructions", 500)
            + &attachment("skill_listing", 250)
            + &attachment("agent_listing_delta", 125)
            + &attachment("mcp_instructions_delta", 125)
            + &attachment("environment", 9999)
            + r#"{"type":"assistant","message":{"id":"1","usage":{"input_tokens":3}}}"#
            + "\n"
            + &shape(7, 7); // after the first response: ignored
        let mut chars = PrefixChars::default();
        chars.observe(&lines(&text));
        let e = context_estimate(&usages(), &chars).unwrap();
        assert_eq!(e.total, 5 + 100 + 90_000);
        assert_eq!(e.fixed_prefix, 40_003);
        assert_eq!(e.messages, e.total - 40_003);
        assert_eq!(e.categories.iter().map(|c| c.tokens).sum::<u64>(), e.total);
        assert_eq!(tokens(&e, Category::Messages), Some(e.messages));
        // Shares follow characters (the JSON-quoted system/tools differ by 2 quotes).
        assert!(tokens(&e, Category::Tools) > tokens(&e, Category::System));
        assert!(tokens(&e, Category::Memory) > tokens(&e, Category::Skills));
        assert_eq!(tokens(&e, Category::FixedPrefix), None);
    }

    #[test]
    fn missing_system_and_tools_rows_give_one_lump() {
        let mut chars = PrefixChars::default();
        // Attachments alone aren't enough to split.
        chars.observe(&lines(&attachment("instructions", 500)));
        let e = context_estimate(&usages(), &chars).unwrap();
        let kinds: Vec<Category> = e.categories.iter().map(|c| c.category).collect();
        assert_eq!(kinds, [Category::FixedPrefix, Category::Messages]);
        assert_eq!(tokens(&e, Category::FixedPrefix), Some(40_003));
        assert_eq!(e.categories.iter().map(|c| c.tokens).sum::<u64>(), e.total);
    }

    #[test]
    fn every_category_is_marked_estimated() {
        let mut chars = PrefixChars::default();
        chars.observe(&lines(&shape(10, 10)));
        for chars in [chars, PrefixChars::default()] {
            let e = context_estimate(&usages(), &chars).unwrap();
            assert!(!e.categories.is_empty());
            assert!(e.categories.iter().all(|c| c.estimated));
        }
    }

    #[test]
    fn single_response_and_shrunk_context_still_sum() {
        let one = vec![usage("1", false, 1, 0, 100, 0)];
        let e = context_estimate(&one, &PrefixChars::default()).unwrap();
        assert_eq!((e.fixed_prefix, e.messages, e.total), (101, 0, 101));
        // After compaction the latest total can be below the first request's.
        let shrunk = vec![usage("1", false, 0, 0, 500, 0), usage("2", false, 0, 0, 200, 0)];
        let e = context_estimate(&shrunk, &PrefixChars::default()).unwrap();
        assert_eq!(e.categories.iter().map(|c| c.tokens).sum::<u64>(), 200);
        assert!(context_estimate(&[usage("s", true, 1, 1, 1, 1)], &PrefixChars::default()).is_none());
    }

    #[test]
    fn apportion_is_exact() {
        let parts = [(Category::System, 1), (Category::Tools, 1), (Category::Mcp, 1)];
        let out = apportion(100, &parts);
        assert_eq!(out.iter().map(|(_, t)| *t).sum::<u64>(), 100);
    }

    #[test]
    fn compaction_events_come_out_in_file_order() {
        let mut meta = SessionMeta::default();
        meta.apply(&lines(concat!(
            r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-12-01T12:00:00Z","compactMetadata":{"preTokens":300,"postTokens":20}}"#, "\n",
            r#"{"type":"system","subtype":"compact_boundary","timestamp":"2026-12-01T11:00:00Z","compactMetadata":{"preTokens":250,"postTokens":30}}"#, "\n",
        )));
        let ev = compaction_events(&meta);
        assert_eq!(ev.len(), 2);
        assert_eq!((ev[0].before, ev[0].after), (Some(300), Some(20)));
        assert_eq!((ev[1].before, ev[1].after), (Some(250), Some(30)));
        assert!(ev[0].time.unwrap() > ev[1].time.unwrap(), "file order, not time order");
    }
}
