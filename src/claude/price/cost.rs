//! Per-message estimated cost at API rates (pure). One call per deduped
//! usage record (dedupe by `message.id` happens upstream).

use super::{resolve, MatchKind, Rates, Resolution, TIER_THRESHOLD_TOKENS};

/// USD per web search request (`server_tool_use.web_search_requests`).
pub const WEB_SEARCH_USD: f64 = 0.01;
/// Multiplier for `inference_geo` "us".
pub const US_GEO_MULTIPLIER: f64 = 1.1;

/// The usage fields cost needs, from one deduped assistant message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageRecord {
    pub model: String,
    pub input_tokens: u64,
    /// Thinking tokens are already inside this.
    pub output_tokens: u64,
    /// `cache_creation_input_tokens` (total of both TTLs).
    pub cache_creation_input_tokens: u64,
    /// `cache_creation.ephemeral_5m_input_tokens`; `None` with `cache_1h` also
    /// `None` means the record has no breakdown.
    pub cache_5m_tokens: Option<u64>,
    pub cache_1h_tokens: Option<u64>,
    pub cache_read_input_tokens: u64,
    /// `usage.speed`, e.g. "fast".
    pub speed: Option<String>,
    /// `usage.inference_geo`, e.g. "us".
    pub inference_geo: Option<String>,
    pub web_search_requests: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cost {
    Priced {
        usd: f64,
        /// Approximate: no cache TTL breakdown, or fast mode without a fast row.
        estimate: bool,
        /// Model came from a bare alias.
        aliased: bool,
    },
    /// Unknown model: "cost unavailable"; counts as an unpriced turn.
    Unavailable,
}

impl Cost {
    pub fn usd(&self) -> Option<f64> {
        match self {
            Cost::Priced { usd, .. } => Some(*usd),
            Cost::Unavailable => None,
        }
    }
}

fn dollars(r: &Rates, input: u64, w5: u64, w1h: u64, read: u64, output: u64) -> f64 {
    (input as f64 * r.input
        + w5 as f64 * r.cache_write_5m
        + w1h as f64 * r.cache_write_1h
        + read as f64 * r.cache_read
        + output as f64 * r.output)
        / 1e6
}

/// Estimated cost of one usage record.
pub fn message_cost(u: &UsageRecord) -> Cost {
    let (row, kind) = match resolve(&u.model) {
        Resolution::Synthetic => {
            return Cost::Priced {
                usd: 0.0,
                estimate: false,
                aliased: false,
            }
        }
        Resolution::Unknown => return Cost::Unavailable,
        Resolution::Priced { row, kind } => (row, kind),
    };

    let (w5, w1h, mut estimate) = match (u.cache_5m_tokens, u.cache_1h_tokens) {
        (None, None) => (u.cache_creation_input_tokens, 0, u.cache_creation_input_tokens > 0),
        (a, b) => (a.unwrap_or(0), b.unwrap_or(0), false),
    };

    let prompt = u.input_tokens + w5 + w1h + u.cache_read_input_tokens;
    let mut rates = match row.high_tier {
        Some(high) if prompt > TIER_THRESHOLD_TOKENS => high,
        _ => row.rates,
    };
    if u.speed.as_deref() == Some("fast") {
        match row.fast {
            Some(fast) => rates = fast,
            None => estimate = true,
        }
    }

    let mut usd = dollars(&rates, u.input_tokens, w5, w1h, u.cache_read_input_tokens, u.output_tokens);
    if u.inference_geo.as_deref() == Some("us") {
        usd *= US_GEO_MULTIPLIER;
    }
    usd += u.web_search_requests as f64 * WEB_SEARCH_USD;

    Cost::Priced {
        usd,
        estimate,
        aliased: kind == MatchKind::Alias,
    }
}

/// Running total over many messages (a session or a Subagent).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostTotal {
    pub usd: f64,
    /// Turns whose model had no price row.
    pub unpriced_turns: u64,
    /// Any contributing turn was an estimate or alias-priced.
    pub estimate: bool,
}

