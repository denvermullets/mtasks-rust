//! Context figures (pure): Used, Autocompact buffer and Free from the last main-thread usage.

#[cfg(test)]
use crate::claude::transcript::UsageRecord;

/// Tokens Claude Code keeps back for the compaction summary (20k output + 13k margin).
pub const AUTOCOMPACT_BUFFER: u64 = 33_000;
pub const WINDOW_200K: u64 = 200_000;
pub const WINDOW_1M: u64 = 1_000_000;
/// Auto-compact window Claude Code uses on 1M models unless the user overrides it.
pub const COMPACT_WINDOW_1M: u64 = 400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextWindow {
    /// The model's full window (200k or 1M).
    pub size: u64,
    /// The window auto-compact works against: `size`, or 400K on 1M models.
    pub compact_window: u64,
}

impl ContextWindow {
    pub fn from_size(size: u64) -> Self {
        let compact_window = if size >= WINDOW_1M { COMPACT_WINDOW_1M } else { size };
        Self { size, compact_window }
    }
}

/// Window for a transcript `model` id. The `[1m]` suffix is not in transcripts, so:
/// the status line's `context_window_size` wins when known; else the id decides, and the
/// user's Claude Code settings model string (e.g. `opus[1m]`) can opt a model into 1M.
pub fn context_window(model: &str, status_line_size: Option<u64>, settings_model: Option<&str>) -> ContextWindow {
    if let Some(size) = status_line_size.filter(|s| *s > 0) {
        return ContextWindow::from_size(size);
    }
    let one_m_suffix = |s: &str| s.to_ascii_lowercase().contains("[1m]");
    let one_m = one_m_suffix(model) || settings_model.is_some_and(one_m_suffix) || native_1m(model);
    ContextWindow::from_size(if one_m { WINDOW_1M } else { WINDOW_200K })
}

