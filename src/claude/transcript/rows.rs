//! Compact display rows a Transcript is drawn from: a flat list of prompt rows and step
//! rows in file order. No file contents or system prompts are kept: only short labels,
//! paths, +/- counts and exit status. `RowBuilder` is incremental: feed it new lines and it
//! reports only the rows that are new (or that an earlier row's result completed).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::meta::real_prompt_text;
use super::reader::{str_at, timestamp_of};
use super::subagent::Subagent;

const PROMPT_MAX: usize = 300;
const DETAIL_MAX: usize = 120;

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Think,
    /// Grep / Glob / web search and fetch. `query` is the pattern, query or URL.
    Search { query: Option<String> },
    Read { path: Option<String> },
    /// Edit / Write / MultiEdit / NotebookEdit with line counts.
    Edit { path: Option<String>, added: u32, removed: u32 },
    /// `exit` is `None` until the tool_result arrives.
    Bash { command: Option<String>, exit: Option<i32> },
    /// A Subagent started through the `Agent` tool.
    Subagent(SubagentStep),
    /// Any tool this reader doesn't know: a generic row, never an error.
    Other { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Running,
    Finished,
}

/// The row for a Subagent, at the point its `Agent` tool_use appears in the parent.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentStep {
    /// The parent's `Agent` tool_use id; equals the Subagent's `meta.toolUseId`.
    pub tool_use_id: String,
    /// Set once the Subagent's files are linked; open its Transcript with this.
    pub agent_id: Option<String>,
    pub description: Option<String>,
    pub model: Option<String>,
    pub status: SubagentStatus,
    /// Only once finished and known from the Subagent's own timestamps.
    pub duration_ms: Option<u64>,
    /// Only once finished and linked: all tokens the Subagent used.
    pub tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Prompt {
        seq: usize,
        /// Truncated to a compact length.
        text: String,
        time: Option<DateTime<Utc>>,
        /// Turn duration from Claude's `turn_duration` record, once known.
        duration_ms: Option<u64>,
    },
    Step { seq: usize, time: Option<DateTime<Utc>>, step: Step },
}

impl Row {
    pub fn seq(&self) -> usize {
        match self {
            Row::Prompt { seq, .. } | Row::Step { seq, .. } => *seq,
        }
    }
}

/// What a `feed` changed: new rows (in order) and earlier rows whose content changed.
#[derive(Debug, Default, PartialEq)]
pub struct Delta {
    pub appended: Vec<Row>,
    pub updated: Vec<Row>,
}

/// A prompt with the steps taken under it.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// `None` for steps that precede any prompt.
    pub prompt: Option<String>,
    pub time: Option<DateTime<Utc>>,
    /// Claude's `turn_duration` when known, else the span to the turn's last step.
    pub duration_ms: Option<u64>,
    pub steps: Vec<Row>,
}

/// Group a flat row list into turns.
#[cfg(test)]
pub fn group_turns(rows: &[Row]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for row in rows {
        match row {
            Row::Prompt { text, time, duration_ms, .. } => turns.push(Turn {
                prompt: Some(text.clone()),
                time: *time,
                duration_ms: duration_ms.filter(|d| *d > 0),
                steps: Vec::new(),
            }),
            Row::Step { .. } => {
                if turns.is_empty() {
                    turns.push(Turn { prompt: None, time: None, duration_ms: None, steps: Vec::new() });
                }
                turns.last_mut().unwrap().steps.push(row.clone());
            }
        }
    }
    for t in &mut turns {
        if t.duration_ms.is_none() {
            let last = t.steps.iter().rev().find_map(|s| match s {
                Row::Step { time, .. } => *time,
                _ => None,
            });
            if let (Some(a), Some(b)) = (t.time, last) {
                t.duration_ms = Some((b - a).num_milliseconds().max(0) as u64);
            }
        }
    }
    turns
}

