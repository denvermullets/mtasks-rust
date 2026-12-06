//! Reading the account's Usage: the Usage file's content and the plan label.
//! Pure parsing here; the watcher decides when to look (mtime gated).
//!
//! Never reads the login token, the Keychain or the OAuth usage endpoint, and
//! never runs `claude`. The only part of `~/.claude.json` used is the
//! non-secret `oauthAccount` plan fields.

use serde_json::Value;

/// One rate-limit window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// 0-100.
    pub used_percentage: f64,
    /// Epoch seconds.
    pub resets_at: Option<i64>,
}

/// A reading from a Claude session's status line.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    /// The model's context window in tokens, when the status line reported it.
    pub context_window_size: Option<u64>,
    /// When the reading was written (the Usage file's modified time), epoch
    /// milliseconds. The newest write from any session is the one on disk.
    pub read_at_ms: i64,
}

/// What the bottom bar should say about Usage.
#[derive(Debug, Clone, PartialEq)]
pub enum UsageState {
    /// The Usage script isn't installed ("Set up Usage").
    NotSetUp,
    /// Installed, but no reading yet ("Usage appears after Claude's next reply").
    Waiting,
    /// An account without plan windows ("No plan usage").
    NoPlan,
    /// Numbers, with the plan label (e.g. "Max 20x") when known.
    Reading { plan: Option<String>, reading: Reading },
}

/// What the Usage file says.
#[derive(Debug, Clone, PartialEq)]
pub enum FileContent {
    NoPlan { context_window_size: Option<u64> },
    Windows { five_hour: Option<Window>, seven_day: Option<Window>, context_window_size: Option<u64> },
}

fn window(value: Option<&Value>) -> Option<Window> {
    let obj = value?.as_object()?;
    let used = obj.get("used_percentage")?.as_f64()?;
    Some(Window {
        used_percentage: used,
        resets_at: obj.get("resets_at").and_then(Value::as_i64),
    })
}

/// Parses the Usage file. `None` when it isn't a JSON object (torn or foreign).
pub fn parse_usage_file(text: &str) -> Option<FileContent> {
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let limits = obj.get("rate_limits").and_then(Value::as_object);
    let five_hour = window(limits.and_then(|l| l.get("five_hour")));
    let seven_day = window(limits.and_then(|l| l.get("seven_day")));
    let context_window_size = obj.get("context_window_size").and_then(Value::as_u64);
    if five_hour.is_none() && seven_day.is_none() {
        return Some(FileContent::NoPlan { context_window_size });
    }
    Some(FileContent::Windows { five_hour, seven_day, context_window_size })
}

/// What `~/.claude.json` says about the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    /// Couldn't tell (file missing or unreadable).
    Unknown,
    /// Readable, but no `oauthAccount`: an API key or a logged-out Claude Code.
    NoAccount,
    /// Signed in; the plan label when the fields give one.
    Plan(Option<String>),
}

/// The plan from `~/.claude.json`'s text. Only the `oauthAccount` plan fields
/// are looked at.
pub fn parse_account(text: &str) -> Account {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Account::Unknown;
    };
    let Some(account) = value.get("oauthAccount").and_then(Value::as_object) else {
        return Account::NoAccount;
    };
    let field = |key: &str| account.get(key).and_then(Value::as_str).unwrap_or("");
    Account::Plan(plan_label(
        field("organizationType"),
        field("organizationRateLimitTier"),
        field("planDisplayName"),
    ))
}

