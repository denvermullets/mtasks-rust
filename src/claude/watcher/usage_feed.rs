//! The Usage feed inside the watcher: looks at the Usage file's modified time
//! on the watcher's own clock and reads it only when it changed (ADR 0006).
//! Costs per poll: two or three `stat`s; a file read only on change.

use super::WatcherConfig;
use crate::claude::usage::reading::{
    parse_account, parse_usage_file, Account, FileContent, Reading, UsageState,
};
use crate::claude::usage::{script_path, usage_file_path};
use super::gauges::ContextHints;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// `~/.claude.json` is large and rewritten by Claude Code all day, while the
/// plan in it almost never changes: read it at most this often.
const ACCOUNT_REREAD: Duration = Duration::from_secs(60);

/// A file's change marker: modified time (epoch ns) and size.
type Stamp = (u128, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((modified.as_nanos(), meta.len()))
}

pub struct UsageFeed {
    /// What the app was last told (it starts out assuming "not set up").
    emitted: UsageState,
    file_stamp: Option<Stamp>,
    /// The stamp of the file as last parsed successfully.
    good_stamp: Option<Stamp>,
    content: Option<FileContent>,
    account_stamp: Option<Stamp>,
    account: Account,
    account_read_at: Option<Duration>,
    /// `<claude home>/settings.json`, read only when its stamp changes.
    settings_stamp: Option<Stamp>,
    settings_model: Option<Arc<str>>,
}

impl UsageFeed {
    pub fn new() -> Self {
        UsageFeed {
            emitted: UsageState::NotSetUp,
            file_stamp: None,
            good_stamp: None,
            content: None,
            account_stamp: None,
            account: Account::Unknown,
            account_read_at: None,
            settings_stamp: None,
            settings_model: None,
        }
    }

    /// The new state if it differs from the last one reported.
    pub fn poll(&mut self, config: &WatcherConfig, now: Duration) -> Option<UsageState> {
        self.refresh_file(config);
        self.refresh_settings(config);
        self.refresh_account(config, now);
        let state = self.state(config);
        if state == self.emitted {
            return None;
        }
        self.emitted = state.clone();
        Some(state)
    }

    /// The model's context window as the status line last reported it.
    pub fn context_window_size(&self) -> Option<u64> {
        match &self.content {
            Some(FileContent::NoPlan { context_window_size })
            | Some(FileContent::Windows { context_window_size, .. }) => *context_window_size,
            None => None,
        }
    }

    /// What sizes a model's context window besides its name.
    pub fn context_hints(&self) -> ContextHints {
        ContextHints { window_size: self.context_window_size(), settings_model: self.settings_model.clone() }
    }

    /// The user's Claude Code `model` setting; the file is read only when
    /// its stamp changed (a `stat` per poll otherwise).
    fn refresh_settings(&mut self, config: &WatcherConfig) {
        let path = config.claude_home.join("settings.json");
        let now = stamp(&path);
        if now == self.settings_stamp {
            return;
        }
        self.settings_stamp = now;
        self.settings_model = now
            .and_then(|_| std::fs::read_to_string(&path).ok())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(Arc::from));
    }

    /// Reads the Usage file only when its stamp changed.
    fn refresh_file(&mut self, config: &WatcherConfig) {
        let path = usage_file_path(&config.app_data);
        let now = stamp(&path);
        if now == self.file_stamp {
            return;
        }
        self.file_stamp = now;
        match now {
            None => {
                self.content = None;
                self.good_stamp = None;
            }
            Some(_) => {
                // An unreadable or torn file keeps the last good content.
                if let Some(content) = std::fs::read_to_string(&path).ok().and_then(|t| parse_usage_file(&t)) {
                    self.content = Some(content);
                    self.good_stamp = now;
                }
            }
        }
    }

    fn refresh_account(&mut self, config: &WatcherConfig, now: Duration) {
        let current = stamp(&config.claude_json);
        if current == self.account_stamp && self.account_read_at.is_some() {
            return;
        }
        if self.account_read_at.is_some_and(|at| now.saturating_sub(at) < ACCOUNT_REREAD) {
            return;
        }
        self.account_stamp = current;
        self.account_read_at = Some(now);
        self.account = match std::fs::read_to_string(&config.claude_json) {
            Ok(text) => parse_account(&text),
            Err(_) => Account::Unknown,
        };
    }

    fn state(&self, config: &WatcherConfig) -> UsageState {
        if !script_path(&config.app_data).is_file() {
            return UsageState::NotSetUp;
        }
        if self.account == Account::NoAccount {
            return UsageState::NoPlan;
        }
        match (&self.content, self.good_stamp) {
            (Some(FileContent::NoPlan { .. }), _) => UsageState::NoPlan,
            (Some(FileContent::Windows { five_hour, seven_day, context_window_size }), Some((modified_ns, _))) => {
                let read_at_ms = (modified_ns / 1_000_000) as i64;
                UsageState::Reading {
                    plan: match &self.account {
                        Account::Plan(label) => label.clone(),
                        _ => None,
                    },
                    reading: Reading {
                        five_hour: *five_hour,
                        seven_day: *seven_day,
                        context_window_size: *context_window_size,
                        read_at_ms,
                    },
                }
            }
            _ => UsageState::Waiting,
        }
    }
}