/// Builds rows from lines in file order. One builder per transcript file: a main session
/// takes the non-sidechain lines, a Subagent's builder (`for_subagent`) takes its sidechain lines.
#[derive(Debug, Default)]
pub struct RowBuilder {
    sidechain: bool,
    rows: Vec<Row>,
    /// tool_use id -> row seq, for attaching results.
    by_tool_use: HashMap<String, usize>,
    open_prompt: Option<usize>,
    /// Subagents linked by `toolUseId`, kept so a row created later can pick them up.
    linked: HashMap<String, Subagent>,
    /// `Agent` tool_use ids whose (non-async) tool_result has arrived.
    result_done: HashSet<String>,
}

impl RowBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn for_subagent() -> Self {
        Self { sidechain: true, ..Self::default() }
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn feed(&mut self, lines: &[Value]) -> Delta {
        let mut delta = Delta::default();
        let mut updated: Vec<usize> = Vec::new();
        for line in lines {
            let is_side = line.get("isSidechain").and_then(Value::as_bool).unwrap_or(false);
            if is_side != self.sidechain {
                continue;
            }
            match line.get("type").and_then(Value::as_str) {
                Some("user") => self.user_line(line, &mut delta, &mut updated),
                Some("assistant") => self.assistant_line(line, &mut delta),
                Some("system") if line.get("subtype").and_then(Value::as_str) == Some("turn_duration") => {
                    if let (Some(seq), Some(ms)) =
                        (self.open_prompt, line.get("durationMs").and_then(Value::as_u64))
                    {
                        if let Row::Prompt { duration_ms, .. } = &mut self.rows[seq] {
                            *duration_ms = Some(ms);
                            updated.push(seq);
                        }
                    }
                }
                _ => {}
            }
        }
        // Rows appended in this call are reported as appended, not as updated.
        let first_new = self.rows.len() - delta.appended.len();
        updated.sort_unstable();
        updated.dedup();
        delta.updated = updated.into_iter().filter(|s| *s < first_new).map(|s| self.rows[s].clone()).collect();
        // `appended` holds the final state of the new rows.
        delta.appended = self.rows[first_new..].to_vec();
        delta
    }

    fn push(&mut self, make: impl FnOnce(usize) -> Row, delta: &mut Delta) -> usize {
        let seq = self.rows.len();
        let row = make(seq);
        delta.appended.push(row.clone());
        self.rows.push(row);
        seq
    }

