//! Gauge figure events through the watcher.

use super::subagent::{sub_dir, sub_line};
use super::tail::{at, prompt};
use super::*;
use crate::claude::transcript::reader::fixtures::assistant;

fn gauges(events: &[Event]) -> Vec<&Gauges> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::GaugesChanged(g) => Some(g),
            _ => None,
        })
        .collect()
}

#[test]
fn opening_a_session_emits_context_cache_and_cost() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(prompt("go", 1) + &assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 1000, 3000) + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    let got = gauges(&events);
    assert_eq!(got.len(), 1);
    let g = got[0];
    assert_eq!(g.session_id, "sess-a");
    let context = g.context.unwrap();
    assert_eq!(context.used, 100 + 1000 + 3000);
    assert!(context.percent_used > 0.0);
    // read 3000 / (read 3000 + write 1000 + input 100)
    let hit = g.cache.hit_percent().unwrap();
    assert!((hit - 3000.0 * 100.0 / 4100.0).abs() < 1e-9);
    assert!(g.cost_usd.is_some_and(|c| c > 0.0));
    assert_eq!(g.unpriced_turns, 0);
}

#[test]
fn a_usage_line_updates_the_figures_and_other_lines_emit_nothing() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 1000, 3000) + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let first = gauges(&w.tick(at(0))).first().map(|g| (*g).clone()).unwrap();

    fx.append(&file, &prompt("just text", 5));
    assert!(gauges(&w.tick(at(1))).is_empty());

    // The same response written again (another content block) changes nothing.
    fx.append(&file, &(assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 1000, 3000) + "\n"));
    assert!(gauges(&w.tick(at(2))).is_empty());

    fx.append(&file, &(assistant("m2", "2026-12-01T10:00:06Z", 10, 20, 0, 4100) + "\n"));
    let events = w.tick(at(3));
    let got = gauges(&events);
    assert_eq!(got.len(), 1);
    assert_ne!(got[0].context, first.context);
    assert_eq!(got[0].context.unwrap().used, 4110);
    assert!(got[0].cost_usd.unwrap() > first.cost_usd.unwrap());
}

#[test]
fn an_unknown_model_makes_the_cost_unavailable() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let line = assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 0, 0).replace("claude-opus-5-5", "mystery-model-9");
    fx.append(&fx.transcript("sess-a"), &(line + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    let got = gauges(&events);
    assert_eq!(got[0].cost_usd, None);
    assert_eq!(got[0].unpriced_turns, 1);
    assert!(got[0].context.is_some());
}

#[test]
fn subagent_tokens_never_reach_the_parents_figures() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "busy");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 0, 0) + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let first = gauges(&w.tick(at(0))).first().map(|g| (*g).clone()).unwrap();

    let dir = sub_dir(&fx, "sess-a");
    std::fs::write(dir.join("agent-A1.meta.json"), r#"{"description":"d","finished":false}"#).unwrap();
    fx.append(&dir.join("agent-A1.jsonl"), &sub_line("A1", "2026-12-01T10:00:03Z", "s1", 900_000));
    let events = w.tick(at(1));
    assert!(gauges(&events).is_empty(), "a Subagent's usage changes no figure");
    fx.append(&dir.join("agent-A1.jsonl"), &sub_line("A1", "2026-12-01T10:00:04Z", "s2", 900_000));
    assert!(gauges(&w.tick(at(2))).is_empty());
    assert_eq!(first.context.unwrap().used, 100);
}

#[test]
fn the_detail_carries_the_estimate_and_compactions() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    let compact = "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"timestamp\":\"2026-12-01T10:00:03Z\",\"compactMetadata\":{\"trigger\":\"auto\",\"preTokens\":9000,\"postTokens\":1500}}\n";
    fx.append(&file, &(assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 1000, 3000) + "\n" + compact));
    fx.append(&file, &(assistant("m2", "2026-12-01T10:00:09Z", 10, 20, 0, 6000) + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    let g = gauges(&events)[0].clone();
    let est = g.detail.estimate.expect("estimate");
    assert_eq!(est.total, 6010);
    assert_eq!(est.fixed_prefix, 4100);
    assert_eq!(est.messages, 1910);
    assert_eq!(g.detail.compactions.len(), 1);
    assert_eq!((g.detail.compactions[0].before, g.detail.compactions[0].after), (Some(9000), Some(1500)));
}

#[test]
fn a_big_write_after_a_long_idle_is_a_cache_event() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 1000, 3000) + "\n"));
    fx.append(&file, &(assistant("m2", "2026-12-01T10:30:00Z", 10, 20, 20_000, 0) + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    let g = gauges(&events)[0].clone();
    assert_eq!(g.detail.cache_events.len(), 1);
    assert_eq!(g.detail.cache_events[0].tokens, 20_000);
}

#[test]
fn the_detail_splits_cost_by_model_and_marks_unpriced_ones() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &(assistant("m1", "2026-12-01T10:00:02Z", 100, 50, 1000, 3000) + "\n"));
    let odd = assistant("m2", "2026-12-01T10:00:09Z", 10, 20, 0, 0).replace("claude-opus-5-5", "mystery-model-9");
    fx.append(&file, &(odd + "\n"));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    let events = w.tick(at(0));
    let g = gauges(&events)[0].clone();
    assert_eq!(g.detail.by_model.len(), 2);
    let known = g.detail.by_model.iter().find(|m| m.model == "claude-opus-5-5").unwrap();
    assert!(known.priced && known.total() > 0.0 && known.turns == 1);
    let unknown = g.detail.by_model.iter().find(|m| m.model == "mystery-model-9").unwrap();
    assert!(!unknown.priced && unknown.turns == 1);
    assert_eq!(g.cost_usd, None);
}

fn opus_46(id: &str, ts: &str, read: u64) -> String {
    assistant(id, ts, 10, 20, 0, read).replace("claude-opus-5-5", "claude-opus-4-6") + "\n"
}

#[test]
fn the_settings_model_opts_a_200k_model_into_a_1m_window_when_the_status_line_is_silent() {
    let fx = Fixture::new();
    fx.run_session(11, "sess-a", "idle");
    let file = fx.transcript("sess-a");
    fx.append(&file, &opus_46("m1", "2026-12-01T10:00:02Z", 1000));
    let mut w = fx.watcher();
    fx.show(&mut w, &["sess-a"], at(0));
    assert_eq!(gauges(&w.tick(at(0)))[0].context.unwrap().window, 200_000);

    // Settings are looked at on the watcher's clock; the next change in the
    // figures reflects them (the compact window of a 1M model is 400K).
    std::fs::write(fx.home.path().join("settings.json"), r#"{"model":"opus[1m]"}"#).unwrap();
    w.scan();
    fx.append(&file, &opus_46("m2", "2026-12-01T10:00:06Z", 1100));
    let events = w.tick(at(2));
    assert_eq!(gauges(&events).last().unwrap().context.unwrap().window, 400_000);
}
