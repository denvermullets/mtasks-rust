//! Session metadata read from transcript lines: title, first prompt, version, cwd, git
//! branch and compaction events. Every field is optional; missing ones stay empty.

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::reader::{str_at, timestamp_of};

/// One compaction (`system` / `compact_boundary` with `compactMetadata`).
#[derive(Debug, Clone, PartialEq)]
pub struct Compaction {
    pub timestamp: Option<DateTime<Utc>>,
    pub trigger: Option<String>,
    pub pre_tokens: Option<u64>,
    pub post_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionMeta {
    /// Latest `ai-title` (they are re-appended; last wins).
    pub title: Option<String>,
    /// The first real user prompt, untruncated.
    pub first_prompt: Option<String>,
    /// Claude Code version of the latest conversation record.
    pub version: Option<String>,
    /// Folder the session started in (first seen).
    pub cwd: Option<String>,
    /// Latest git branch.
    pub git_branch: Option<String>,
    /// Compaction events in file order.
    pub compactions: Vec<Compaction>,
}

impl SessionMeta {
    pub fn compaction_count(&self) -> usize {
        self.compactions.len()
    }

    /// Fold in the lines of one main-session `feed`, in file order. Subagent lines
    /// (`isSidechain`) never change the session's metadata.
    pub fn apply(&mut self, lines: &[Value]) {
        for line in lines {
            self.apply_line(line);
        }
    }

    pub fn apply_line(&mut self, line: &Value) {
        if line.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return;
        }
        match line.get("type").and_then(Value::as_str) {
            Some("ai-title") => {
                if let Some(t) = str_at(line, "aiTitle") {
                    self.title = Some(t);
                }
            }
            Some("system") if line.get("subtype").and_then(Value::as_str) == Some("compact_boundary") => {
                let m = line.get("compactMetadata");
                self.compactions.push(Compaction {
                    timestamp: timestamp_of(line),
                    trigger: m.and_then(|m| str_at(m, "trigger")),
                    pre_tokens: m.and_then(|m| m.get("preTokens")).and_then(Value::as_u64),
                    post_tokens: m.and_then(|m| m.get("postTokens")).and_then(Value::as_u64),
                });
            }
            Some("user") | Some("assistant") => {
                if self.first_prompt.is_none() {
                    self.first_prompt = real_prompt_text(line);
                }
                if self.cwd.is_none() {
                    self.cwd = str_at(line, "cwd");
                }
                if let Some(v) = str_at(line, "version") {
                    self.version = Some(v);
                }
                if let Some(b) = str_at(line, "gitBranch") {
                    self.git_branch = Some(b);
                }
            }
            _ => {}
        }
    }
}

/// The text of a real user prompt, or `None` for anything else: tool results, meta and
/// compaction-summary lines, Subagent lines and slash-command / local-command echoes.
pub fn real_prompt_text(line: &Value) -> Option<String> {
    if line.get("type")?.as_str()? != "user" {
        return None;
    }
    for flag in ["isMeta", "isCompactSummary", "isSidechain"] {
        if line.get(flag).and_then(Value::as_bool) == Some(true) {
            return None;
        }
    }
    let content = line.get("message")?.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<local-command-")
        || trimmed.starts_with("<command-name>")
        || trimmed.starts_with("<command-message>")
    {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::super::reader::TranscriptReader;
    use super::*;

    fn meta_of(text: &str) -> SessionMeta {
        let fed = TranscriptReader::new().feed(text.as_bytes());
        let mut m = SessionMeta::default();
        m.apply(&fed.lines);
        m
    }

    #[test]
    fn last_ai_title_wins() {
        let m = meta_of(
            "{\"type\":\"ai-title\",\"aiTitle\":\"First\"}\n\
             {\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n\
             {\"type\":\"ai-title\",\"aiTitle\":\"Second\"}\n\
             {\"type\":\"ai-title\"}\n",
        );
        assert_eq!(m.title.as_deref(), Some("Second"));
    }

    #[test]
    fn first_prompt_is_first_real_untruncated_prompt() {
        let long = "x".repeat(5000);
        let text = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            r#"{"type":"user","isMeta":true,"message":{"content":"meta caveat"}}"#,
            r#"{"type":"user","message":{"content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"out"}]}}"#,
            format!(r#"{{"type":"user","message":{{"content":[{{"type":"text","text":"{long}"}}]}}}}"#),
            r#"{"type":"user","message":{"content":"second prompt"}}"#,
            r#"{"type":"user","isSidechain":true,"agentId":"a","message":{"content":"sub"}}"#,
        );
        assert_eq!(meta_of(&text).first_prompt.as_deref(), Some(long.as_str()));
    }

    #[test]
    fn version_cwd_branch() {
        let m = meta_of(
            "{\"type\":\"user\",\"cwd\":\"/a\",\"version\":\"2.1.336\",\"gitBranch\":\"dev\",\"message\":{\"content\":\"p\"}}\n\
             {\"type\":\"assistant\",\"cwd\":\"/b\",\"version\":\"2.1.337\",\"gitBranch\":\"feat\"}\n\
             {\"type\":\"assistant\",\"isSidechain\":true,\"cwd\":\"/wt\",\"version\":\"9\",\"gitBranch\":\"wt\"}\n",
        );
        assert_eq!(m.cwd.as_deref(), Some("/a"));
        assert_eq!(m.version.as_deref(), Some("2.1.337"));
        assert_eq!(m.git_branch.as_deref(), Some("feat"));
    }

    #[test]
    fn compactions_in_file_order_with_pre_and_post() {
        let m = meta_of(
            "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"timestamp\":\"2026-12-01T10:00:09Z\",\"compactMetadata\":{\"trigger\":\"auto\",\"preTokens\":286157,\"postTokens\":16162}}\n\
             {\"type\":\"system\",\"subtype\":\"turn_duration\",\"durationMs\":5}\n\
             {\"type\":\"system\",\"subtype\":\"compact_boundary\",\"timestamp\":\"2026-12-01T09:00:00Z\",\"compactMetadata\":{\"trigger\":\"manual\",\"preTokens\":300000}}\n\
             {\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n",
        );
        assert_eq!(m.compaction_count(), 3);
        assert_eq!((m.compactions[0].pre_tokens, m.compactions[0].post_tokens), (Some(286157), Some(16162)));
        assert_eq!(m.compactions[1].pre_tokens, Some(300000));
        assert_eq!(m.compactions[1].post_tokens, None);
        assert_eq!(m.compactions[1].trigger.as_deref(), Some("manual"));
        assert_eq!(m.compactions[2].pre_tokens, None);
    }

    #[test]
    fn missing_metadata_leaves_values_empty() {
        let m = meta_of("{\"type\":\"user\"}\n{\"type\":\"assistant\",\"message\":{}}\ngarbage\n");
        assert_eq!(m, SessionMeta::default());
    }
}
