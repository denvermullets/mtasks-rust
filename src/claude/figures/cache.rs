//! Cache figures (pure): hit %, per-type token totals with estimated cost, and (JRST-703)
//! the events that explain cache misses. Fed deduped usage records (dedupe by `message.id`
//! happens upstream in the transcript reader); Subagent (sidechain) records are ignored.

use crate::claude::price::cost::{message_cost_parts, UsageRecord as CostRecord};
use chrono::{DateTime, Duration, Utc};

use crate::claude::figures::estimate::CompactionEvent;
use crate::claude::transcript::reader::UsageRecord;

/// Tokens of one type and their estimated cost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TypeTotal {
    pub tokens: u64,
    /// Estimated USD at API rates. Only meaningful when `CacheFigures::cost_available()`.
    pub usd: f64,
}

/// Running Cache figures for one session's main thread.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CacheFigures {
    pub cache_read: TypeTotal,
    pub write_5m: TypeTotal,
    pub write_1h: TypeTotal,
    pub input: TypeTotal,
    pub output: TypeTotal,
    /// Main-thread messages counted.
    pub messages: u64,
    /// Messages whose model has no price row ("cost unavailable" for the session).
    pub unpriced_turns: u64,
    /// Some contributing cost was an estimate (no TTL breakdown, alias match, fast w/o row).
    pub estimate: bool,
}

impl CacheFigures {
    /// Fold in one deduped usage record; sidechain records are skipped.
    pub fn add(&mut self, u: &UsageRecord) {
        if u.sidechain {
            return;
        }
        self.messages += 1;
        self.cache_read.tokens += u.cache_read;
        self.write_5m.tokens += u.cache_write_5m;
        self.write_1h.tokens += u.cache_write_1h;
        self.input.tokens += u.input;
        self.output.tokens += u.output;
        match message_cost_parts(&CostRecord::from(u)) {
            Some(p) => {
                self.cache_read.usd += p.cache_read;
                self.write_5m.usd += p.cache_write_5m;
                self.write_1h.usd += p.cache_write_1h;
                self.input.usd += p.input;
                self.output.usd += p.output;
                self.estimate |= p.estimate || p.aliased;
            }
            None => self.unpriced_turns += 1,
        }
    }

    /// cache read / (cache read + cache writes + input), in percent (0..=100). `None`
    /// when there is nothing in the denominator yet.
    pub fn hit_percent(&self) -> Option<f64> {
        let denom = self.cache_read.tokens + self.write_5m.tokens + self.write_1h.tokens + self.input.tokens;
        (denom > 0).then(|| self.cache_read.tokens as f64 * 100.0 / denom as f64)
    }

    /// False when any turn had an unknown model: show "cost unavailable", not a partial sum.
    pub fn cost_available(&self) -> bool {
        self.unpriced_turns == 0
    }

    /// Per-type cost, `None` when unavailable.
    pub fn cost_of(&self, t: TypeTotal) -> Option<f64> {
        self.cost_available().then_some(t.usd)
    }

    /// Sum of the five per-type costs (web searches excluded), `None` when unavailable.
    pub fn total_usd(&self) -> Option<f64> {
        self.cost_available()
            .then(|| self.cache_read.usd + self.write_5m.usd + self.write_1h.usd + self.input.usd + self.output.usd)
    }
}

/// Cache figures over a list of deduped usage records in file order.
#[cfg(test)]
pub fn cache_figures(usage: &[UsageRecord]) -> CacheFigures {
    let mut f = CacheFigures::default();
    for u in usage {
        f.add(u);
    }
    f
}

/// A cache write at least this big counts as "large" (incremental turns write far less).
pub const LARGE_WRITE_TOKENS: u64 = 10_000;
/// Cache TTLs by write type.
pub const TTL_5M: Duration = Duration::seconds(5 * 60);
pub const TTL_1H: Duration = Duration::seconds(60 * 60);

/// Why the cache missed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheEventKind {
    /// A large write after a gap longer than the cache TTL: the cache expired while idle.
    RewriteAfterIdle { gap: Duration, ttl: Duration },
    /// The first write after a compaction: the old prefix was dropped.
    DropAfterCompaction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheEvent {
    pub kind: CacheEventKind,
    /// Timestamp of the writing message.
    pub time: Option<DateTime<Utc>>,
    /// Tokens written (5m + 1h).
    pub tokens: u64,
}

