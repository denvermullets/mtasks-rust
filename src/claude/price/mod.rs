//! Bundled per-model price table and model-id resolution (project 348).
//!
//! Pure: no I/O, no clock. Prices are USD per million tokens (Claude API,
//! standard speed), seeded from JRST-660 and updated per Release. There is
//! no runtime fetch and no manifest field.

pub mod cost;

/// Rates in USD per MTok.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
}

impl Rates {
    pub const ZERO: Rates = r(0.0, 0.0, 0.0, 0.0, 0.0);
}

const fn r(input: f64, output: f64, w5: f64, w1h: f64, read: f64) -> Rates {
    Rates {
        input,
        output,
        cache_write_5m: w5,
        cache_write_1h: w1h,
        cache_read: read,
    }
}

/// One model row. `version` is (major, minor) and orders rows within a family.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceRow {
    /// Canonical id, e.g. `claude-opus-5-5`.
    pub id: &'static str,
    /// Family alias, e.g. `opus`.
    pub family: &'static str,
    pub version: (u32, u32),
    pub rates: Rates,
    /// Haiku 5.5 only: rates once the prompt exceeds `TIER_THRESHOLD_TOKENS`.
    pub high_tier: Option<Rates>,
    /// Fast-mode rates (`usage.speed` = "fast"), where the model has them.
    pub fast: Option<Rates>,
}

/// Prompt tokens (input + cache write + cache read) above which `high_tier` applies.
pub const TIER_THRESHOLD_TOKENS: u64 = 100_000;

const fn row(id: &'static str, family: &'static str, version: (u32, u32), rates: Rates) -> PriceRow {
    PriceRow {
        id,
        family,
        version,
        rates,
        high_tier: None,
        fast: None,
    }
}

const fn with_fast(mut p: PriceRow, fast: Rates) -> PriceRow {
    p.fast = Some(fast);
    p
}

// Shared rate cards.
const FABLE_5_2: Rates = r(8.0, 40.0, 10.0, 16.0, 0.20);
const FABLE_5_1: Rates = r(10.0, 50.0, 12.5, 20.0, 0.25);
const FABLE_5: Rates = r(10.0, 50.0, 12.5, 20.0, 1.00);
const OPUS_5_5: Rates = r(4.0, 20.0, 5.0, 8.0, 0.20);
const OPUS_5: Rates = r(5.0, 25.0, 6.25, 10.0, 0.50);
const OPUS_4_1: Rates = r(15.0, 75.0, 18.75, 30.0, 1.50);
const SONNET_5_5: Rates = r(2.0, 10.0, 2.5, 4.0, 0.10);
const SONNET_5: Rates = r(2.0, 10.0, 2.5, 4.0, 0.20);
const SONNET_4: Rates = r(3.0, 15.0, 3.75, 6.0, 0.30);
const HAIKU_5_5_LOW: Rates = r(0.10, 0.50, 0.125, 0.20, 0.01);
const HAIKU_5_5_HIGH: Rates = r(0.50, 2.50, 0.625, 1.00, 0.05);
const HAIKU_4_5: Rates = r(1.0, 5.0, 1.25, 2.0, 0.10);

// Fast mode bills 2x the standard card (Opus 5.5 $8/$40, Opus 5 $10/$50,
// Fable/Mythos 5.2 $16/$80). The 2x on the cache columns is inferred from the
// stated input/output rows; JRST-660 lists only input/output.
const OPUS_5_5_FAST: Rates = r(8.0, 40.0, 10.0, 16.0, 0.40);
const OPUS_5_FAST: Rates = r(10.0, 50.0, 12.5, 20.0, 1.00);
const FABLE_5_2_FAST: Rates = r(16.0, 80.0, 20.0, 32.0, 0.40);