/// "Max 20x", "Pro", "Team"... from `organizationType` ("claude_max"),
/// `organizationRateLimitTier` ("default_claude_max_20x") and, failing those,
/// `planDisplayName`.
pub fn plan_label(org_type: &str, tier: &str, display_name: &str) -> Option<String> {
    let ty = org_type.to_ascii_lowercase();
    let label = if ty.contains("max") {
        let multiplier = tier
            .rsplit('_')
            .next()
            .filter(|m| m.ends_with('x') && m[..m.len() - 1].chars().all(|c| c.is_ascii_digit()) && m.len() > 1);
        match multiplier {
            Some(m) => format!("Max {m}"),
            None => "Max".to_string(),
        }
    } else if ty.contains("pro") {
        "Pro".to_string()
    } else if ty.contains("enterprise") {
        "Enterprise".to_string()
    } else if ty.contains("team") {
        "Team".to_string()
    } else if !display_name.is_empty() {
        display_name.to_string()
    } else {
        return None;
    };
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_both_windows() {
        let text = r#"{"rate_limits":{"five_hour":{"used_percentage":42.5,"resets_at":1796559000},
            "seven_day":{"used_percentage":13,"resets_at":1797000000}},"extra":1}"#;
        match parse_usage_file(text) {
            Some(FileContent::Windows { five_hour: Some(f), seven_day: Some(s), .. }) => {
                assert_eq!((f.used_percentage, f.resets_at), (42.5, Some(1796559000)));
                assert_eq!((s.used_percentage, s.resets_at), (13.0, Some(1797000000)));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn one_window_may_be_missing() {
        let text = r#"{"rate_limits":{"five_hour":{"used_percentage":1}}}"#;
        assert!(matches!(
            parse_usage_file(text),
            Some(FileContent::Windows { five_hour: Some(Window { resets_at: None, .. }), seven_day: None, .. })
        ));
    }

    #[test]
    fn no_rate_limits_means_no_plan() {
        for text in ["{}", r#"{"rate_limits":null}"#, r#"{"rate_limits":{}}"#, r#"{"rate_limits":{"five_hour":{}}}"#] {
            assert_eq!(parse_usage_file(text), Some(FileContent::NoPlan { context_window_size: None }), "{text}");
        }
    }

    #[test]
    fn the_context_window_size_is_read_with_or_without_plan_usage() {
        let with = r#"{"rate_limits":{"five_hour":{"used_percentage":1}},"context_window_size":200000}"#;
        assert!(matches!(
            parse_usage_file(with),
            Some(FileContent::Windows { context_window_size: Some(200000), .. })
        ));
        assert_eq!(
            parse_usage_file(r#"{"rate_limits":null,"context_window_size":1000000}"#),
            Some(FileContent::NoPlan { context_window_size: Some(1000000) })
        );
        assert!(matches!(
            parse_usage_file(r#"{"rate_limits":{"five_hour":{"used_percentage":1}},"context_window_size":null}"#),
            Some(FileContent::Windows { context_window_size: None, .. })
        ));
    }

    #[test]
    fn a_torn_file_is_not_a_reading() {
        assert_eq!(parse_usage_file("{\"rate_li"), None);
        assert_eq!(parse_usage_file("[1]"), None);
        assert_eq!(parse_usage_file("nope"), None);
    }

    #[test]
    fn plan_labels() {
        assert_eq!(plan_label("claude_max", "default_claude_max_20x", "Ultra").as_deref(), Some("Max 20x"));
        assert_eq!(plan_label("claude_max", "default_claude_max_5x", "").as_deref(), Some("Max 5x"));
        assert_eq!(plan_label("claude_max", "default_claude_max", "").as_deref(), Some("Max"));
        assert_eq!(plan_label("claude_pro", "default_claude_pro", "Pro").as_deref(), Some("Pro"));
        assert_eq!(plan_label("claude_team", "", "").as_deref(), Some("Team"));
        assert_eq!(plan_label("claude_enterprise", "", "").as_deref(), Some("Enterprise"));
        assert_eq!(plan_label("", "", "Ultra").as_deref(), Some("Ultra"));
        assert_eq!(plan_label("", "", ""), None);
    }

    #[test]
    fn account_from_claude_json() {
        let signed_in = r#"{"numStartups":3,"oauthAccount":{"organizationType":"claude_max",
            "organizationRateLimitTier":"default_claude_max_20x","planDisplayName":"Ultra"}}"#;
        assert_eq!(parse_account(signed_in), Account::Plan(Some("Max 20x".into())));
        assert_eq!(parse_account(r#"{"numStartups":3}"#), Account::NoAccount);
        assert_eq!(parse_account("not json"), Account::Unknown);
    }
}