/// Cache-miss events over a list of deduped usage records in file order (Subagent records
/// ignored) and the session's compactions. Gaps are between consecutive main-thread
/// messages' timestamps; a missing or backwards timestamp never makes an event. A message
/// that follows a compaction reports only the drop, not also an idle rewrite.
pub fn cache_events(usage: &[UsageRecord], compactions: &[CompactionEvent]) -> Vec<CacheEvent> {
    let mut events = Vec::new();
    let mut prev_time: Option<DateTime<Utc>> = None;
    // Compactions not yet matched to a following write.
    let mut pending: Vec<DateTime<Utc>> = compactions.iter().filter_map(|c| c.time).collect();
    for u in usage.iter().filter(|u| !u.sidechain) {
        let tokens = u.cache_write_5m + u.cache_write_1h;
        let mut explained = false;
        if tokens > 0 {
            if let Some(t) = u.timestamp {
                let before = pending.len();
                pending.retain(|c| *c >= t);
                if pending.len() < before {
                    events.push(CacheEvent { kind: CacheEventKind::DropAfterCompaction, time: u.timestamp, tokens });
                    explained = true;
                }
            }
        }
        if !explained && tokens >= LARGE_WRITE_TOKENS {
            if let (Some(prev), Some(now)) = (prev_time, u.timestamp) {
                let ttl = if u.cache_write_1h >= u.cache_write_5m { TTL_1H } else { TTL_5M };
                let gap = now - prev;
                if gap > ttl {
                    events.push(CacheEvent {
                        kind: CacheEventKind::RewriteAfterIdle { gap, ttl },
                        time: u.timestamp,
                        tokens,
                    });
                }
            }
        }
        if u.timestamp.is_some() {
            prev_time = u.timestamp;
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn rec(model: &str, input: u64, output: u64, w5: u64, w1h: u64, read: u64) -> UsageRecord {
        UsageRecord {
            message_id: format!("m{input}-{output}-{w5}-{read}"),
            model: model.into(),
            input,
            output,
            cache_write_5m: w5,
            cache_write_1h: w1h,
            cache_write_estimated: false,
            cache_read: read,
            speed: None,
            inference_geo: None,
            web_search_requests: 0,
            sidechain: false,
            agent_id: None,
            timestamp: None,
        }
    }

    const OPUS: &str = "claude-opus-5-5"; // 4 in / 20 out / 5 w5 / 8 w1h / 0.20 read per MTok

    #[test]
    fn hit_percent_matches_hand_worked_value() {
        // read 700 / (700 + writes 100+100 + input 100) = 700/1000 = 70%
        let u = vec![rec(OPUS, 40, 9, 100, 0, 300), rec(OPUS, 60, 9, 0, 100, 400)];
        let f = cache_figures(&u);
        assert!(close(f.hit_percent().unwrap(), 70.0));
        assert_eq!(f.messages, 2);
    }

    #[test]
    fn empty_has_no_hit_percent() {
        assert_eq!(cache_figures(&[]).hit_percent(), None);
    }

    #[test]
    fn sidechain_records_are_excluded() {
        let mut sub = rec(OPUS, 1000, 1000, 1000, 0, 0);
        sub.sidechain = true;
        let u = vec![rec(OPUS, 0, 5, 0, 0, 100), sub];
        let f = cache_figures(&u);
        assert!(close(f.hit_percent().unwrap(), 100.0));
        assert_eq!((f.messages, f.input.tokens, f.write_5m.tokens), (1, 0, 0));
    }

    #[test]
    fn per_type_cost_uses_the_price_row() {
        // 1M of each type on opus 5.5.
        let f = cache_figures(&[rec(OPUS, 1_000_000, 1_000_000, 1_000_000, 1_000_000, 1_000_000)]);
        assert!(close(f.input.usd, 4.0));
        assert!(close(f.output.usd, 20.0));
        assert!(close(f.write_5m.usd, 5.0));
        assert!(close(f.write_1h.usd, 8.0));
        assert!(close(f.cache_read.usd, 0.20));
        assert!(close(f.total_usd().unwrap(), 37.2));
        assert_eq!(f.cache_read.tokens, 1_000_000);
    }

    #[test]
    fn per_type_costs_sum_to_message_cost() {
        let u = rec("claude-haiku-5-5", 50_000, 1_000, 30_000, 30_000, 10_000); // > 100K: high tier
        let f = cache_figures(std::slice::from_ref(&u));
        let whole = crate::claude::price::cost::message_cost(&CostRecord::from(&u)).usd().unwrap();
        assert!(close(f.total_usd().unwrap(), whole));
    }

    #[test]
    fn unknown_model_makes_cost_unavailable() {
        let f = cache_figures(&[rec(OPUS, 10, 10, 0, 0, 0), rec("gpt-9", 10, 10, 0, 0, 0)]);
        assert!(!f.cost_available());
        assert_eq!(f.unpriced_turns, 1);
        assert_eq!(f.total_usd(), None);
        assert_eq!(f.cost_of(f.input), None);
        // Tokens and hit % still work.
        assert_eq!(f.input.tokens, 20);
    }

    #[test]
    fn missing_cache_breakdown_is_an_estimate() {
        let mut u = rec(OPUS, 0, 0, 1_000_000, 0, 0);
        u.cache_write_estimated = true;
        let f = cache_figures(&[u]);
        assert!(f.estimate);
        assert!(close(f.write_5m.usd, 5.0));
        assert!(!cache_figures(&[rec(OPUS, 1, 1, 1, 0, 1)]).estimate);
    }

    #[test]
    fn conversion_maps_fields() {
        let mut u = rec(OPUS, 1, 2, 3, 4, 5);
        u.speed = Some("fast".into());
        u.web_search_requests = 2;
        let c = CostRecord::from(&u);
        assert_eq!(
            (c.input_tokens, c.output_tokens, c.cache_creation_input_tokens, c.cache_read_input_tokens),
            (1, 2, 7, 5)
        );
        assert_eq!((c.cache_5m_tokens, c.cache_1h_tokens), (Some(3), Some(4)));
        assert_eq!((c.speed.as_deref(), c.web_search_requests), (Some("fast"), 2));
        u.cache_write_estimated = true;
        let c = CostRecord::from(&u);
        assert_eq!((c.cache_5m_tokens, c.cache_1h_tokens), (None, None));
    }

    fn at(ts: &str, mut u: UsageRecord) -> UsageRecord {
        u.timestamp = Some(ts.parse().unwrap());
        u
    }

    fn compaction(ts: &str) -> CompactionEvent {
        CompactionEvent { time: Some(ts.parse().unwrap()), before: Some(900), after: Some(100) }
    }

    #[test]
    fn large_write_after_ttl_gap_is_a_rewrite_after_idle() {
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 200, 0, 50_000)),
            at("2026-12-01T10:07:00Z", rec(OPUS, 5, 5, 60_000, 0, 0)),
        ];
        let e = cache_events(&u, &[]);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].tokens, 60_000);
        assert_eq!(e[0].time, Some("2026-12-01T10:07:00Z".parse().unwrap()));
        assert_eq!(e[0].kind, CacheEventKind::RewriteAfterIdle { gap: Duration::minutes(7), ttl: TTL_5M });
    }

    #[test]
    fn one_hour_writes_use_the_one_hour_ttl() {
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 0, 200, 50_000)),
            // 30m gap: expired for 5m, not for 1h.
            at("2026-12-01T10:30:00Z", rec(OPUS, 5, 5, 0, 60_000, 0)),
            // 90m gap: expired.
            at("2026-12-01T12:00:00Z", rec(OPUS, 5, 5, 0, 60_000, 0)),
        ];
        let e = cache_events(&u, &[]);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, CacheEventKind::RewriteAfterIdle { gap: Duration::minutes(90), ttl: TTL_1H });
    }

    #[test]
    fn small_write_after_a_gap_is_not_an_event() {
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 200, 0, 50_000)),
            at("2026-12-01T11:00:00Z", rec(OPUS, 5, 5, 300, 0, 50_000)),
        ];
        assert!(cache_events(&u, &[]).is_empty());
    }

    #[test]
    fn write_after_a_compaction_is_a_drop_after_compaction() {
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 200, 0, 50_000)),
            at("2026-12-01T10:02:00Z", rec(OPUS, 5, 5, 400, 0, 0)),
            at("2026-12-01T10:03:00Z", rec(OPUS, 5, 5, 300, 0, 400)),
        ];
        let e = cache_events(&u, &[compaction("2026-12-01T10:01:00Z")]);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, CacheEventKind::DropAfterCompaction);
        assert_eq!((e[0].tokens, e[0].time), (400, Some("2026-12-01T10:02:00Z".parse().unwrap())));
    }

    #[test]
    fn post_compaction_big_write_after_idle_reports_only_the_drop() {
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 200, 0, 50_000)),
            at("2026-12-01T11:00:00Z", rec(OPUS, 5, 5, 80_000, 0, 0)),
        ];
        let e = cache_events(&u, &[compaction("2026-12-01T10:30:00Z")]);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, CacheEventKind::DropAfterCompaction);
    }

    #[test]
    fn ordinary_incremental_writes_yield_no_events() {
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 1_200, 0, 50_000)),
            at("2026-12-01T10:01:00Z", rec(OPUS, 5, 5, 900, 0, 51_200)),
            at("2026-12-01T10:02:00Z", rec(OPUS, 5, 5, 2_500, 0, 52_100)),
        ];
        assert!(cache_events(&u, &[]).is_empty());
    }

    #[test]
    fn sidechain_and_untimed_records_make_no_events() {
        let mut sub = at("2026-12-01T12:00:00Z", rec(OPUS, 5, 5, 90_000, 0, 0));
        sub.sidechain = true;
        let u = vec![
            at("2026-12-01T10:00:00Z", rec(OPUS, 5, 5, 200, 0, 50_000)),
            sub,
            rec(OPUS, 5, 5, 90_000, 0, 0), // no timestamp
        ];
        assert!(cache_events(&u, &[]).is_empty());
    }
}
