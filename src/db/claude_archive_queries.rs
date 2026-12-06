//! Read queries behind the Session archive view: range, period, totals and
//! the chart series. Pure reads over the `claude_*` tables in
//! [`super::claude_archive`]; nothing here writes and nothing is enqueued.
//!
//! Cost is never stored. Every figure is priced at read time with
//! `claude::price::cost::message_cost`, one call per stored hourly bucket, so
//! a price-table fix reprices all past sessions with no migration. Models
//! with no price row are never counted as zero: their tokens land in
//! [`Usage::unpriced_tokens`] and their ids in [`Usage::unpriced_models`].
//!
//! All queries take one [`ArchiveQuery`]. Buckets are stored in UTC hours;
//! `tz_offset_secs` shifts them to local days.

// The Session archive view tickets are the callers; until they land, only
// tests use these.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashSet};

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Utc};
use rusqlite::{params_from_iter, types::Value, Connection, Result};

use crate::claude::price::cost::{message_cost, Cost, CostTotal, UsageRecord};

/// How a priced bucket becomes a [`Cost`]. Production code passes
/// `&message_cost`; tests pass another to show history reprices.
pub type Pricer<'a> = &'a dyn Fn(&UsageRecord) -> Cost;

const TS: &str = "%Y-%m-%dT%H:%M:%SZ";

/// The range picker. 7d and 30d chart daily, 90d and All weekly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Days7,
    #[default]
    Days30,
    Days90,
    All,
}

impl Range {
    /// Days back from today, inclusive of today; `None` for All.
    pub fn days(self) -> Option<i64> {
        match self {
            Range::Days7 => Some(7),
            Range::Days30 => Some(30),
            Range::Days90 => Some(90),
            Range::All => None,
        }
    }

    pub fn is_weekly(self) -> bool {
        matches!(self, Range::Days90 | Range::All)
    }
}

/// A picked chart bar. Narrows totals, breakdowns and the session list (the
/// chart series itself always shows the whole range so the bar stays visible).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// One local day.
    Day(NaiveDate),
    /// The local Monday-to-Sunday week containing this date.
    Week(NaiveDate),
}

/// What the chart's stacked segments are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Split {
    /// Main thread vs Subagents (default).
    #[default]
    SessionVsSubagent,
    /// One segment per model id.
    Model,
    /// One segment per session folder.
    Folder,
}

/// The one input every archive query takes.
#[derive(Debug, Clone)]
pub struct ArchiveQuery {
    /// "Now", injected so tests are deterministic.
    pub now: DateTime<Utc>,
    /// Local offset from UTC in seconds, used to cut local days and weeks.
    pub tz_offset_secs: i32,
    pub range: Range,
    pub period: Option<Period>,
    /// Exact session folder (`cwd`); sessions with none are folder `""`.
    pub folder: Option<String>,
    /// Exact model id as stored in the buckets.
    pub model: Option<String>,
    pub split: Split,
    /// Case-insensitive text matched against session titles and first
    /// prompts. Only [`session_list`] reads it.
    pub search: Option<String>,
}

impl ArchiveQuery {
    pub fn new(now: DateTime<Utc>, tz_offset_secs: i32) -> Self {
        Self { now, tz_offset_secs, range: Range::default(), period: None, folder: None, model: None, split: Split::default(), search: None }
    }

    fn off(&self) -> Duration {
        Duration::seconds(self.tz_offset_secs as i64)
    }

    /// Today's local date.
    pub fn local_today(&self) -> NaiveDate {
        (self.now.naive_utc() + self.off()).date()
    }

    fn range_start_day(&self) -> Option<NaiveDate> {
        self.range.days().map(|n| self.local_today() - Duration::days(n - 1))
    }

    fn local_midnight_utc(&self, d: NaiveDate) -> NaiveDateTime {
        d.and_hms_opt(0, 0, 0).unwrap() - self.off()
    }

    /// UTC window `[lo, hi)`; `hi` is `None` for "up to now and beyond".
    fn window(&self, with_period: bool) -> (Option<NaiveDateTime>, Option<NaiveDateTime>) {
        let mut lo = self.range_start_day().map(|d| self.local_midnight_utc(d));
        let mut hi = None;
        if let (true, Some(p)) = (with_period, self.period) {
            let (start, days) = match p {
                Period::Day(d) => (d, 1),
                Period::Week(d) => (monday_of(d), 7),
            };
            let (pl, ph) = (self.local_midnight_utc(start), self.local_midnight_utc(start + Duration::days(days)));
            lo = Some(lo.map_or(pl, |l| l.max(pl)));
            hi = Some(ph);
        }
        (lo, hi)
    }

    fn local_day(&self, hour: NaiveDateTime) -> NaiveDate {
        (hour + self.off()).date()
    }
}

pub fn monday_of(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// One stored hourly bucket joined with its session's folder.
#[derive(Debug, Clone)]
struct Row {
    session_id: String,
    /// `""` for the main thread.
    agent_id: String,
    model: String,
    hour: NaiveDateTime,
    input: i64,
    output: i64,
    cache_write_5m: i64,
    cache_write_1h: i64,
    cache_read: i64,
    requests: i64,
    folder: String,
}

impl Row {
    fn is_subagent(&self) -> bool {
        !self.agent_id.is_empty()
    }

    fn tokens(&self) -> u64 {
        (self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read).max(0) as u64
    }

    fn usage_record(&self) -> UsageRecord {
        let (w5, w1h) = (self.cache_write_5m.max(0) as u64, self.cache_write_1h.max(0) as u64);
        UsageRecord {
            model: self.model.clone(),
            input_tokens: self.input.max(0) as u64,
            output_tokens: self.output.max(0) as u64,
            cache_creation_input_tokens: w5 + w1h,
            cache_5m_tokens: Some(w5),
            cache_1h_tokens: Some(w1h),
            cache_read_input_tokens: self.cache_read.max(0) as u64,
            ..Default::default()
        }
    }
}

fn map_row(r: &rusqlite::Row) -> Result<Row> {
    let hour: String = r.get(3)?;
    Ok(Row {
        session_id: r.get(0)?,
        agent_id: r.get(1)?,
        model: r.get(2)?,
        hour: NaiveDateTime::parse_from_str(&hour, TS).unwrap_or_default(),
        input: r.get(4)?,
        output: r.get(5)?,
        cache_write_5m: r.get(6)?,
        cache_write_1h: r.get(7)?,
        cache_read: r.get(8)?,
        requests: r.get(9)?,
        folder: r.get(10)?,
    })
}

/// Every bucket of one session, ignoring range and filters.
fn load_session(conn: &Connection, session_id: &str) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT b.session_id, b.agent_id, b.model, b.hour, b.input_tokens, b.output_tokens,
                b.cache_write_5m_tokens, b.cache_write_1h_tokens, b.cache_read_tokens, b.requests,
                COALESCE(s.cwd, '')
         FROM claude_token_buckets b LEFT JOIN claude_sessions s ON s.session_id = b.session_id
         WHERE b.session_id = ?1 ORDER BY b.hour",
    )?;
    let rows = stmt.query_map([session_id], map_row)?;
    rows.collect()
}

