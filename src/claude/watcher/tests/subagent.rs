//! Subagent discovery and tailing through the watcher.

use super::tail::{at, prompt, rows_events};
use super::*;
use crate::claude::watcher::open::SubagentChange;
use crate::claude::transcript::rows::{Row, Step};

const AGENT_CALL: &str = r#"{"type":"assistant","timestamp":"2026-12-01T10:00:02Z","message":{"id":"m2","content":[{"type":"tool_use","id":"toolu_B","name":"Agent","input":{"description":"survey the code","prompt":"x"}}]}}"#;

pub fn sub_dir(fx: &Fixture, session_id: &str) -> PathBuf {
    let dir = fx.transcript(session_id).with_extension("").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn sub_line(id: &str, ts: &str, msg: &str, tokens: u64) -> String {
    format!(
        r#"{{"type":"assistant","isSidechain":true,"agentId":"{id}","timestamp":"{ts}","message":{{"id":"{msg}","model":"claude-opus-5-5","content":[{{"type":"tool_use","id":"u{msg}","name":"Read","input":{{"file_path":"/a/{msg}"}}}}],"usage":{{"input_tokens":{tokens},"output_tokens":1}}}}}}"#
    ) + "\n"
}

fn meta(finished: bool) -> String {
    format!(
        r#"{{"agentType":"Explore","description":"survey the code","model":"claude-sonnet-5-5","toolUseId":"toolu_B","finished":{finished}}}"#
    )
}

fn sub_changes(events: &[Event]) -> Vec<SubagentChange> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::SubagentsChanged(c) => Some(c.changes.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn linked_row<'a>(rows: &'a [Row], f: impl Fn(&crate::claude::transcript::rows::SubagentStep) -> bool) -> bool {
    rows.iter().any(|r| matches!(r, Row::Step { step: Step::Subagent(s), .. } if f(s)))
}

#[test]
fn a_new_subagent_file_emits_started_with_its_description() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "busy");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(prompt("go", 1) + AGENT_CALL + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    assert!(sub_changes(&w.tick(at(0))).is_empty());

    let dir = sub_dir(&fx, "sess-a");
    std::fs::write(dir.join("agent-A1.meta.json"), meta(false)).unwrap();
    fx.append(&dir.join("agent-A1.jsonl"), &sub_line("A1", "2026-12-01T10:00:03Z", "s1", 10));
    let events = w.tick(at(1));
    let started = sub_changes(&events);
    assert_eq!(started.len(), 1);
    match &started[0] {
        SubagentChange::Started(i) => {
            assert_eq!(i.agent_id, "A1");
            assert_eq!(i.description.as_deref(), Some("survey the code"));
            assert_eq!(i.agent_type.as_deref(), Some("Explore"));
        }
        other => panic!("{other:?}"),
    }
    let parent = rows_events(&events);
    assert_eq!(parent.len(), 1);
    assert!(parent[0].agent_id.is_none());
    assert!(linked_row(&parent[0].updated, |s| s.agent_id.as_deref() == Some("A1")));

    // Finishing reports Finished and updates the parent's row.
    std::fs::write(dir.join("agent-A1.meta.json"), meta(true)).unwrap();
    fx.append(&dir.join("agent-A1.jsonl"), &sub_line("A1", "2026-12-01T10:00:09Z", "s2", 5));
    let events = w.tick(at(2));
    assert!(matches!(sub_changes(&events).as_slice(), [SubagentChange::Finished(i)] if i.agent_id == "A1"));
    let parent = rows_events(&events);
    assert!(linked_row(&parent[0].updated, |s| s.tokens == Some(17) && s.duration_ms == Some(6000)));
}

#[test]
fn a_subagent_on_screen_gets_only_its_own_new_rows() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "busy");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(prompt("go", 1) + AGENT_CALL + "\n"));
    let dir = sub_dir(&fx, "sess-a");
    std::fs::write(dir.join("agent-A1.meta.json"), meta(false)).unwrap();
    let sub = dir.join("agent-A1.jsonl");
    fx.append(&sub, &sub_line("A1", "2026-12-01T10:00:03Z", "s1", 10));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    w.tick(at(0));
    w.command(
        Command::SetSubagentsOnScreen(vec![SubagentRef { session_id: "sess-a".into(), agent_id: "A1".into() }]),
        at(0),
    );
    let events = w.tick(at(0));
    let got = rows_events(&events);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].agent_id.as_deref(), Some("A1"));
    assert!(got[0].reset);
    assert_eq!(got[0].appended.len(), 1);

    fx.append(&sub, &sub_line("A1", "2026-12-01T10:00:04Z", "s2", 10));
    let events = w.tick(at(1));
    let got = rows_events(&events);
    let own: Vec<_> = got.iter().filter(|r| r.agent_id.as_deref() == Some("A1")).collect();
    assert_eq!(own.len(), 1);
    assert!(!own[0].reset);
    assert_eq!(own[0].appended.len(), 1);
    // The parent only gets its Subagent row refreshed, no new rows.
    assert!(got.iter().filter(|r| r.agent_id.is_none()).all(|r| r.appended.is_empty()));

    // Growth of the parent alone never produces Subagent rows.
    fx.append(&file, &prompt("more", 5));
    let events = w.tick(at(2));
    let got = rows_events(&events);
    assert_eq!(got.len(), 1);
    assert!(got[0].agent_id.is_none());
}

#[test]
fn a_subagent_not_on_screen_builds_no_rows() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "busy");
    fx.append(&fx.transcript("sess-a"), &(prompt("go", 1) + AGENT_CALL + "\n"));
    let dir = sub_dir(&fx, "sess-a");
    std::fs::write(dir.join("agent-A1.meta.json"), meta(false)).unwrap();
    fx.append(&dir.join("agent-A1.jsonl"), &sub_line("A1", "2026-12-01T10:00:03Z", "s1", 10));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    assert!(rows_events(&events).iter().all(|r| r.agent_id.is_none()));
}
