//! Whether Claude Code still keeps a session's transcript file, and for how
//! much longer. Claude Code sweeps files older than `cleanupPeriodDays`
//! (default 30) from its settings; the age is the file's modified time.
//!
//! Does file I/O: call it off the UI thread. The Claude home folder is a
//! parameter so tests never read the real `~/.claude`.

use std::path::{Path, PathBuf};

use super::watcher::transcript_path;

/// Claude Code's default sweep period.
pub const DEFAULT_CLEANUP_DAYS: u32 = 30;
const DAY_MS: i64 = 86_400_000;

/// What the archive knows about a session's transcript file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// The file exists; whole days until Claude Code sweeps it (0 = due).
    Until { days_left: u32 },
    /// The file is gone.
    Gone,
}

/// `~/.claude`, as the watcher resolves it.
pub fn default_claude_home() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".claude")
}

/// `cleanupPeriodDays` from `<claude_home>/settings.json`, or the default
/// when the file, the key or a positive whole number is missing.
pub fn cleanup_period_days(claude_home: &Path) -> u32 {
    std::fs::read_to_string(claude_home.join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|v| v.get("cleanupPeriodDays").and_then(|d| d.as_u64()))
        .filter(|d| (1..=u32::MAX as u64).contains(d))
        .map_or(DEFAULT_CLEANUP_DAYS, |d| d as u32)
}

/// Days left for a file last modified at `modified_ms`.
pub fn days_left(modified_ms: i64, now_ms: i64, period_days: u32) -> u32 {
    let remaining = modified_ms + period_days as i64 * DAY_MS - now_ms;
    if remaining <= 0 {
        0
    } else {
        ((remaining + DAY_MS - 1) / DAY_MS) as u32
    }
}

/// Looks for the session's transcript under `claude_home`.
pub fn check(claude_home: &Path, cwd: Option<&str>, session_id: &str, now_ms: i64) -> Kept {
    match transcript_path::resolve(claude_home, cwd, session_id) {
        None => Kept::Gone,
        Some(path) => {
            let modified = transcript_path::modified_ms(Some(&path)).unwrap_or(now_ms);
            Kept::Until { days_left: days_left(modified, now_ms, cleanup_period_days(claude_home)) }
        }
    }
}

/// The line for the detail and a pinned pane when the file is gone.
pub const GONE_TEXT: &str = "No longer kept by Claude Code: the usage above is all the archive keeps";

/// What to say beside Open Transcript.
pub fn days_text(days_left: u32) -> String {
    match days_left {
        0 => "Claude Code will remove it soon".to_string(),
        1 => "Claude Code keeps it 1 more day".to_string(),
        n => format!("Claude Code keeps it {n} more days"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mtasks-kept-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("projects/-x")).unwrap();
        dir
    }

    #[test]
    fn the_period_defaults_to_30_and_reads_the_settings_file() {
        let h = home("period");
        assert_eq!(cleanup_period_days(&h), 30);
        std::fs::write(h.join("settings.json"), r#"{"cleanupPeriodDays": 7}"#).unwrap();
        assert_eq!(cleanup_period_days(&h), 7);
        std::fs::write(h.join("settings.json"), r#"{"cleanupPeriodDays": "soon"}"#).unwrap();
        assert_eq!(cleanup_period_days(&h), 30);
        std::fs::write(h.join("settings.json"), "not json").unwrap();
        assert_eq!(cleanup_period_days(&h), 30);
    }

    #[test]
    fn days_left_rounds_up_and_bottoms_out_at_zero() {
        let now = 100 * DAY_MS;
        assert_eq!(days_left(now, now, 30), 30);
        assert_eq!(days_left(now - 10 * DAY_MS - 1, now, 30), 20);
        assert_eq!(days_left(now - 29 * DAY_MS - 1000, now, 30), 1);
        assert_eq!(days_left(now - 40 * DAY_MS, now, 30), 0);
    }

    #[test]
    fn a_missing_file_is_gone_and_a_present_one_has_days_left() {
        let h = home("check");
        assert_eq!(check(&h, None, "abc", 0), Kept::Gone);
        std::fs::write(h.join("projects/-x/abc.jsonl"), "{}\n").unwrap();
        std::fs::write(h.join("settings.json"), r#"{"cleanupPeriodDays": 10}"#).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        assert_eq!(check(&h, Some("/x"), "abc", now), Kept::Until { days_left: 10 });
        assert_eq!(check(&h, None, "abc", now + 4 * DAY_MS), Kept::Until { days_left: 6 });
    }

    #[test]
    fn the_texts() {
        assert!(days_text(12).contains("12 more days"));
        assert!(days_text(1).contains("1 more day"));
        assert!(GONE_TEXT.starts_with("No longer kept by Claude Code"));
    }
}