/// The bundled table. Fable and Mythos share a rate card per version.
pub static PRICE_TABLE: &[PriceRow] = &[
    with_fast(row("claude-fable-5-2", "fable", (5, 2), FABLE_5_2), FABLE_5_2_FAST),
    row("claude-fable-5-1", "fable", (5, 1), FABLE_5_1),
    row("claude-fable-5", "fable", (5, 0), FABLE_5),
    with_fast(row("claude-mythos-5-2", "mythos", (5, 2), FABLE_5_2), FABLE_5_2_FAST),
    row("claude-mythos-5-1", "mythos", (5, 1), FABLE_5_1),
    row("claude-mythos-5", "mythos", (5, 0), FABLE_5),
    with_fast(row("claude-opus-5-5", "opus", (5, 5), OPUS_5_5), OPUS_5_5_FAST),
    with_fast(row("claude-opus-5", "opus", (5, 0), OPUS_5), OPUS_5_FAST),
    row("claude-opus-4-8", "opus", (4, 8), OPUS_5),
    row("claude-opus-4-7", "opus", (4, 7), OPUS_5),
    row("claude-opus-4-6", "opus", (4, 6), OPUS_5),
    row("claude-opus-4-5", "opus", (4, 5), OPUS_5),
    row("claude-opus-4-1", "opus", (4, 1), OPUS_4_1),
    row("claude-opus-4", "opus", (4, 0), OPUS_4_1),
    row("claude-sonnet-5-5", "sonnet", (5, 5), SONNET_5_5),
    row("claude-sonnet-5", "sonnet", (5, 0), SONNET_5),
    row("claude-sonnet-4-6", "sonnet", (4, 6), SONNET_4),
    row("claude-sonnet-4-5", "sonnet", (4, 5), SONNET_4),
    row("claude-sonnet-4", "sonnet", (4, 0), SONNET_4),
    PriceRow {
        high_tier: Some(HAIKU_5_5_HIGH),
        ..row("claude-haiku-5-5", "haiku", (5, 5), HAIKU_5_5_LOW)
    },
    row("claude-haiku-4-5", "haiku", (4, 5), HAIKU_4_5),
];

/// How a model id was matched to a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    /// Normalised id equals a row id.
    Exact,
    /// A row id is a segment prefix of the id (e.g. a future variant suffix).
    Prefix,
    /// A bare family alias (`sonnet`) mapped to that family's newest row.
    Alias,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resolution {
    Priced {
        row: &'static PriceRow,
        kind: MatchKind,
    },
    /// `<synthetic>` placeholder messages: always zero cost.
    Synthetic,
    Unknown,
}

impl Resolution {
    /// True when the row came from a bare alias (flagged in the UI).
    pub fn is_aliased(&self) -> bool {
        matches!(
            self,
            Resolution::Priced {
                kind: MatchKind::Alias,
                ..
            }
        )
    }
}

/// Reduce a raw transcript model id to a canonical-looking key: drops a
/// provider prefix (`anthropic.`, `us.anthropic.`, `vertex_ai/`...), `[1m]`,
/// `@date`, Bedrock `-v1:0` and a `-YYYYMMDD` date.
pub fn normalize(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(i) = s.find("claude-") {
        s.drain(..i);
    }
    if let Some(i) = s.find('[') {
        s.truncate(i);
    }
    if let Some(i) = s.find('@') {
        s.truncate(i);
    }
    // Bedrock version suffix: `-v1:0`, `-v2`.
    if let Some(i) = s.rfind("-v") {
        let tail = &s[i + 2..];
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit() || c == ':') {
            s.truncate(i);
        }
    }
    if let Some(i) = s.rfind('-') {
        let tail = &s[i + 1..];
        if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) {
            s.truncate(i);
        }
    }
    s
}

fn newest_of_family(family: &str) -> Option<&'static PriceRow> {
    PRICE_TABLE
        .iter()
        .filter(|p| p.family == family)
        .max_by_key(|p| p.version)
}