/// Load every bucket matching the range (and period), folder and model.
fn load(conn: &Connection, q: &ArchiveQuery, with_period: bool) -> Result<Vec<Row>> {
    let mut sql = String::from(
        "SELECT b.session_id, b.agent_id, b.model, b.hour, b.input_tokens, b.output_tokens,
                b.cache_write_5m_tokens, b.cache_write_1h_tokens, b.cache_read_tokens, b.requests,
                COALESCE(s.cwd, '')
         FROM claude_token_buckets b LEFT JOIN claude_sessions s ON s.session_id = b.session_id
         WHERE 1 = 1",
    );
    let mut args: Vec<Value> = Vec::new();
    let (lo, hi) = q.window(with_period);
    if let Some(lo) = lo {
        sql.push_str(" AND b.hour >= ?");
        args.push(lo.format(TS).to_string().into());
    }
    if let Some(hi) = hi {
        sql.push_str(" AND b.hour < ?");
        args.push(hi.format(TS).to_string().into());
    }
    if let Some(f) = &q.folder {
        sql.push_str(" AND COALESCE(s.cwd, '') = ?");
        args.push(f.clone().into());
    }
    if let Some(m) = &q.model {
        sql.push_str(" AND b.model = ?");
        args.push(m.clone().into());
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), map_row)?;
    rows.collect()
}

/// Tokens, estimated cost and what could not be priced, over some buckets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub requests: u64,
    /// Priced dollars plus the estimate flag. `unpriced_turns` counts unpriced
    /// stored buckets, not messages; use `unpriced_tokens` for the amount.
    pub cost: CostTotal,
    /// Tokens of models with no price row (also inside the token fields).
    pub unpriced_tokens: u64,
    pub unpriced_models: BTreeSet<String>,
}

impl Usage {
    /// Input + output + cache writes + cache reads.
    pub fn total_tokens(&self) -> u64 {
        self.input + self.output + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    /// Estimated dollars of the priced part only.
    pub fn usd(&self) -> f64 {
        self.cost.usd
    }

    /// True when some tokens could not be priced (show "cost unavailable").
    pub fn has_unpriced(&self) -> bool {
        self.unpriced_tokens > 0
    }

    fn add(&mut self, r: &Row, price: Pricer) {
        self.input += r.input.max(0) as u64;
        self.output += r.output.max(0) as u64;
        self.cache_write_5m += r.cache_write_5m.max(0) as u64;
        self.cache_write_1h += r.cache_write_1h.max(0) as u64;
        self.cache_read += r.cache_read.max(0) as u64;
        self.requests += r.requests.max(0) as u64;
        let c = price(&r.usage_record());
        if c == Cost::Unavailable {
            self.unpriced_tokens += r.tokens();
            self.unpriced_models.insert(r.model.clone());
        }
        self.cost.add(c);
    }
}

/// Headline numbers for the range (narrowed by period and filters).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    /// Sessions with any tokens in the window.
    pub sessions: usize,
    /// Distinct Subagents with any tokens in the window.
    pub subagents: usize,
    pub usage: Usage,
}

pub fn totals(conn: &Connection, q: &ArchiveQuery) -> Result<Totals> {
    totals_with(conn, q, &message_cost)
}

pub fn totals_with(conn: &Connection, q: &ArchiveQuery, price: Pricer) -> Result<Totals> {
    let rows = load(conn, q, true)?;
    let mut t = Totals::default();
    let mut sessions = HashSet::new();
    let mut subs = HashSet::new();
    for r in &rows {
        sessions.insert(r.session_id.as_str());
        if r.is_subagent() {
            subs.insert((r.session_id.as_str(), r.agent_id.as_str()));
        }
        t.usage.add(r, price);
    }
    t.sessions = sessions.len();
    t.subagents = subs.len();
    Ok(t)
}

/// One chart bar: a local day (daily ranges) or a Monday (weekly ranges).
#[derive(Debug, Clone, PartialEq)]
pub struct ChartBucket {
    pub start: NaiveDate,
    pub total: Usage,
    /// One entry per [`Series::keys`], same order.
    pub parts: Vec<Usage>,
}

/// The chart: zero-filled buckets over the range, stacked by `keys`.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub weekly: bool,
    /// Segment names, biggest first (fixed order for Session vs Subagent).
    pub keys: Vec<String>,
    pub buckets: Vec<ChartBucket>,
}

fn split_key(split: Split, r: &Row) -> String {
    match split {
        Split::SessionVsSubagent => (if r.is_subagent() { "Subagent" } else { "Session" }).to_string(),
        Split::Model => r.model.clone(),
        Split::Folder => r.folder.clone(),
    }
}

pub fn series(conn: &Connection, q: &ArchiveQuery) -> Result<Series> {
    series_with(conn, q, &message_cost)
}

pub fn series_with(conn: &Connection, q: &ArchiveQuery, price: Pricer) -> Result<Series> {
    series_bucketed(conn, q, price, q.range.is_weekly())
}

/// The series with one bucket per local day whatever the range (the
/// calendar heatmap draws days even for 90d and All).
pub fn daily_series(conn: &Connection, q: &ArchiveQuery) -> Result<Series> {
    series_bucketed(conn, q, &message_cost, false)
}

