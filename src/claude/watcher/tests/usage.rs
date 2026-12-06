//! The Usage feed through the watcher: Usage file, script, `.claude.json`.

use super::*;
use crate::claude::usage::reading::{Reading, UsageState, Window};
use crate::claude::usage::{script_path, usage_file_path};

const PLAN_JSON: &str = r#"{"numStartups":9,"oauthAccount":{"organizationType":"claude_max",
    "organizationRateLimitTier":"default_claude_max_20x","planDisplayName":"Ultra"}}"#;

fn usage_events(events: Vec<Event>) -> Vec<UsageState> {
    events
        .into_iter()
        .filter_map(|e| match e {
            Event::UsageChanged(state) => Some(state),
            _ => None,
        })
        .collect()
}

fn install_script(fx: &Fixture) {
    std::fs::write(script_path(fx.data.path()), "#!/bin/sh\n").unwrap();
}

fn write_usage(fx: &Fixture, five: f64, week: f64) {
    std::fs::write(
        usage_file_path(fx.data.path()),
        format!(
            r#"{{"rate_limits":{{"five_hour":{{"used_percentage":{five},"resets_at":1796559000}},"seven_day":{{"used_percentage":{week},"resets_at":1797000000}}}}}}"#
        ),
    )
    .unwrap();
}

fn reading(state: &UsageState) -> (&Option<String>, &Reading) {
    match state {
        UsageState::Reading { plan, reading } => (plan, reading),
        other => panic!("expected a reading, got {other:?}"),
    }
}

#[test]
fn nothing_installed_is_not_set_up_and_says_nothing() {
    let fx = Fixture::new();
    let mut w = fx.watcher();
    assert!(usage_events(w.tick(secs(0))).is_empty());
}

#[test]
fn a_script_with_no_usage_file_is_waiting() {
    let fx = Fixture::new();
    install_script(&fx);
    std::fs::write(&fx.claude_json, PLAN_JSON).unwrap();
    let mut w = fx.watcher();
    assert_eq!(usage_events(w.tick(secs(0))), vec![UsageState::Waiting]);
}

#[test]
fn writing_the_usage_file_emits_a_reading_with_the_plan_label() {
    let fx = Fixture::new();
    install_script(&fx);
    std::fs::write(&fx.claude_json, PLAN_JSON).unwrap();
    let mut w = fx.watcher();
    w.tick(secs(0));
    write_usage(&fx, 42.5, 13.0);
    let got = usage_events(w.tick(secs(10)));
    assert_eq!(got.len(), 1);
    let (plan, r) = reading(&got[0]);
    assert_eq!(plan.as_deref(), Some("Max 20x"));
    assert_eq!(r.five_hour, Some(Window { used_percentage: 42.5, resets_at: Some(1796559000) }));
    assert_eq!(r.seven_day, Some(Window { used_percentage: 13.0, resets_at: Some(1797000000) }));
    assert!(r.read_at_ms > 0);
}

#[test]
fn an_unchanged_usage_file_emits_nothing() {
    let fx = Fixture::new();
    install_script(&fx);
    let mut w = fx.watcher();
    write_usage(&fx, 10.0, 20.0);
    assert_eq!(usage_events(w.tick(secs(0))).len(), 1);
    for t in (10..=120).step_by(10) {
        assert!(w.tick(secs(t)).is_empty(), "event at {t}s");
    }
}

#[test]
fn a_rewritten_usage_file_emits_the_new_numbers() {
    let fx = Fixture::new();
    install_script(&fx);
    let mut w = fx.watcher();
    write_usage(&fx, 10.0, 20.0);
    w.tick(secs(0));
    write_usage(&fx, 55.0, 21.0);
    let got = usage_events(w.tick(secs(10)));
    assert_eq!(got.len(), 1);
    assert_eq!(reading(&got[0]).1.five_hour.map(|w| w.used_percentage), Some(55.0));
}

#[test]
fn a_file_with_no_rate_limits_is_no_plan_usage() {
    let fx = Fixture::new();
    install_script(&fx);
    std::fs::write(&fx.claude_json, PLAN_JSON).unwrap();
    std::fs::write(usage_file_path(fx.data.path()), r#"{"rate_limits":null}"#).unwrap();
    let mut w = fx.watcher();
    assert_eq!(usage_events(w.tick(secs(0))), vec![UsageState::NoPlan]);
}

#[test]
fn a_claude_json_without_an_account_is_no_plan_usage() {
    let fx = Fixture::new();
    install_script(&fx);
    std::fs::write(&fx.claude_json, r#"{"numStartups":1}"#).unwrap();
    let mut w = fx.watcher();
    assert_eq!(usage_events(w.tick(secs(0))), vec![UsageState::NoPlan]);
}

#[test]
fn removing_the_script_goes_back_to_not_set_up_even_with_a_leftover_file() {
    let fx = Fixture::new();
    install_script(&fx);
    let mut w = fx.watcher();
    write_usage(&fx, 10.0, 20.0);
    w.tick(secs(0));
    std::fs::remove_file(script_path(fx.data.path())).unwrap();
    assert_eq!(usage_events(w.tick(secs(10))), vec![UsageState::NotSetUp]);
}

#[test]
fn a_restarted_watcher_reports_the_last_known_reading_at_once() {
    let fx = Fixture::new();
    install_script(&fx);
    std::fs::write(&fx.claude_json, PLAN_JSON).unwrap();
    write_usage(&fx, 33.0, 44.0);
    let first = usage_events(fx.watcher().tick(secs(0)));
    let second = usage_events(fx.watcher().tick(secs(0)));
    assert_eq!(first.len(), 1);
    assert_eq!(first, second);
    assert_eq!(reading(&second[0]).1.seven_day.map(|w| w.used_percentage), Some(44.0));
}

#[test]
fn a_torn_usage_file_keeps_the_last_reading() {
    let fx = Fixture::new();
    install_script(&fx);
    let mut w = fx.watcher();
    write_usage(&fx, 10.0, 20.0);
    w.tick(secs(0));
    std::fs::write(usage_file_path(fx.data.path()), "{\"rate_li").unwrap();
    assert!(usage_events(w.tick(secs(10))).is_empty());
}

#[test]
fn the_plan_label_updates_but_claude_json_is_not_reread_more_than_once_a_minute() {
    let fx = Fixture::new();
    install_script(&fx);
    write_usage(&fx, 10.0, 20.0);
    std::fs::write(&fx.claude_json, r#"{"oauthAccount":{"organizationType":"claude_pro"}}"#).unwrap();
    let mut w = fx.watcher();
    let got = usage_events(w.tick(secs(0)));
    assert_eq!(reading(&got[0]).0.as_deref(), Some("Pro"));
    std::fs::write(&fx.claude_json, PLAN_JSON).unwrap();
    assert!(usage_events(w.tick(secs(10))).is_empty());
    let got = usage_events(w.tick(secs(70)));
    assert_eq!(reading(&got[0]).0.as_deref(), Some("Max 20x"));
}
