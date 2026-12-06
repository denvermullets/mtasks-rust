//! Number and time formatting for the Session archive.

/// Token counts: `842`, `12k`, `3.4M`, `1.25B`.
pub fn tokens(x: u64) -> String {
    let f = x as f64;
    if f >= 1e9 {
        format!("{:.2}B", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.1}M", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.0}k", f / 1e3)
    } else {
        x.to_string()
    }
}

/// Estimated dollars, always marked approximate: `~$0.42`, `~$128`.
pub fn cost(usd: f64) -> String {
    if usd >= 100.0 {
        format!("~${usd:.0}")
    } else {
        format!("~${usd:.2}")
    }
}

/// `45m`, `2h 05m`.
pub fn duration(secs: i64) -> String {
    let min = (secs.max(0) + 30) / 60;
    if min >= 60 {
        format!("{}h {:02}m", min / 60, min % 60)
    } else {
        format!("{min}m")
    }
}

/// Short model name: `claude-opus-4-5-20251101` -> `opus-4-5`.
pub fn model(id: &str) -> String {
    let s = id.strip_prefix("claude-").unwrap_or(id);
    match s.rsplit_once('-') {
        Some((head, tail)) if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) => head.to_string(),
        _ => s.to_string(),
    }
}

/// Last path component of a folder; `""` is "No folder".
pub fn folder(path: &str) -> String {
    if path.is_empty() {
        return "No folder".to_string();
    }
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tokens_and_cost() {
        assert_eq!(tokens(842), "842");
        assert_eq!(tokens(12_400), "12k");
        assert_eq!(tokens(3_400_000), "3.4M");
        assert_eq!(cost(0.424), "~$0.42");
        assert_eq!(cost(128.4), "~$128");
    }

    #[test]
    fn formats_names_and_durations() {
        assert_eq!(model("claude-opus-4-5-20251101"), "opus-4-5");
        assert_eq!(model("claude-sonnet-5"), "sonnet-5");
        assert_eq!(folder("/Users/me/dev/app"), "app");
        assert_eq!(folder(""), "No folder");
        assert_eq!(duration(45 * 60), "45m");
        assert_eq!(duration(125 * 60), "2h 05m");
    }
}