fn series_bucketed(conn: &Connection, q: &ArchiveQuery, price: Pricer, weekly: bool) -> Result<Series> {
    let rows = load(conn, q, false)?;
    let slot = |d: NaiveDate| if weekly { monday_of(d) } else { d };

    let first = match q.range_start_day() {
        Some(d) => Some(slot(d)),
        None => rows.iter().map(|r| slot(q.local_day(r.hour))).min(),
    };
    let Some(first) = first else {
        return Ok(Series { weekly, keys: Vec::new(), buckets: Vec::new() });
    };
    let step = Duration::days(if weekly { 7 } else { 1 });
    let last = slot(q.local_today());

    // Segment order: fixed for Session vs Subagent, else biggest first.
    let mut weight: BTreeMap<String, u64> = BTreeMap::new();
    for r in &rows {
        *weight.entry(split_key(q.split, r)).or_default() += r.tokens();
    }
    let keys: Vec<String> = match q.split {
        Split::SessionVsSubagent => vec!["Session".into(), "Subagent".into()],
        Split::Model | Split::Folder => {
            let mut k: Vec<String> = weight.keys().cloned().collect();
            k.sort_by(|a, b| weight[b].cmp(&weight[a]).then(a.cmp(b)));
            k
        }
    };

    let mut buckets = Vec::new();
    let mut d = first;
    while d <= last {
        buckets.push(ChartBucket { start: d, total: Usage::default(), parts: vec![Usage::default(); keys.len()] });
        d += step;
    }
    for r in &rows {
        let s = slot(q.local_day(r.hour));
        if s < first || s > last {
            continue;
        }
        let i = ((s - first).num_days() / step.num_days()) as usize;
        let k = split_key(q.split, r);
        let Some(ki) = keys.iter().position(|x| *x == k) else { continue };
        buckets[i].total.add(r, price);
        buckets[i].parts[ki].add(r, price);
    }
    Ok(Series { weekly, keys, buckets })
}

/// What a breakdown groups by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakdownBy {
    Model,
    Folder,
}

/// One breakdown bar.
#[derive(Debug, Clone, PartialEq)]
pub struct BreakdownRow {
    /// Model id, or folder path (`""` = sessions with no known folder).
    pub key: String,
    pub sessions: usize,
    pub usage: Usage,
}

/// Totals grouped by model or folder over the window (range, period and
/// filters), biggest first. The rows' usage sums to [`totals`]'s.
pub fn breakdown(conn: &Connection, q: &ArchiveQuery, by: BreakdownBy) -> Result<Vec<BreakdownRow>> {
    breakdown_with(conn, q, by, &message_cost)
}

pub fn breakdown_with(conn: &Connection, q: &ArchiveQuery, by: BreakdownBy, price: Pricer) -> Result<Vec<BreakdownRow>> {
    let rows = load(conn, q, true)?;
    let mut groups: BTreeMap<String, (HashSet<&str>, Usage)> = BTreeMap::new();
    for r in &rows {
        let key = match by {
            BreakdownBy::Model => r.model.clone(),
            BreakdownBy::Folder => r.folder.clone(),
        };
        let g = groups.entry(key).or_default();
        g.0.insert(r.session_id.as_str());
        g.1.add(r, price);
    }
    let mut out: Vec<BreakdownRow> =
        groups.into_iter().map(|(key, (s, usage))| BreakdownRow { key, sessions: s.len(), usage }).collect();
    out.sort_by(|a, b| b.usage.total_tokens().cmp(&a.usage.total_tokens()).then_with(|| a.key.cmp(&b.key)));
    Ok(out)
}

/// Distinct folders and models with tokens in the range (ignoring the
/// folder/model filters and the period), for the filter pickers. Sorted.
pub fn filter_options(conn: &Connection, q: &ArchiveQuery) -> Result<(Vec<String>, Vec<String>)> {
    let mut wide = q.clone();
    wide.folder = None;
    wide.model = None;
    let rows = load(conn, &wide, false)?;
    let folders: BTreeSet<_> = rows.iter().map(|r| r.folder.clone()).collect();
    let models: BTreeSet<_> = rows.iter().map(|r| r.model.clone()).collect();
    Ok((folders.into_iter().collect(), models.into_iter().collect()))
}

/// One row of the session list. Tokens, cost and Subagent count cover only
/// the window (range, period and filters), so the rows sum to [`totals`].
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub session_id: String,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    /// Session folder (`""` when unknown).
    pub folder: String,
    /// ISO start, `None` when the transcript never showed one.
    pub started_at: Option<String>,
    /// Whole seconds from start to end, when both are known.
    pub duration_secs: Option<i64>,
    /// The model with the most tokens on the main thread (any thread when the
    /// main thread has none in the window).
    pub main_model: Option<String>,
    pub subagent_count: usize,
    pub usage: Usage,
}

impl SessionRow {
    /// The title, else the first prompt, else `None`.
    pub fn display_title(&self) -> Option<&str> {
        self.title.as_deref().or(self.first_prompt.as_deref())
    }
}

/// Sessions with tokens in the window, newest start first (unknown start
/// last), narrowed by `q.search` when set.
pub fn session_list(conn: &Connection, q: &ArchiveQuery) -> Result<Vec<SessionRow>> {
    session_list_with(conn, q, &message_cost)
}

