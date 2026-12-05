//! Compact time-in-bucket format for Terminal rows.

use std::time::Duration;

/// Under this many seconds a Terminal reads `now`.
const NOW_SECS: u64 = 5;

/// How long a Terminal has been in its bucket, largest unit only:
/// `now`, `45s`, `2m`, `1h`, `3d`.
pub fn compact_age(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        _ if s < NOW_SECS => "now".to_string(),
        _ if s < 60 => format!("{s}s"),
        _ if s < 3600 => format!("{}m", s / 60),
        _ if s < 86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(secs: u64) -> String {
        compact_age(Duration::from_secs(secs))
    }

    #[test]
    fn boundaries() {
        assert_eq!(f(0), "now");
        assert_eq!(f(4), "now");
        assert_eq!(f(5), "5s");
        assert_eq!(f(45), "45s");
        assert_eq!(f(59), "59s");
        assert_eq!(f(60), "1m");
        assert_eq!(f(119), "1m");
        assert_eq!(f(3599), "59m");
        assert_eq!(f(3600), "1h");
        assert_eq!(f(86_399), "23h");
        assert_eq!(f(86_400), "1d");
        assert_eq!(f(3 * 86_400 + 5), "3d");
    }

    #[test]
    fn sub_second_is_now() {
        assert_eq!(compact_age(Duration::from_millis(4999)), "now");
    }
}