impl CostTotal {
    pub fn add(&mut self, c: Cost) {
        match c {
            Cost::Priced {
                usd,
                estimate,
                aliased,
            } => {
                self.usd += usd;
                self.estimate |= estimate || aliased;
            }
            Cost::Unavailable => self.unpriced_turns += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn rec(model: &str) -> UsageRecord {
        UsageRecord {
            model: model.into(),
            cache_5m_tokens: Some(0),
            cache_1h_tokens: Some(0),
            ..Default::default()
        }
    }

    fn priced(c: Cost) -> (f64, bool, bool) {
        match c {
            Cost::Priced {
                usd,
                estimate,
                aliased,
            } => (usd, estimate, aliased),
            Cost::Unavailable => panic!("unavailable"),
        }
    }

    #[test]
    fn sonnet_5_5_hand_worked() {
        // 1000 in, 2000 out, 10000 w5, 5000 w1h, 100000 read at 2/10/2.5/4/0.10:
        // 0.002 + 0.02 + 0.025 + 0.02 + 0.01 = 0.077
        let u = UsageRecord {
            input_tokens: 1000,
            output_tokens: 2000,
            cache_creation_input_tokens: 15000,
            cache_5m_tokens: Some(10000),
            cache_1h_tokens: Some(5000),
            cache_read_input_tokens: 100_000,
            ..rec("claude-sonnet-5-5")
        };
        let (usd, est, aliased) = priced(message_cost(&u));
        assert!(close(usd, 0.077), "{usd}");
        assert!(!est && !aliased);
    }

    #[test]
    fn opus_5_5_and_opus_4_1_hand_worked() {
        // Opus 5.5: 1M in -> $4, 1M out -> $20, 1M read -> $0.20
        let u = UsageRecord {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_input_tokens: 1_000_000,
            ..rec("claude-opus-5-5")
        };
        assert!(close(priced(message_cost(&u)).0, 24.20));
        // Opus 4.1: 1M w5 -> 18.75, 1M w1h -> 30
        let u = UsageRecord {
            cache_5m_tokens: Some(1_000_000),
            cache_1h_tokens: Some(1_000_000),
            cache_creation_input_tokens: 2_000_000,
            ..rec("claude-opus-4-1-20250805")
        };
        assert!(close(priced(message_cost(&u)).0, 48.75));
    }

    #[test]
    fn haiku_5_5_tier_switches_exactly_above_100k() {
        let at = UsageRecord {
            input_tokens: 60_000,
            cache_read_input_tokens: 40_000,
            output_tokens: 1_000_000,
            ..rec("claude-haiku-5-5")
        };
        // 100_000 prompt: low tier. 60k*0.10 + 40k*0.01 + 1M*0.50 = 0.006+0.0004+0.5
        assert!(close(priced(message_cost(&at)).0, 0.5064));
        let over = UsageRecord {
            cache_read_input_tokens: 40_001,
            ..at.clone()
        };
        // high tier: 60k*0.5 + 40001*0.05 + 1M*2.5
        assert!(close(priced(message_cost(&over)).0, 0.03 + 0.00200005 + 2.5));
    }

    #[test]
    fn haiku_tier_counts_cache_writes_in_prompt() {
        let u = UsageRecord {
            input_tokens: 1,
            cache_creation_input_tokens: 100_000,
            cache_5m_tokens: Some(100_000),
            ..rec("claude-haiku-5-5")
        };
        // 100_001 prompt -> high: 1*0.5 + 100000*0.625 per MTok
        assert!(close(priced(message_cost(&u)).0, (0.5 + 62_500.0) / 1e6));
    }

    #[test]
    fn modifiers_apply() {
        let base = UsageRecord {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            ..rec("claude-opus-5-5")
        };
        assert!(close(priced(message_cost(&base)).0, 24.0));
        let us = UsageRecord {
            inference_geo: Some("us".into()),
            ..base.clone()
        };
        assert!(close(priced(message_cost(&us)).0, 26.4));
        let fast = UsageRecord {
            speed: Some("fast".into()),
            ..base.clone()
        };
        let (usd, est, _) = priced(message_cost(&fast));
        assert!(close(usd, 48.0) && !est); // $8 + $40
        let searches = UsageRecord {
            web_search_requests: 3,
            ..base.clone()
        };
        assert!(close(priced(message_cost(&searches)).0, 24.03));
        // stacking: (fast 48) * 1.1 + 0.02
        let all = UsageRecord {
            speed: Some("fast".into()),
            inference_geo: Some("us".into()),
            web_search_requests: 2,
            ..base
        };
        assert!(close(priced(message_cost(&all)).0, 48.0 * 1.1 + 0.02));
    }

    #[test]
    fn fast_without_fast_row_uses_standard_and_flags_estimate() {
        let u = UsageRecord {
            input_tokens: 1_000_000,
            speed: Some("fast".into()),
            ..rec("claude-sonnet-5-5")
        };
        let (usd, est, _) = priced(message_cost(&u));
        assert!(close(usd, 2.0) && est);
    }

    #[test]
    fn missing_cache_creation_counts_5m_and_flags_estimate() {
        let u = UsageRecord {
            model: "claude-sonnet-5-5".into(),
            cache_creation_input_tokens: 1_000_000,
            ..Default::default()
        };
        let (usd, est, _) = priced(message_cost(&u));
        assert!(close(usd, 2.5) && est);
        // No writes at all and no breakdown: nothing to estimate.
        let none = UsageRecord {
            model: "claude-sonnet-5-5".into(),
            input_tokens: 1_000_000,
            ..Default::default()
        };
        assert!(!priced(message_cost(&none)).1);
    }

    #[test]
    fn unknown_unavailable_and_counted_synthetic_zero() {
        let u = UsageRecord {
            input_tokens: 5,
            ..rec("claude-mystery-9")
        };
        assert_eq!(message_cost(&u), Cost::Unavailable);
        let s = UsageRecord {
            input_tokens: 5,
            output_tokens: 5,
            ..rec("<synthetic>")
        };
        assert_eq!(priced(message_cost(&s)).0, 0.0);

        let mut t = CostTotal::default();
        t.add(message_cost(&u));
        t.add(message_cost(&s));
        t.add(message_cost(&UsageRecord {
            input_tokens: 1_000_000,
            ..rec("claude-sonnet-5-5")
        }));
        assert_eq!(t.unpriced_turns, 1);
        assert!(close(t.usd, 2.0));
    }

    #[test]
    fn alias_model_is_flagged() {
        let u = UsageRecord {
            input_tokens: 1_000_000,
            ..rec("sonnet")
        };
        let (usd, _, aliased) = priced(message_cost(&u));
        assert!(aliased && close(usd, 2.0));
    }
}