pub fn session_list_with(conn: &Connection, q: &ArchiveQuery, price: Pricer) -> Result<Vec<SessionRow>> {
    let rows = load(conn, q, true)?;
    struct Acc<'a> {
        folder: &'a str,
        usage: Usage,
        subs: HashSet<&'a str>,
        main_models: BTreeMap<&'a str, u64>,
        all_models: BTreeMap<&'a str, u64>,
    }
    let mut by_session: BTreeMap<&str, Acc> = BTreeMap::new();
    for r in &rows {
        let a = by_session.entry(r.session_id.as_str()).or_insert_with(|| Acc {
            folder: r.folder.as_str(),
            usage: Usage::default(),
            subs: HashSet::new(),
            main_models: BTreeMap::new(),
            all_models: BTreeMap::new(),
        });
        a.usage.add(r, price);
        *a.all_models.entry(r.model.as_str()).or_default() += r.tokens();
        if r.is_subagent() {
            a.subs.insert(r.agent_id.as_str());
        } else {
            *a.main_models.entry(r.model.as_str()).or_default() += r.tokens();
        }
    }
    let needle = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
    let mut get = conn.prepare(
        "SELECT title, first_prompt, started_at, ended_at FROM claude_sessions WHERE session_id = ?1",
    )?;
    let mut out = Vec::new();
    for (id, a) in by_session {
        let meta: Option<(Option<String>, Option<String>, Option<String>, Option<String>)> =
            optional(get.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))))?;
        let (title, first_prompt, started_at, ended_at) = meta.unwrap_or_default();
        if let Some(n) = &needle {
            let hit = |t: &Option<String>| t.as_deref().is_some_and(|t| t.to_lowercase().contains(n.as_str()));
            if !hit(&title) && !hit(&first_prompt) {
                continue;
            }
        }
        let duration_secs = match (&started_at, &ended_at) {
            (Some(s), Some(e)) => match (DateTime::parse_from_rfc3339(s), DateTime::parse_from_rfc3339(e)) {
                (Ok(s), Ok(e)) => Some((e - s).num_seconds().max(0)),
                _ => None,
            },
            _ => None,
        };
        let models = if a.main_models.is_empty() { &a.all_models } else { &a.main_models };
        // Biggest, ties broken by name for a stable answer.
        let main_model = models
            .iter()
            .max_by(|x, y| x.1.cmp(y.1).then_with(|| y.0.cmp(x.0)))
            .map(|(m, _)| m.to_string());
        out.push(SessionRow {
            session_id: id.to_string(),
            title,
            first_prompt,
            folder: a.folder.to_string(),
            started_at,
            duration_secs,
            main_model,
            subagent_count: a.subs.len(),
            usage: a.usage,
        });
    }
    out.sort_by(|a, b| {
        a.started_at.is_none().cmp(&b.started_at.is_none())
            .then_with(|| b.started_at.cmp(&a.started_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    Ok(out)
}

fn optional<T>(r: Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// One model's tokens by type, over a whole session.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelUsage {
    pub model: String,
    pub usage: Usage,
}

/// A session's detail: its stored meta and its tokens by model and type
/// (all threads together), priced at read time.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionDetail {
    pub session: crate::db::claude_archive::ClaudeSession,
    /// Biggest first.
    pub by_model: Vec<ModelUsage>,
    pub total: Usage,
    /// Subagent tokens by model, biggest first.
    pub subagent_by_model: Vec<ModelUsage>,
    /// One line per Subagent, oldest first.
    pub subagents: Vec<SubagentLine>,
    /// Tokens per hour from the session's start to its end, oldest first.
    pub hourly: Vec<HourPoint>,
}

/// One Subagent of a session.
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentLine {
    pub agent_id: String,
    pub agent_type: Option<String>,
    pub description: Option<String>,
    /// The stored model, else the one with most of its tokens.
    pub model: Option<String>,
    pub duration_secs: Option<i64>,
    pub usage: Usage,
}

/// One hour of a session's tokens (UTC hour start).
#[derive(Debug, Clone, PartialEq)]
pub struct HourPoint {
    pub hour: NaiveDateTime,
    /// The main thread's tokens.
    pub session: u64,
    /// All Subagents' tokens.
    pub subagent: u64,
}

/// Longest hour range zero-filled; a longer session lists only busy hours.
const MAX_FILLED_HOURS: i64 = 400;

fn parse_utc(s: &Option<String>) -> Option<NaiveDateTime> {
    s.as_deref().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Utc).naive_utc())
}

fn floor_hour(t: NaiveDateTime) -> NaiveDateTime {
    t.date().and_hms_opt(t.time().hour(), 0, 0).unwrap_or(t)
}

/// The detail of one session, or `None` when it is neither in
/// `claude_sessions` nor has any buckets.
pub fn session_detail(conn: &Connection, session_id: &str) -> Result<Option<SessionDetail>> {
    session_detail_with(conn, session_id, &message_cost)
}