/// Models whose window is 1M without the `[1m]` variant: Fable 5.x, Mythos 5.x, Haiku 5.5,
/// and Opus / Sonnet from 4.7. (Opus 4.6 and Sonnet 4.6 need `[1m]`.)
fn native_1m(model: &str) -> bool {
    let id = model.to_ascii_lowercase();
    let tokens: Vec<&str> = id.split(|c: char| c == '-' || c == '@' || c == '[').collect();
    let Some(i) = tokens.iter().position(|t| matches!(*t, "fable" | "mythos" | "haiku" | "opus" | "sonnet")) else {
        return false;
    };
    // Version digits follow the family; a long numeric token is a date, not a version.
    let nums: Vec<u32> = tokens[i + 1..]
        .iter()
        .map_while(|t| if t.len() <= 2 { t.parse().ok() } else { None })
        .collect();
    let version = (nums.first().copied(), nums.get(1).copied().unwrap_or(0));
    match tokens[i] {
        "fable" | "mythos" => nums.first().is_some_and(|m| *m >= 5),
        "haiku" => version >= (Some(5), 5),
        _ => version >= (Some(4), 7),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextFigures {
    /// Exact: input + cache write + cache read of the last main-thread response.
    pub used: u64,
    /// The auto-compact window the buffer and Free are measured against.
    pub window: u64,
    pub buffer: u64,
    /// `window - buffer - used`, never negative.
    pub free: u64,
    /// `used / window` as 0..=100.
    pub percent_used: f64,
}

/// Figures from `usage` (deduped, file order). Sidechain records are ignored. `None` until
/// the main thread has a response.
#[cfg(test)]
pub fn context_figures(usage: &[UsageRecord], window: ContextWindow) -> Option<ContextFigures> {
    let last = usage.iter().rev().find(|u| !u.sidechain)?;
    Some(figures_for(last.context_total(), window))
}

pub fn figures_for(used: u64, window: ContextWindow) -> ContextFigures {
    let w = window.compact_window;
    let free = w.saturating_sub(AUTOCOMPACT_BUFFER).saturating_sub(used);
    let percent_used = if w == 0 { 0.0 } else { (used as f64 / w as f64 * 100.0).clamp(0.0, 100.0) };
    ContextFigures { used, window: w, buffer: AUTOCOMPACT_BUFFER, free, percent_used }
}

#[cfg(test)]
pub(crate) fn usage(id: &str, sidechain: bool, input: u64, w5: u64, w1: u64, read: u64) -> UsageRecord {
    UsageRecord {
        message_id: id.into(),
        model: "claude-opus-5-5".into(),
        input,
        output: 1,
        cache_write_5m: w5,
        cache_write_1h: w1,
        cache_write_estimated: false,
        cache_read: read,
        speed: None,
        inference_geo: None,
        web_search_requests: 0,
        sidechain,
        agent_id: sidechain.then(|| "A".into()),
        timestamp: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn used_is_last_main_thread_usage_ignoring_sidechain() {
        let u = vec![
            usage("1", false, 2, 100, 50, 1000),
            usage("2", false, 3, 0, 20, 5000),
            usage("3", true, 999, 999, 999, 999),
        ];
        let f = context_figures(&u, ContextWindow::from_size(WINDOW_200K)).unwrap();
        assert_eq!(f.used, 3 + 20 + 5000);
        assert!(context_figures(&u[2..], ContextWindow::from_size(WINDOW_200K)).is_none());
        assert!(context_figures(&[], ContextWindow::from_size(WINDOW_200K)).is_none());
    }

    #[test]
    fn window_200k_models() {
        for m in ["claude-sonnet-4-5-20250929", "claude-opus-4-1", "claude-3-5-sonnet-20241022", "claude-haiku-4-5", "", "unknown"] {
            assert_eq!(context_window(m, None, None), ContextWindow { size: 200_000, compact_window: 200_000 }, "{m}");
        }
    }

    #[test]
    fn window_1m_models_without_status_line_size() {
        for m in ["claude-opus-5-5", "claude-sonnet-4-7", "claude-fable-5-1", "claude-mythos-5", "claude-haiku-5-5", "claude-opus-4-7-20260101"] {
            assert_eq!(context_window(m, None, None), ContextWindow { size: 1_000_000, compact_window: 400_000 }, "{m}");
        }
        // 4.6 needs the [1m] variant: from the settings model string.
        assert_eq!(context_window("claude-opus-4-6", None, None).size, 200_000);
        assert_eq!(context_window("claude-opus-4-6", None, Some("opus[1m]")).size, 1_000_000);
        assert_eq!(context_window("claude-sonnet-4-6", None, Some("sonnet")).size, 200_000);
    }

    #[test]
    fn status_line_size_wins_when_known() {
        assert_eq!(context_window("claude-opus-4-6", Some(1_000_000), None).compact_window, 400_000);
        assert_eq!(context_window("claude-opus-5-5", Some(200_000), Some("opus[1m]")).size, 200_000);
        // Zero means unknown.
        assert_eq!(context_window("claude-opus-5-5", Some(0), None).size, 1_000_000);
    }

    #[test]
    fn free_and_percent_are_correct_and_never_negative() {
        let w = ContextWindow::from_size(WINDOW_200K);
        let f = figures_for(50_000, w);
        assert_eq!((f.window, f.buffer, f.free), (200_000, 33_000, 117_000));
        assert!((f.percent_used - 25.0).abs() < 1e-9);
        // 1M model: measured against the 400K compact window.
        let f = figures_for(100_000, ContextWindow::from_size(WINDOW_1M));
        assert_eq!((f.window, f.free), (400_000, 267_000));
        // Past the compaction line: Free is 0, % capped at 100.
        let f = figures_for(190_000, w);
        assert_eq!(f.free, 0);
        let f = figures_for(500_000, w);
        assert_eq!((f.free, f.percent_used), (0, 100.0));
        let f = figures_for(0, w);
        assert_eq!((f.free, f.percent_used), (167_000, 0.0));
    }
}