/// Resolve a transcript model id: normalise, exact match, longest
/// family+version prefix, bare alias to the family's newest row, else unknown.
pub fn resolve(model_id: &str) -> Resolution {
    if model_id.trim() == "<synthetic>" {
        return Resolution::Synthetic;
    }
    let key = normalize(model_id);
    if let Some(row) = PRICE_TABLE.iter().find(|p| p.id == key) {
        return Resolution::Priced {
            row,
            kind: MatchKind::Exact,
        };
    }
    let prefixed = PRICE_TABLE
        .iter()
        .filter(|p| key.len() > p.id.len() && key.starts_with(p.id) && key.as_bytes()[p.id.len()] == b'-')
        .max_by_key(|p| p.id.len());
    if let Some(row) = prefixed {
        return Resolution::Priced {
            row,
            kind: MatchKind::Prefix,
        };
    }
    let alias = key.strip_prefix("claude-").unwrap_or(&key);
    if let Some(row) = newest_of_family(alias) {
        return Resolution::Priced {
            row,
            kind: MatchKind::Alias,
        };
    }
    Resolution::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_of(res: Resolution) -> &'static str {
        match res {
            Resolution::Priced { row, .. } => row.id,
            other => panic!("not priced: {other:?}"),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn check_card(label: &str, x: &Rates) {
        assert!(close(x.cache_write_5m, x.input * 1.25), "{label} 5m");
        assert!(close(x.cache_write_1h, x.input * 2.0), "{label} 1h");
    }

    #[test]
    fn every_row_has_standard_cache_write_multipliers() {
        for p in PRICE_TABLE {
            check_card(p.id, &p.rates);
            if let Some(h) = &p.high_tier {
                check_card(p.id, h);
            }
            if let Some(f) = &p.fast {
                check_card(p.id, f);
            }
        }
    }

    #[test]
    fn seeded_values_match_research() {
        let Resolution::Priced { row, .. } = resolve("claude-sonnet-5-5") else {
            panic!()
        };
        assert_eq!(row.rates, r(2.0, 10.0, 2.5, 4.0, 0.10));
        let Resolution::Priced { row, .. } = resolve("claude-haiku-5-5") else {
            panic!()
        };
        assert_eq!(row.high_tier, Some(r(0.5, 2.5, 0.625, 1.0, 0.05)));
        assert_eq!(id_of(resolve("claude-opus-5-5")), "claude-opus-5-5");
    }

    #[test]
    fn exact_ids_resolve() {
        for p in PRICE_TABLE {
            assert_eq!(
                resolve(p.id),
                Resolution::Priced {
                    row: p,
                    kind: MatchKind::Exact
                }
            );
        }
    }

    #[test]
    fn dated_1m_and_at_date_ids_resolve() {
        assert_eq!(id_of(resolve("claude-haiku-4-5-20251001")), "claude-haiku-4-5");
        assert_eq!(id_of(resolve("claude-opus-4-20250514")), "claude-opus-4");
        assert_eq!(id_of(resolve("claude-sonnet-5-5[1m]")), "claude-sonnet-5-5");
        assert_eq!(id_of(resolve("claude-sonnet-4-5@20250929")), "claude-sonnet-4-5");
        assert_eq!(id_of(resolve("claude-opus-4-1-20250805[1m]")), "claude-opus-4-1");
    }

    #[test]
    fn provider_prefixed_ids_resolve() {
        assert_eq!(
            id_of(resolve("anthropic.claude-sonnet-4-5-20250929-v1:0")),
            "claude-sonnet-4-5"
        );
        assert_eq!(
            id_of(resolve("us.anthropic.claude-opus-4-1-20250805-v1:0")),
            "claude-opus-4-1"
        );
        assert_eq!(
            id_of(resolve("vertex_ai/claude-haiku-4-5@20251001")),
            "claude-haiku-4-5"
        );
    }

    #[test]
    fn longest_prefix_wins_and_is_not_alias() {
        let res = resolve("claude-opus-5-5-preview");
        assert_eq!(id_of(res), "claude-opus-5-5");
        assert!(!res.is_aliased());
        assert!(matches!(
            res,
            Resolution::Priced {
                kind: MatchKind::Prefix,
                ..
            }
        ));
    }

    #[test]
    fn bare_alias_maps_to_newest_of_family_and_is_flagged() {
        let res = resolve("sonnet");
        assert_eq!(id_of(res), "claude-sonnet-5-5");
        assert!(res.is_aliased());
        assert_eq!(id_of(resolve("haiku")), "claude-haiku-5-5");
        assert_eq!(id_of(resolve("opus")), "claude-opus-5-5");
        assert_eq!(id_of(resolve("fable")), "claude-fable-5-2");
        assert!(resolve("Opus").is_aliased());
    }

    #[test]
    fn unknown_ids_are_unknown() {
        assert_eq!(resolve("gpt-4o"), Resolution::Unknown);
        assert_eq!(resolve("claude-newmodel-9"), Resolution::Unknown);
        assert_eq!(resolve(""), Resolution::Unknown);
    }

    #[test]
    fn synthetic_is_zero_cost_not_unknown() {
        assert_eq!(resolve("<synthetic>"), Resolution::Synthetic);
    }
}