pub fn session_detail_with(conn: &Connection, session_id: &str, price: Pricer) -> Result<Option<SessionDetail>> {
    let rows = load_session(conn, session_id)?;
    let stored = crate::db::claude_archive::get_session(conn, session_id)?;
    if stored.is_none() && rows.is_empty() {
        return Ok(None);
    }
    let session = stored.unwrap_or_else(|| crate::db::claude_archive::ClaudeSession { session_id: session_id.to_string(), ..Default::default() });
    let mut total = Usage::default();
    let mut models: BTreeMap<String, Usage> = BTreeMap::new();
    for r in &rows {
        total.add(r, price);
        models.entry(r.model.clone()).or_default().add(r, price);
    }
    let ranked = |m: BTreeMap<String, Usage>| {
        let mut v: Vec<ModelUsage> = m.into_iter().map(|(model, usage)| ModelUsage { model, usage }).collect();
        v.sort_by(|a, b| b.usage.total_tokens().cmp(&a.usage.total_tokens()).then_with(|| a.model.cmp(&b.model)));
        v
    };

    // Subagents: stored ones (even with no tokens) plus any seen only in buckets.
    let stored = crate::db::claude_archive::list_subagents(conn, session_id)?;
    let mut sub_models: BTreeMap<String, Usage> = BTreeMap::new();
    let mut lines: BTreeMap<String, SubagentLine> = BTreeMap::new();
    let mut line_models: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for a in &stored {
        let duration_secs = match (parse_utc(&a.started_at), parse_utc(&a.ended_at)) {
            (Some(s), Some(e)) => Some((e - s).num_seconds().max(0)),
            _ => None,
        };
        lines.insert(
            a.agent_id.clone(),
            SubagentLine {
                agent_id: a.agent_id.clone(),
                agent_type: a.agent_type.clone(),
                description: a.description.clone(),
                model: a.model.clone(),
                duration_secs,
                usage: Usage::default(),
            },
        );
    }
    for r in rows.iter().filter(|r| r.is_subagent()) {
        sub_models.entry(r.model.clone()).or_default().add(r, price);
        let line = lines.entry(r.agent_id.clone()).or_insert_with(|| SubagentLine {
            agent_id: r.agent_id.clone(),
            agent_type: None,
            description: None,
            model: None,
            duration_secs: None,
            usage: Usage::default(),
        });
        line.usage.add(r, price);
        *line_models.entry(r.agent_id.clone()).or_default().entry(r.model.clone()).or_default() += r.tokens();
    }
    for (id, line) in lines.iter_mut() {
        if line.model.is_none() {
            line.model = line_models.get(id).and_then(|m| m.iter().max_by(|x, y| x.1.cmp(y.1).then_with(|| y.0.cmp(x.0))).map(|(m, _)| m.clone()));
        }
    }
    let order: BTreeMap<&str, Option<&str>> = stored.iter().map(|a| (a.agent_id.as_str(), a.started_at.as_deref())).collect();
    let mut subagents: Vec<SubagentLine> = lines.values().cloned().collect();
    subagents.sort_by(|a, b| {
        let key = |l: &SubagentLine| order.get(l.agent_id.as_str()).copied().flatten().map(str::to_string);
        key(a).cmp(&key(b)).then_with(|| a.agent_id.cmp(&b.agent_id))
    });

    // Tokens per hour across the session's span.
    let mut per_hour: BTreeMap<NaiveDateTime, (u64, u64)> = BTreeMap::new();
    for r in &rows {
        let e = per_hour.entry(r.hour).or_default();
        if r.is_subagent() {
            e.1 += r.tokens();
        } else {
            e.0 += r.tokens();
        }
    }
    let mut hourly = Vec::new();
    if let (Some(&first_b), Some(&last_b)) = (per_hour.keys().next(), per_hour.keys().next_back()) {
        let lo = parse_utc(&session.started_at).map_or(first_b, floor_hour).min(first_b);
        let hi = parse_utc(&session.ended_at).map_or(last_b, floor_hour).max(last_b);
        if (hi - lo).num_hours() <= MAX_FILLED_HOURS {
            let mut h = lo;
            while h <= hi {
                let (a, b) = per_hour.get(&h).copied().unwrap_or_default();
                hourly.push(HourPoint { hour: h, session: a, subagent: b });
                h += Duration::hours(1);
            }
        } else {
            hourly = per_hour.iter().map(|(h, (a, b))| HourPoint { hour: *h, session: *a, subagent: *b }).collect();
        }
    }
    Ok(Some(SessionDetail { session, by_model: ranked(models), total, subagent_by_model: ranked(sub_models), subagents, hourly }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::claude_archive::{upsert_session, write_batch, ClaudeSession, TokenBucket};
    use crate::db::migrations;

    pub(super) fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    /// Wednesday 2026-12-09 12:00 UTC.
    pub(super) fn now() -> DateTime<Utc> {
        "2026-12-09T12:00:00Z".parse().unwrap()
    }

    pub(super) fn q() -> ArchiveQuery {
        ArchiveQuery::new(now(), 0)
    }

    pub(super) fn bucket(session: &str, agent: Option<&str>, model: &str, hour: &str, input: i64, output: i64) -> TokenBucket {
        TokenBucket {
            session_id: session.into(),
            agent_id: agent.map(String::from),
            model: model.into(),
            hour: hour.into(),
            input_tokens: input,
            output_tokens: output,
            requests: 1,
            ..Default::default()
        }
    }

    pub(super) fn put(c: &mut Connection, b: Vec<TokenBucket>) {
        write_batch(c, &b, &[]).unwrap();
    }

    pub(super) fn session(c: &Connection, id: &str, cwd: &str) {
        upsert_session(c, &ClaudeSession { session_id: id.into(), cwd: Some(cwd.into()), ..Default::default() }).unwrap();
    }

    pub(super) const OPUS: &str = "claude-opus-5-5";

    pub(super) fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn range_keeps_only_buckets_inside_it() {
        let mut c = mem();
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 100, 0),  // today
                bucket("b", None, OPUS, "2026-12-03T10:00:00Z", 10, 0),   // 6 days back: in 7d
                bucket("c", None, OPUS, "2026-12-02T23:00:00Z", 1, 0),    // 7 days back: out of 7d
                bucket("d", None, OPUS, "2026-10-01T10:00:00Z", 1000, 0), // out of 30d
            ],
        );
        let mut qq = q();
        qq.range = Range::Days7;
        let t = totals(&c, &qq).unwrap();
        assert_eq!((t.sessions, t.usage.total_tokens()), (2, 110));
        qq.range = Range::Days30;
        assert_eq!(totals(&c, &qq).unwrap().usage.total_tokens(), 111);
        qq.range = Range::All;
        assert_eq!(totals(&c, &qq).unwrap().usage.total_tokens(), 1111);
    }

    #[test]
    fn local_offset_moves_the_day_boundary() {
        let mut c = mem();
        // 23:00 UTC on the 8th is 01:00 on the 9th at +2h.
        put(&mut c, vec![bucket("a", None, OPUS, "2026-12-08T23:00:00Z", 5, 0)]);
        let mut qq = q();
        qq.range = Range::Days7;
        qq.period = Some(Period::Day(day("2026-12-09")));
        assert_eq!(totals(&c, &qq).unwrap().usage.total_tokens(), 0);
        qq.tz_offset_secs = 2 * 3600;
        assert_eq!(totals(&c, &qq).unwrap().usage.total_tokens(), 5);
    }

    #[test]
    fn a_picked_day_or_week_narrows_totals_but_not_the_chart() {
        let mut c = mem();
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 1, 0),   // Wed
                bucket("b", None, OPUS, "2026-12-07T10:00:00Z", 10, 0),  // Mon same week
                bucket("c", None, OPUS, "2026-12-06T10:00:00Z", 100, 0), // Sun, last week
            ],
        );
        let mut qq = q();
        qq.period = Some(Period::Day(day("2026-12-07")));
        assert_eq!(totals(&c, &qq).unwrap().usage.total_tokens(), 10);
        qq.period = Some(Period::Week(day("2026-12-09"))); // any date in the week
        let t = totals(&c, &qq).unwrap();
        assert_eq!((t.sessions, t.usage.total_tokens()), (2, 11));
        assert_eq!(series(&c, &qq).unwrap().buckets.iter().map(|b| b.total.total_tokens()).sum::<u64>(), 111);
    }

    #[test]
    fn daily_ranges_chart_per_day_and_weekly_ranges_per_monday() {
        let mut c = mem();
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 1, 0),
                bucket("a", None, OPUS, "2026-12-09T11:00:00Z", 2, 0),
                bucket("a", None, OPUS, "2026-12-07T10:00:00Z", 4, 0),
                bucket("a", None, OPUS, "2026-12-01T10:00:00Z", 8, 0),
            ],
        );
        let mut qq = q();
        qq.range = Range::Days7;
        let s = series(&c, &qq).unwrap();
        assert!(!s.weekly);
        assert_eq!(s.buckets.len(), 7);
        assert_eq!(s.buckets[0].start, day("2026-12-03"));
        assert_eq!(s.buckets[6].start, day("2026-12-09"));
        assert_eq!(s.buckets[6].total.total_tokens(), 3);
        assert_eq!(s.buckets[4].total.total_tokens(), 4); // 12-07
        assert_eq!(s.buckets[1].total.total_tokens(), 0); // empty days are zero-filled
        qq.range = Range::Days30;
        assert_eq!(series(&c, &qq).unwrap().buckets.len(), 30);

        qq.range = Range::Days90;
        let s = series(&c, &qq).unwrap();
        assert!(s.weekly);
        assert!(s.buckets.iter().all(|b| b.start.weekday().num_days_from_monday() == 0));
        assert_eq!(s.buckets.last().unwrap().start, day("2026-12-07"));
        assert_eq!(s.buckets.last().unwrap().total.total_tokens(), 7); // Mon + Wed
        assert_eq!(s.buckets[s.buckets.len() - 2].total.total_tokens(), 8); // week of 11-30

        qq.range = Range::All;
        let s = series(&c, &qq).unwrap();
        assert!(s.weekly);
        assert_eq!(s.buckets.first().unwrap().start, day("2026-11-30"));
        assert_eq!(s.buckets.len(), 2);
    }

    #[test]
    fn all_with_no_data_has_no_buckets() {
        let c = mem();
        let mut qq = q();
        qq.range = Range::All;
        assert!(series(&c, &qq).unwrap().buckets.is_empty());
        assert_eq!(totals(&c, &qq).unwrap(), Totals::default());
    }

    #[test]
    fn totals_count_sessions_subagents_and_all_token_kinds() {
        let mut c = mem();
        let mut b = bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 1, 2);
        b.cache_write_5m_tokens = 3;
        b.cache_write_1h_tokens = 4;
        b.cache_read_tokens = 5;
        put(
            &mut c,
            vec![
                b,
                bucket("a", Some("x1"), OPUS, "2026-12-09T10:00:00Z", 10, 0),
                bucket("a", Some("x1"), OPUS, "2026-12-09T11:00:00Z", 10, 0),
                bucket("a", Some("x2"), OPUS, "2026-12-09T10:00:00Z", 10, 0),
                bucket("b", Some("x1"), OPUS, "2026-12-09T10:00:00Z", 10, 0),
            ],
        );
        let t = totals(&c, &q()).unwrap();
        assert_eq!((t.sessions, t.subagents), (2, 3));
        assert_eq!((t.usage.input, t.usage.output, t.usage.cache_write_5m), (41, 2, 3));
        assert_eq!(t.usage.total_tokens(), 41 + 2 + 3 + 4 + 5);
        assert_eq!(t.usage.requests, 5);
    }

    #[test]
    fn cost_is_priced_at_read_time_so_a_price_change_reprices_history() {
        let mut c = mem();
        put(&mut c, vec![bucket("a", None, OPUS, "2026-12-01T10:00:00Z", 1_000_000, 1_000_000)]);
        let t = totals(&c, &q()).unwrap();
        // Opus 5.5: $4 in + $20 out per MTok.
        assert!((t.usage.usd() - 24.0).abs() < 1e-9);
        // The same stored rows under a different price table: no migration.
        let doubled = |u: &UsageRecord| match message_cost(u) {
            Cost::Priced { usd, estimate, aliased } => Cost::Priced { usd: usd * 2.0, estimate, aliased },
            other => other,
        };
        assert!((totals_with(&c, &q(), &doubled).unwrap().usage.usd() - 48.0).abs() < 1e-9);
        // And nothing cost-shaped is stored.
        let cols: Vec<String> = c
            .prepare("SELECT name FROM pragma_table_info('claude_token_buckets')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert!(cols.iter().all(|n| !n.contains("cost") && !n.contains("usd")));
    }

    #[test]
    fn unpriced_models_are_reported_not_counted_as_zero() {
        let mut c = mem();
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 1_000_000, 0),
                bucket("a", None, "claude-mystery-9", "2026-12-09T10:00:00Z", 500, 500),
            ],
        );
        let t = totals(&c, &q()).unwrap();
        assert!((t.usage.usd() - 4.0).abs() < 1e-9);
        assert!(t.usage.has_unpriced());
        assert_eq!(t.usage.unpriced_tokens, 1000);
        assert_eq!(t.usage.unpriced_models.iter().collect::<Vec<_>>(), ["claude-mystery-9"]);
        assert_eq!(t.usage.total_tokens(), 1_001_000); // still counted as tokens
        // It also shows up in the chart bucket it belongs to.
        let s = series(&c, &q()).unwrap();
        assert_eq!(s.buckets.last().unwrap().total.unpriced_tokens, 1000);
    }

    #[test]
    fn session_vs_subagent_series_splits_main_and_subagent_tokens() {
        let mut c = mem();
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 5, 0),
                bucket("a", Some("x"), OPUS, "2026-12-09T10:00:00Z", 7, 0),
            ],
        );
        let s = series(&c, &q()).unwrap();
        assert_eq!(s.keys, ["Session", "Subagent"]);
        let last = s.buckets.last().unwrap();
        assert_eq!((last.parts[0].total_tokens(), last.parts[1].total_tokens()), (5, 7));
        assert_eq!(last.total.total_tokens(), 12);
    }

    #[test]
    fn daily_series_stays_daily_for_weekly_ranges() {
        let mut c = mem();
        put(&mut c, vec![bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 5, 0)]);
        let mut qq = q();
        qq.range = Range::All;
        let s = daily_series(&c, &qq).unwrap();
        assert!(!s.weekly);
        assert_eq!(s.buckets.last().unwrap().total.total_tokens(), 5);
    }

    const HAIKU: &str = "claude-haiku-4-5";

    fn mixed(c: &mut Connection) {
        session(c, "a", "/work/api");
        session(c, "b", "/work/web");
        put(
            c,
            vec![
                bucket("a", None, OPUS, "2026-12-09T10:00:00Z", 100, 0),
                bucket("a", Some("x"), HAIKU, "2026-12-09T10:00:00Z", 30, 0),
                bucket("a", None, OPUS, "2026-12-08T10:00:00Z", 1, 0),
                bucket("b", None, HAIKU, "2026-12-09T10:00:00Z", 10, 0),
                bucket("b", None, OPUS, "2026-12-08T10:00:00Z", 2, 0),
            ],
        );
    }

    fn part_sums(s: &Series) -> Vec<(String, u64)> {
        s.keys
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), s.buckets.iter().map(|b| b.parts[i].total_tokens()).sum()))
            .collect()
    }

    #[test]
    fn model_split_stacks_by_model_biggest_first() {
        let mut c = mem();
        mixed(&mut c);
        let mut qq = q();
        qq.split = Split::Model;
        let s = series(&c, &qq).unwrap();
        assert_eq!(part_sums(&s), [(OPUS.to_string(), 103), (HAIKU.to_string(), 40)]);
        let last = s.buckets.last().unwrap();
        assert_eq!((last.parts[0].total_tokens(), last.parts[1].total_tokens()), (100, 40));
        let prev = &s.buckets[s.buckets.len() - 2];
        assert_eq!((prev.parts[0].total_tokens(), prev.parts[1].total_tokens()), (3, 0));
    }

    #[test]
    fn folder_split_stacks_by_session_folder() {
        let mut c = mem();
        mixed(&mut c);
        put(&mut c, vec![bucket("orphan", None, OPUS, "2026-12-09T10:00:00Z", 5, 0)]);
        let mut qq = q();
        qq.split = Split::Folder;
        let s = series(&c, &qq).unwrap();
        assert_eq!(
            part_sums(&s),
            [("/work/api".to_string(), 131), ("/work/web".to_string(), 12), ("".to_string(), 5)]
        );
    }

    #[test]
    fn session_vs_subagent_split_totals_match_the_other_splits() {
        let mut c = mem();
        mixed(&mut c);
        let mut qq = q();
        let grand = |s: &Series| s.buckets.iter().map(|b| b.total.total_tokens()).sum::<u64>();
        let base = grand(&series(&c, &qq).unwrap());
        for sp in [Split::Model, Split::Folder] {
            qq.split = sp;
            assert_eq!(grand(&series(&c, &qq).unwrap()), base);
        }
        assert_eq!(base, 143);
    }

    #[test]
    fn breakdowns_by_model_and_folder_sum_to_the_totals() {
        let mut c = mem();
        mixed(&mut c);
        let qq = q();
        let t = totals(&c, &qq).unwrap();
        for by in [BreakdownBy::Model, BreakdownBy::Folder] {
            let rows = breakdown(&c, &qq, by).unwrap();
            assert_eq!(rows.iter().map(|r| r.usage.total_tokens()).sum::<u64>(), t.usage.total_tokens());
            let usd: f64 = rows.iter().map(|r| r.usage.usd()).sum();
            assert!((usd - t.usage.usd()).abs() < 1e-9);
        }
        let models = breakdown(&c, &qq, BreakdownBy::Model).unwrap();
        assert_eq!(models.iter().map(|r| (r.key.as_str(), r.sessions)).collect::<Vec<_>>(), [(OPUS, 2), (HAIKU, 2)]);
        let folders = breakdown(&c, &qq, BreakdownBy::Folder).unwrap();
        assert_eq!(folders[0].key, "/work/api");
        assert_eq!(folders[0].usage.total_tokens(), 131);
    }

    #[test]
    fn breakdowns_respect_the_period() {
        let mut c = mem();
        mixed(&mut c);
        let mut qq = q();
        qq.period = Some(Period::Day(day("2026-12-08")));
        let rows = breakdown(&c, &qq, BreakdownBy::Model).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].usage.total_tokens(), 3);
    }

    #[test]
    fn folder_filter_narrows_totals_series_and_breakdowns() {
        let mut c = mem();
        mixed(&mut c);
        let mut qq = q();
        qq.folder = Some("/work/web".into());
        let t = totals(&c, &qq).unwrap();
        assert_eq!((t.sessions, t.usage.total_tokens()), (1, 12));
        let s = series(&c, &qq).unwrap();
        assert_eq!(s.buckets.iter().map(|b| b.total.total_tokens()).sum::<u64>(), 12);
        let rows = breakdown(&c, &qq, BreakdownBy::Model).unwrap();
        assert_eq!(rows.iter().map(|r| r.usage.total_tokens()).sum::<u64>(), 12);
        let rows = breakdown(&c, &qq, BreakdownBy::Folder).unwrap();
        assert_eq!(rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), ["/work/web"]);
    }

    #[test]
    fn model_filter_narrows_totals_series_and_breakdowns() {
        let mut c = mem();
        mixed(&mut c);
        let mut qq = q();
        qq.model = Some(HAIKU.into());
        let t = totals(&c, &qq).unwrap();
        assert_eq!((t.sessions, t.subagents, t.usage.total_tokens()), (2, 1, 40));
        let s = series(&c, &qq).unwrap();
        assert_eq!(s.buckets.iter().map(|b| b.total.total_tokens()).sum::<u64>(), 40);
        let rows = breakdown(&c, &qq, BreakdownBy::Folder).unwrap();
        assert_eq!(rows.iter().map(|r| r.usage.total_tokens()).sum::<u64>(), 40);
        qq.folder = Some("/work/api".into());
        assert_eq!(totals(&c, &qq).unwrap().usage.total_tokens(), 30);
    }

    #[test]
    fn filter_options_list_what_the_range_holds_ignoring_filters() {
        let mut c = mem();
        mixed(&mut c);
        put(&mut c, vec![bucket("a", None, "old-model", "2026-01-01T10:00:00Z", 1, 0)]);
        let mut qq = q();
        qq.folder = Some("/work/web".into());
        let (folders, models) = filter_options(&c, &qq).unwrap();
        assert_eq!(folders, ["/work/api", "/work/web"]);
        assert_eq!(models, [HAIKU, OPUS]);
    }

    fn meta(c: &Connection, id: &str, title: Option<&str>, prompt: Option<&str>, start: &str, end: &str) {
        upsert_session(
            c,
            &ClaudeSession {
                session_id: id.into(),
                cwd: Some(format!("/work/{id}")),
                title: title.map(String::from),
                first_prompt: prompt.map(String::from),
                started_at: Some(start.into()),
                ended_at: Some(end.into()),
                ..Default::default()
            },
        )
        .unwrap();
    }

    fn listed(c: &mut Connection) {
        meta(c, "old", Some("Old work"), Some("do the old thing"), "2026-12-05T09:00:00Z", "2026-12-05T10:30:00Z");
        meta(c, "new", None, Some("Fix the Login bug"), "2026-12-09T09:00:00Z", "2026-12-09T09:00:45Z");
        meta(c, "mid", Some("Refactor billing"), Some("please REFACTOR"), "2026-12-08T09:00:00Z", "2026-12-08T09:10:00Z");
        put(
            c,
            vec![
                bucket("old", None, OPUS, "2026-12-05T09:00:00Z", 10, 0),
                bucket("new", None, OPUS, "2026-12-09T09:00:00Z", 100, 0),
                bucket("new", None, HAIKU, "2026-12-09T09:00:00Z", 500, 0),
                bucket("new", Some("x"), HAIKU, "2026-12-09T09:00:00Z", 5000, 0),
                bucket("new", Some("y"), HAIKU, "2026-12-09T09:00:00Z", 5000, 0),
                bucket("mid", None, OPUS, "2026-12-08T09:00:00Z", 20, 0),
            ],
        );
    }

    #[test]
    fn session_list_is_newest_first_with_every_row_field() {
        let mut c = mem();
        listed(&mut c);
        let list = session_list(&c, &q()).unwrap();
        assert_eq!(list.iter().map(|r| r.session_id.as_str()).collect::<Vec<_>>(), ["new", "mid", "old"]);
        let n = &list[0];
        assert_eq!(n.title, None);
        assert_eq!(n.display_title(), Some("Fix the Login bug"));
        assert_eq!(n.folder, "/work/new");
        assert_eq!(n.started_at.as_deref(), Some("2026-12-09T09:00:00Z"));
        assert_eq!(n.duration_secs, Some(45));
        // Main thread only: Haiku has 500, Opus 100; the Subagents' 10000 do not count.
        assert_eq!(n.main_model.as_deref(), Some(HAIKU));
        assert_eq!(n.subagent_count, 2);
        assert_eq!(n.usage.total_tokens(), 10_600);
        assert!(n.usage.usd() > 0.0);
        assert_eq!(list[1].display_title(), Some("Refactor billing"));
        assert_eq!(list[2].duration_secs, Some(5400));
        assert_eq!(list[2].subagent_count, 0);
        // The rows sum to the totals.
        let t = totals(&c, &q()).unwrap();
        assert_eq!(list.iter().map(|r| r.usage.total_tokens()).sum::<u64>(), t.usage.total_tokens());
    }

    #[test]
    fn unknown_start_sorts_last_and_missing_metadata_is_tolerated() {
        let mut c = mem();
        listed(&mut c);
        put(&mut c, vec![bucket("ghost", None, OPUS, "2026-12-09T10:00:00Z", 1, 0)]);
        let list = session_list(&c, &q()).unwrap();
        let last = list.last().unwrap();
        assert_eq!(last.session_id, "ghost");
        assert_eq!((last.display_title(), last.duration_secs, last.started_at.as_deref()), (None, None, None));
    }

    #[test]
    fn search_matches_title_and_first_prompt_case_insensitively() {
        let mut c = mem();
        listed(&mut c);
        let ids = |s: &str| {
            let mut qq = q();
            qq.search = Some(s.into());
            session_list(&c, &qq).unwrap().into_iter().map(|r| r.session_id).collect::<Vec<_>>()
        };
        assert_eq!(ids("billing"), ["mid"]); // title
        assert_eq!(ids("BILLING"), ["mid"]);
        assert_eq!(ids("login"), ["new"]); // first prompt, mixed-case source
        assert_eq!(ids("refactor"), ["mid"]); // title and prompt: listed once
        assert_eq!(ids("  the old "), ["old"]);
        assert!(ids("nothing like this").is_empty());
        assert_eq!(ids("").len(), 3); // empty search = no search
    }

    #[test]
    fn range_period_and_filters_narrow_the_list() {
        let mut c = mem();
        listed(&mut c);
        let ids = |qq: &ArchiveQuery| {
            session_list(&c, qq).unwrap().into_iter().map(|r| r.session_id).collect::<Vec<_>>()
        };
        let mut qq = q();
        put(&mut c, vec![bucket("ancient", None, OPUS, "2026-09-01T10:00:00Z", 1, 0)]);
        let ids = |qq: &ArchiveQuery| {
            session_list(&c, qq).unwrap().into_iter().map(|r| r.session_id).collect::<Vec<_>>()
        };
        qq.range = Range::Days7;
        assert_eq!(ids(&qq), ["new", "mid", "old"]);
        qq.range = Range::All;
        assert_eq!(ids(&qq), ["new", "mid", "old", "ancient"]);
        qq.range = Range::Days7;
        qq.period = Some(Period::Day(day("2026-12-08")));
        assert_eq!(ids(&qq), ["mid"]);
        qq.period = None;
        qq.folder = Some("/work/old".into());
        assert_eq!(ids(&qq), ["old"]);
        qq.folder = None;
        qq.model = Some(HAIKU.into());
        assert_eq!(ids(&qq), ["new"]);
        let row = &session_list(&c, &qq).unwrap()[0];
        assert_eq!(row.usage.total_tokens(), 10_500); // Opus tokens filtered out
    }

    #[test]
    fn session_detail_prices_tokens_by_model_and_ignores_the_window() {
        let mut c = mem();
        session(&c, "a", "/work/api");
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2020-01-01T10:00:00Z", 5, 1),
                bucket("a", Some("x"), HAIKU, "2020-01-01T11:00:00Z", 7, 0),
                bucket("a", None, "mystery", "2020-01-01T11:00:00Z", 2, 0),
                bucket("b", None, OPUS, "2020-01-01T10:00:00Z", 100, 0),
            ],
        );
        let d = session_detail(&c, "a").unwrap().unwrap();
        assert_eq!(d.session.cwd.as_deref(), Some("/work/api"));
        assert_eq!(d.total.total_tokens(), 15);
        assert_eq!(d.by_model.iter().map(|m| m.model.as_str()).collect::<Vec<_>>(), [HAIKU, OPUS, "mystery"]);
        assert!(d.by_model[2].usage.has_unpriced() && d.total.has_unpriced());
        assert!(session_detail(&c, "nope").unwrap().is_none());
    }

    #[test]
    fn session_detail_has_subagent_lines_and_a_zero_filled_hourly_span() {
        use crate::db::claude_archive::{upsert_session, upsert_subagent, ClaudeSession, ClaudeSubagent};
        let mut c = mem();
        upsert_session(
            &c,
            &ClaudeSession {
                session_id: "a".into(),
                started_at: Some("2026-12-06T10:20:00Z".into()),
                ended_at: Some("2026-12-06T13:05:00Z".into()),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_subagent(
            &c,
            &ClaudeSubagent {
                session_id: "a".into(),
                agent_id: "x".into(),
                agent_type: Some("Explore".into()),
                description: Some("look around".into()),
                started_at: Some("2026-12-06T11:00:00Z".into()),
                ended_at: Some("2026-12-06T11:02:00Z".into()),
                ..Default::default()
            },
        )
        .unwrap();
        put(
            &mut c,
            vec![
                bucket("a", None, OPUS, "2026-12-06T10:00:00Z", 5, 0),
                bucket("a", Some("x"), HAIKU, "2026-12-06T11:00:00Z", 7, 0),
                bucket("a", Some("y"), HAIKU, "2026-12-06T11:00:00Z", 1, 0),
            ],
        );
        let d = session_detail(&c, "a").unwrap().unwrap();
        // 10:00 .. 13:00 inclusive, empty hours kept.
        assert_eq!(d.hourly.len(), 4);
        assert_eq!((d.hourly[0].session, d.hourly[1].subagent, d.hourly[3].session), (5, 8, 0));
        assert_eq!(d.subagent_by_model.len(), 1);
        assert_eq!(d.subagent_by_model[0].usage.total_tokens(), 8);
        assert_eq!(d.subagents.len(), 2);
        let x = d.subagents.iter().find(|l| l.agent_id == "x").unwrap();
        assert_eq!((x.agent_type.as_deref(), x.duration_secs, x.usage.total_tokens()), (Some("Explore"), Some(120), 7));
        assert_eq!(x.model.as_deref(), Some(HAIKU));
    }
}