    fn user_line(&mut self, line: &Value, delta: &mut Delta, updated: &mut Vec<usize>) {
        if let Some(text) = real_prompt_text(line) {
            let time = timestamp_of(line);
            let seq = self.push(
                |seq| Row::Prompt { seq, text: truncate(&text, PROMPT_MAX), time, duration_ms: None },
                delta,
            );
            self.open_prompt = Some(seq);
            return;
        }
        let Some(blocks) = line.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else {
            return;
        };
        for b in blocks {
            if b.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(seq) = b.get("tool_use_id").and_then(Value::as_str).and_then(|id| self.by_tool_use.get(id)) else {
                continue;
            };
            let seq = *seq;
            match &mut self.rows[seq] {
                Row::Step { step: Step::Bash { exit, .. }, .. } => {
                    *exit = Some(bash_exit(b));
                    updated.push(seq);
                }
                Row::Step { step: Step::Subagent(s), .. } => {
                    let is_async = line.get("toolUseResult").is_some_and(|t| {
                        t.get("isAsync").and_then(Value::as_bool) == Some(true)
                            || t.get("status").and_then(Value::as_str) == Some("async_launched")
                    });
                    if !is_async {
                        let id = s.tool_use_id.clone();
                        self.result_done.insert(id.clone());
                        if self.refresh_subagent(&id) {
                            updated.push(seq);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn assistant_line(&mut self, line: &Value, delta: &mut Delta) {
        let time = timestamp_of(line);
        let Some(blocks) = line.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else {
            return;
        };
        for b in blocks {
            let step = match b.get("type").and_then(Value::as_str) {
                Some("thinking") | Some("redacted_thinking") => Step::Think,
                Some("tool_use") => tool_step(b),
                _ => continue,
            };
            let id = b.get("id").and_then(Value::as_str).map(str::to_owned);
            let seq = self.push(|seq| Row::Step { seq, time, step }, delta);
            if let Some(id) = id {
                self.by_tool_use.insert(id.clone(), seq);
                // Pick up Subagent files linked before this row existed.
                self.refresh_subagent(&id);
            }
        }
    }

    /// Link a Subagent (its `meta.toolUseId` decides which row) or refresh it with new
    /// totals. Returns the row if it changed. A Subagent whose `Agent` tool_use hasn't been
    /// seen yet is kept and applied when the row appears.
    pub fn link_subagent(&mut self, sub: &Subagent) -> Option<Row> {
        let id = sub.meta.tool_use_id.clone()?;
        self.linked.insert(id.clone(), sub.clone());
        let seq = *self.by_tool_use.get(&id)?;
        self.refresh_subagent(&id).then(|| self.rows[seq].clone())
    }

    /// Recompute a Subagent row from the linked files and the tool_result. True if changed.
    fn refresh_subagent(&mut self, tool_use_id: &str) -> bool {
        let Some(&seq) = self.by_tool_use.get(tool_use_id) else { return false };
        let linked = self.linked.get(tool_use_id);
        let done = self.result_done.contains(tool_use_id);
        let Row::Step { step: Step::Subagent(s), .. } = &mut self.rows[seq] else { return false };
        let before = s.clone();
        if let Some(sub) = linked {
            s.agent_id = Some(sub.agent_id.clone());
            if let Some(d) = &sub.meta.description {
                s.description = Some(d.clone());
            }
            if let Some(m) = sub.model() {
                s.model = Some(m.to_owned());
            }
        }
        let finished = done || linked.is_some_and(|l| l.meta.finished);
        s.status = if finished { SubagentStatus::Finished } else { SubagentStatus::Running };
        s.duration_ms = if finished { linked.and_then(Subagent::duration_ms) } else { None };
        s.tokens = if finished { linked.map(|l| l.totals.total_tokens()) } else { None };
        *s != before
    }
}

fn tool_step(block: &Value) -> Step {
    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
    let input = block.get("input").unwrap_or(&Value::Null);
    let s = |k: &str| str_at(input, k).map(|v| truncate(&v, DETAIL_MAX));
    match name {
        "Read" | "NotebookRead" => Step::Read { path: s("file_path").or_else(|| s("notebook_path")) },
        "Grep" | "Glob" | "WebSearch" | "WebFetch" | "ToolSearch" => Step::Search {
            query: s("pattern").or_else(|| s("query")).or_else(|| s("url")),
        },
        "Edit" => {
            let (a, r) = edit_counts(input);
            Step::Edit { path: s("file_path"), added: a, removed: r }
        }
        "MultiEdit" => {
            let (mut a, mut r) = (0, 0);
            for e in input.get("edits").and_then(Value::as_array).into_iter().flatten() {
                let (ea, er) = edit_counts(e);
                a += ea;
                r += er;
            }
            Step::Edit { path: s("file_path"), added: a, removed: r }
        }
        "Write" => Step::Edit {
            path: s("file_path"),
            added: line_count(input.get("content").and_then(Value::as_str).unwrap_or("")),
            removed: 0,
        },
        "NotebookEdit" => Step::Edit {
            path: s("notebook_path"),
            added: line_count(input.get("new_source").and_then(Value::as_str).unwrap_or("")),
            removed: 0,
        },
        "Bash" => Step::Bash {
            command: str_at(input, "command").map(|c| truncate(c.lines().next().unwrap_or(""), DETAIL_MAX)),
            exit: None,
        },
        "Agent" | "Task" => Step::Subagent(SubagentStep {
            tool_use_id: str_at(block, "id").unwrap_or_default(),
            agent_id: None,
            description: s("description"),
            model: s("model"),
            status: SubagentStatus::Running,
            duration_ms: None,
            tokens: None,
        }),
        other => Step::Other { name: other.to_owned() },
    }
}

fn edit_counts(v: &Value) -> (u32, u32) {
    let g = |k| v.get(k).and_then(Value::as_str).unwrap_or("");
    (line_count(g("new_string")), line_count(g("old_string")))
}

fn line_count(s: &str) -> u32 {
    s.lines().count() as u32
}

/// Exit status from a Bash tool_result: "Exit code N" prefix, else 1 for an error, else 0.
fn bash_exit(result: &Value) -> i32 {
    let text = match result.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    if let Some(rest) = text.trim_start().strip_prefix("Exit code ") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        if let Ok(n) = digits.parse() {
            return n;
        }
    }
    if result.get("is_error").and_then(Value::as_bool) == Some(true) { 1 } else { 0 }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push('…');
    t
}

#[cfg(test)]
mod tests {
    use super::super::reader::TranscriptReader;
    use super::*;

    const FIXTURE: &str = concat!(
        r#"{"type":"user","timestamp":"2026-12-01T10:00:00Z","message":{"content":"fix the bug"}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:02Z","message":{"id":"m1","content":[{"type":"thinking","thinking":""}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:03Z","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Grep","input":{"pattern":"foo"}}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:04Z","message":{"id":"m2","content":[{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"/a/b.rs"}}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:05Z","message":{"id":"m3","content":[{"type":"tool_use","id":"t3","name":"Edit","input":{"file_path":"/a/b.rs","old_string":"a\nb","new_string":"a\nb\nc\nd"}}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:06Z","message":{"id":"m4","content":[{"type":"tool_use","id":"t4","name":"Bash","input":{"command":"cargo test\nsecond"}}]}}"#, "\n",
        r#"{"type":"user","timestamp":"2026-12-01T10:00:07Z","message":{"content":[{"type":"tool_result","tool_use_id":"t4","is_error":true,"content":"Exit code 101\nfailed"}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:08Z","message":{"id":"m5","content":[{"type":"tool_use","id":"t5","name":"FancyNewTool","input":{}}]}}"#, "\n",
        r#"{"type":"system","subtype":"turn_duration","durationMs":9000}"#, "\n",
        r#"{"type":"user","timestamp":"2026-12-01T10:05:00Z","message":{"content":"thanks"}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:05:03Z","message":{"id":"m6","content":[{"type":"text","text":"welcome"}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:05:04Z","message":{"id":"m7","content":[{"type":"tool_use","id":"t7","name":"Write","input":{"file_path":"/n.rs","content":"1\n2\n3\n"}}]}}"#, "\n",
    );

    fn build(text: &str) -> (RowBuilder, Delta) {
        let mut b = RowBuilder::new();
        let d = b.feed(&TranscriptReader::new().feed(text.as_bytes()).lines);
        (b, d)
    }

    fn step(row: &Row) -> &Step {
        match row {
            Row::Step { step, .. } => step,
            _ => panic!("not a step: {row:?}"),
        }
    }

    #[test]
    fn turns_with_times_and_durations() {
        let (b, _) = build(FIXTURE);
        let turns = group_turns(b.rows());
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].prompt.as_deref(), Some("fix the bug"));
        assert_eq!(turns[0].time.unwrap().to_rfc3339(), "2026-12-01T10:00:00+00:00");
        assert_eq!(turns[0].steps.len(), 6);
        assert_eq!(turns[0].duration_ms, Some(9000));
        // No turn_duration: span to the last step.
        assert_eq!(turns[1].prompt.as_deref(), Some("thanks"));
        assert_eq!(turns[1].steps.len(), 1);
        assert_eq!(turns[1].duration_ms, Some(4000));
    }

    #[test]
    fn step_kinds_map_to_rows() {
        let (b, _) = build(FIXTURE);
        let steps: Vec<&Step> = b.rows().iter().filter(|r| matches!(r, Row::Step { .. })).map(step).collect();
        assert_eq!(steps[0], &Step::Think);
        assert_eq!(steps[1], &Step::Search { query: Some("foo".into()) });
        assert_eq!(steps[2], &Step::Read { path: Some("/a/b.rs".into()) });
        assert_eq!(steps[3], &Step::Edit { path: Some("/a/b.rs".into()), added: 4, removed: 2 });
        assert_eq!(steps[4], &Step::Bash { command: Some("cargo test".into()), exit: Some(101) });
        assert_eq!(steps[5], &Step::Other { name: "FancyNewTool".into() });
        assert_eq!(steps[6], &Step::Edit { path: Some("/n.rs".into()), added: 3, removed: 0 });
    }

    #[test]
    fn bash_exit_zero_and_pending() {
        let mut b = RowBuilder::new();
        let r = &mut TranscriptReader::new();
        let d = b.feed(&r.feed(concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"x","name":"Bash","input":{"command":"ls"}}]}}"#, "\n"
        ).as_bytes()).lines);
        assert_eq!(step(&d.appended[0]), &Step::Bash { command: Some("ls".into()), exit: None });
        let d = b.feed(&r.feed(concat!(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x","content":"ok"}]}}"#, "\n"
        ).as_bytes()).lines);
        assert!(d.appended.is_empty());
        assert_eq!(step(&d.updated[0]), &Step::Bash { command: Some("ls".into()), exit: Some(0) });
    }

    #[test]
    fn appending_lines_yields_only_new_rows() {
        let mut b = RowBuilder::new();
        let mut r = TranscriptReader::new();
        let (first, second) = FIXTURE.split_at(FIXTURE.find(r#"{"type":"user","timestamp":"2026-12-01T10:05:00Z""#).unwrap());
        let d1 = b.feed(&r.feed(first.as_bytes()).lines);
        assert_eq!(d1.appended.len(), 7);
        let d2 = b.feed(&r.feed(second.as_bytes()).lines);
        assert_eq!(d2.appended.len(), 2);
        assert_eq!(d2.appended[0].seq(), 7);
        assert!(d2.updated.is_empty());
        assert_eq!(b.rows().len(), 9);
        // An empty feed changes nothing.
        assert_eq!(b.feed(&[]), Delta::default());
    }

    const AGENT_CALL: &str = concat!(
        r#"{"type":"user","timestamp":"2026-12-01T10:00:00Z","message":{"content":"go"}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:01Z","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_A","name":"Read","input":{"file_path":"/x"}}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:02Z","message":{"id":"m2","content":[{"type":"tool_use","id":"toolu_B","name":"Agent","input":{"description":"survey the code","prompt":"..."}}]}}"#, "\n",
        r#"{"type":"user","timestamp":"2026-12-01T10:00:03Z","toolUseResult":{"isAsync":true,"status":"async_launched","agentId":"A1"},"message":{"content":[{"type":"tool_result","tool_use_id":"toolu_B","content":"launched"}]}}"#, "\n",
        r#"{"type":"assistant","timestamp":"2026-12-01T10:00:04Z","message":{"id":"m3","content":[{"type":"tool_use","id":"toolu_C","name":"Bash","input":{"command":"ls"}}]}}"#, "\n",
    );

    fn subagent(finished: bool) -> Subagent {
        use super::super::subagent::{parse_meta, SessionTally};
        let json = format!(
            r#"{{"agentType":"Explore","description":"survey (meta)","model":"claude-sonnet-5-5","toolUseId":"toolu_B","finished":{finished}}}"#
        );
        let side = |id: &str, ts: &str| {
            super::super::reader::fixtures::assistant(id, ts, 100, 20, 0, 0)
                .replacen(r#"{"type":"assistant","#, r#"{"isSidechain":true,"agentId":"A1","type":"assistant","#, 1)
        };
        let text = format!("{}\n{}\n", side("s1", "2026-12-01T10:00:10Z"), side("s2", "2026-12-01T10:01:10Z"));
        let mut t = SessionTally::default();
        t.set_meta("A1", parse_meta(&json));
        t.ingest(&TranscriptReader::new().feed(text.as_bytes()));
        t.subagents.remove("A1").unwrap()
    }

    #[test]
    fn subagent_row_sits_at_the_agent_tool_use_and_links_by_tool_use_id() {
        let mut b = RowBuilder::new();
        let d = b.feed(&TranscriptReader::new().feed(AGENT_CALL.as_bytes()).lines);
        let steps: Vec<&Step> = d.appended.iter().filter(|r| matches!(r, Row::Step { .. })).map(step).collect();
        assert!(matches!(steps[0], Step::Read { .. }));
        assert!(matches!(steps[2], Step::Bash { .. }));
        let Step::Subagent(s) = steps[1] else { panic!("{:?}", steps[1]) };
        assert_eq!((s.description.as_deref(), s.agent_id.as_ref()), (Some("survey the code"), None));
        assert_eq!(s.status, SubagentStatus::Running);

        // Link the right Subagent (and not one for another tool_use).
        let mut other = subagent(false);
        other.meta.tool_use_id = Some("toolu_ZZZ".into());
        assert_eq!(b.link_subagent(&other), None);
        let row = b.link_subagent(&subagent(false)).expect("row changed");
        assert_eq!(row.seq(), 2);
        let Step::Subagent(s) = step(&row) else { panic!() };
        assert_eq!(s.agent_id.as_deref(), Some("A1"));
        assert_eq!(s.description.as_deref(), Some("survey (meta)"));
        assert_eq!(s.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!((s.status, s.duration_ms, s.tokens), (SubagentStatus::Running, None, None));
    }

    #[test]
    fn subagent_row_finishes_from_meta_or_foreground_tool_result() {
        let mut b = RowBuilder::new();
        b.feed(&TranscriptReader::new().feed(AGENT_CALL.as_bytes()).lines);
        b.link_subagent(&subagent(false));
        let row = b.link_subagent(&subagent(true)).expect("finished");
        let Step::Subagent(s) = step(&row) else { panic!() };
        assert_eq!(s.status, SubagentStatus::Finished);
        assert_eq!(s.duration_ms, Some(60_000));
        assert_eq!(s.tokens, Some(240));
        assert_eq!(b.link_subagent(&subagent(true)), None, "unchanged");

        // A foreground Agent call finishes when its (non-async) tool_result arrives.
        let mut b = RowBuilder::new();
        let mut r = TranscriptReader::new();
        b.feed(&r.feed(AGENT_CALL.as_bytes()).lines);
        let d = b.feed(&r.feed(concat!(
            r#"{"type":"user","toolUseResult":{"status":"completed"},"message":{"content":[{"type":"tool_result","tool_use_id":"toolu_B","content":"done"}]}}"#, "\n"
        ).as_bytes()).lines);
        let Step::Subagent(s) = step(&d.updated[0]) else { panic!() };
        assert_eq!(s.status, SubagentStatus::Finished);
        assert_eq!(s.tokens, None);
    }

    #[test]
    fn agent_tool_use_without_files_still_yields_a_row() {
        let (b, d) = build(AGENT_CALL);
        assert_eq!(d.appended.len(), 4);
        assert!(matches!(step(&b.rows()[2]), Step::Subagent(s) if s.agent_id.is_none()));
        // Files that show up before the row exists are applied when it does.
        let mut b = RowBuilder::new();
        assert_eq!(b.link_subagent(&subagent(true)), None);
        let d = b.feed(&TranscriptReader::new().feed(AGENT_CALL.as_bytes()).lines);
        let Step::Subagent(s) = step(&d.appended[2]) else { panic!() };
        assert_eq!(s.agent_id.as_deref(), Some("A1"));
        assert_eq!(s.status, SubagentStatus::Finished);
    }

    #[test]
    fn rows_are_compact_and_sidechain_lines_stay_out() {
        let long = "y".repeat(1000);
        let text = format!(
            "{}\n{}\n",
            format!(r#"{{"type":"user","message":{{"content":"{long}"}}}}"#),
            r#"{"type":"assistant","isSidechain":true,"agentId":"a","message":{"content":[{"type":"thinking","thinking":"z"}]}}"#,
        );
        let (b, _) = build(&text);
        assert_eq!(b.rows().len(), 1);
        match &b.rows()[0] {
            Row::Prompt { text, .. } => assert_eq!(text.chars().count(), PROMPT_MAX + 1),
            r => panic!("{r:?}"),
        }
        let mut sub = RowBuilder::for_subagent();
        let d = sub.feed(&TranscriptReader::new().feed(text.as_bytes()).lines);
        assert_eq!(d.appended.len(), 1);
        assert_eq!(step(&d.appended[0]), &Step::Think);
    }
}
