//! PROTOTYPE (JRST-666), throwaway, never merge to dev.
//!
//! Question: what does the Session archive pane look like? It's mostly for
//! charting tokens and estimated spend over time; finding a past session
//! matters less.
//!
//! With the prototype on (pill at the top of the window), every pane renders
//! the Session archive over FAKE data (180 days, ~60 sessions) instead of
//! its Terminal. Cmd+J opens the Terminal panel. Split the panel and move the Dock to
//! see wide vs narrow.
//!
//! - A "Chart first": a big stacked bar chart (range, y = cost or tokens,
//!   split by model / folder / session vs Subagent), totals, then the list.
//! - B "Table first": totals tiles with sparklines, then a dense sortable
//!   table with filters and search. The chart is reduced to the sparklines.
//! - C "Calendar drill": a heatmap of days (one row per week). Picking a day
//!   or a week shows that period's totals, breakdown bars and sessions.
//!
//! Every variant opens a session in place with Back: first prompt, details,
//! tokens by model, Subagent one-liners, and "Open Transcript" only while
//! Claude Code still keeps the file (fake rule: sessions under 30 days old).
//! Folder / Model filters are cycling chips here, not real dropdowns.
//! State is all statics: no App state is touched.

use std::sync::{LazyLock, Mutex};

use iced::widget::{button, column, container, row, text_input, Column, Row, Space};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::fonts;
use crate::theme as t;
use crate::views::text;

const NAMES: [&str; 3] = ["A · Chart first", "B · Table first", "C · Calendar drill"];
const RANGES: [&str; 4] = ["7d", "30d", "90d", "All"];
const RANGE_DAYS: [usize; 4] = [7, 30, 90, DAYS];
const SPLITS: [&str; 3] = ["Model", "Folder", "Session vs Subagent"];
const MODELS: [&str; 3] = ["Opus 5.5", "Sonnet 5.5", "Haiku 5.5"];
/// Blended $/Mtok (mostly cache reads), fake.
const RATE: [f32; 3] = [3.10, 1.05, 0.32];
const FOLDERS: [&str; 4] = ["mtasks-rusty", "mtasks", "dotfiles", "blog"];
const KINDS: [&str; 2] = ["Session", "Subagents"];
const DAYS: usize = 182;
const KEPT_DAYS: usize = 30;
const SORT_COLS: [&str; 4] = ["When", "Duration", "Tokens", "Cost"];

struct State {
    on: bool,
    variant: usize,
    range: usize,
    y_cost: bool,
    split: usize,
    folder: Option<usize>,
    model: Option<usize>,
    search: String,
    /// (column, descending)
    sort: (usize, bool),
    open: Option<usize>,
    transcript_note: bool,
    /// C: selected day (0 = today) or week (index from the newest).
    sel_day: Option<usize>,
    sel_week: Option<usize>,
}

static ST: Mutex<State> = Mutex::new(State {
    on: true,
    variant: 0,
    range: 1,
    y_cost: true,
    split: 0,
    folder: None,
    model: None,
    search: String::new(),
    sort: (0, true),
    open: None,
    transcript_note: false,
    sel_day: Some(0),
    sel_week: None,
});

fn st() -> std::sync::MutexGuard<'static, State> {
    ST.lock().unwrap()
}

#[derive(Debug, Clone)]
pub enum ProtoMsg {
    Prev,
    Next,
    Toggle,
    Range(usize),
    YCost(bool),
    Split(usize),
    CycleFolder,
    CycleModel,
    Search(String),
    Sort(usize),
    Open(Option<usize>),
    OpenTranscript,
    SelDay(usize),
    SelWeek(usize),
}

pub fn update(msg: ProtoMsg) {
    let mut s = st();
    let n = NAMES.len();
    match msg {
        ProtoMsg::Prev => s.variant = (s.variant + n - 1) % n,
        ProtoMsg::Next => s.variant = (s.variant + 1) % n,
        ProtoMsg::Toggle => s.on = !s.on,
        ProtoMsg::Range(r) => s.range = r,
        ProtoMsg::YCost(c) => s.y_cost = c,
        ProtoMsg::Split(i) => s.split = i,
        ProtoMsg::CycleFolder => {
            s.folder = match s.folder {
                None => Some(0),
                Some(i) if i + 1 < FOLDERS.len() => Some(i + 1),
                _ => None,
            }
        }
        ProtoMsg::CycleModel => {
            s.model = match s.model {
                None => Some(0),
                Some(i) if i + 1 < MODELS.len() => Some(i + 1),
                _ => None,
            }
        }
        ProtoMsg::Search(q) => s.search = q,
        ProtoMsg::Sort(c) => {
            if s.sort.0 == c {
                s.sort.1 = !s.sort.1;
            } else {
                s.sort = (c, true);
            }
        }
        ProtoMsg::Open(o) => {
            s.open = o;
            s.transcript_note = false;
        }
        ProtoMsg::OpenTranscript => s.transcript_note = !s.transcript_note,
        ProtoMsg::SelDay(d) => {
            s.sel_day = Some(d);
            s.sel_week = None;
        }
        ProtoMsg::SelWeek(w) => {
            s.sel_week = Some(w);
            s.sel_day = None;
        }
    }
}

pub fn takes_slot(slot: usize) -> bool {
    let _ = slot;
    st().on
}

fn m(p: ProtoMsg) -> Message {
    Message::SessionArchivePrototype(p)
}

// ---------- fake data ----------

fn hash(a: u64, b: u64) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x % 10_000) as f32 / 10_000.0
}

fn today() -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap()
}

fn date_of(day: usize) -> chrono::NaiveDate {
    today() - chrono::Duration::days(day as i64)
}

/// Normalised fractions from hashed weights.
fn fracs(day: usize, salt: u64, n: usize, bias: &[f32]) -> Vec<f32> {
    let w: Vec<f32> = (0..n).map(|i| bias[i] * (0.4 + hash(day as u64, salt + i as u64))).collect();
    let s: f32 = w.iter().sum();
    w.iter().map(|x| x / s).collect()
}

struct Day {
    tokens: f32,
    model: Vec<f32>,
    folder: Vec<f32>,
    kind: Vec<f32>,
}

static DAYDATA: LazyLock<Vec<Day>> = LazyLock::new(|| {
    (0..DAYS)
        .map(|d| {
            use chrono::Datelike;
            let wd = date_of(d).weekday().num_days_from_monday();
            let weekend = if wd >= 5 { 0.25 } else { 1.0 };
            // Usage ramps up towards today.
            let trend = 0.45 + 0.55 * (1.0 - d as f32 / DAYS as f32);
            let idle = if hash(d as u64, 99) < 0.08 { 0.0 } else { 1.0 };
            Day {
                tokens: 38.0e6 * weekend * trend * idle * (0.3 + hash(d as u64, 1)),
                model: fracs(d, 10, 3, &[1.0, 0.7, 0.25]),
                folder: fracs(d, 20, 4, &[1.4, 0.8, 0.2, 0.15]),
                kind: fracs(d, 30, 2, &[1.0, 0.45]),
            }
        })
        .collect()
});

struct Sub {
    kind: &'static str,
    desc: &'static str,
    model: usize,
    tokens: f32,
}

struct Sess {
    day: usize,
    start_min: u32,
    dur_min: u32,
    title: Option<&'static str>,
    prompt: &'static str,
    folder: usize,
    branch: &'static str,
    model: usize,
    tokens: f32,
    compactions: u32,
    version: &'static str,
    subs: Vec<Sub>,
}

impl Sess {
    fn cost(&self) -> f32 {
        self.tokens / 1e6 * RATE[self.model] + self.subs.iter().map(|s| s.tokens / 1e6 * RATE[s.model]).sum::<f32>()
    }
    fn all_tokens(&self) -> f32 {
        self.tokens + self.subs.iter().map(|s| s.tokens).sum::<f32>()
    }
    fn label(&self) -> &'static str {
        self.title.unwrap_or(self.prompt)
    }
    fn kept(&self) -> bool {
        self.day < KEPT_DAYS
    }
}

const PROMPTS: [(Option<&str>, &str, &str); 12] = [
    (Some("Slow git cadence for off-screen Terminals"), "now slow the git cadence when the panel is hidden, and get a review of it before you finish", "dev"),
    (Some("Fix flicker in the git bar"), "the git bar flickers when a Terminal is off screen, look into it", "dev"),
    (None, "why does cargo test touch the real jait.db, I thought we fixed that", "dev"),
    (Some("Wayfinder: Claude usage map"), "/wayfinder project 348", "dev"),
    (Some("Cross-team projects in the sidebar"), "projects can belong to more than one team now, the sidebar needs to handle that without duplicating rows", "feat/cross-team"),
    (Some("Rails: add rate limit headers"), "add rate limit headers to the api v1 responses and document them", "main"),
    (None, "fix the zsh prompt being slow in big repos", "main"),
    (Some("Draft post: offline-first sync"), "help me outline a post about the offline-first sync queue", "drafts"),
    (Some("Review JRST-641 branch"), "/code-review dev", "integ/proj-347"),
    (Some("Terminals section Tab order"), "Tab should go through the Terminals rows before the strip, fix the focus order", "integ/proj-347"),
    (None, "bump the changelog and tag 0.42.1", "dev"),
    (Some("Shortcuts page spec"), "/to-spec the shortcuts page idea", "dev"),
];

const SUB_KINDS: [(&str, &str); 5] = [
    ("Explore", "find every caller of git_tick"),
    ("code-review", "review the cadence change"),
    ("general-purpose", "run the migration against a scratch DB"),
    ("research", "how the status line rate_limits JSON is shaped"),
    ("Plan", "plan the pane tree refactor"),
];

const PROMPT_FOLDER: [usize; 12] = [0, 0, 0, 0, 0, 1, 2, 3, 0, 0, 0, 0];

static SESSIONS: LazyLock<Vec<Sess>> = LazyLock::new(|| {
    let mut v = Vec::new();
    let mut i = 0u64;
    let mut day = 0usize;
    while day < DAYS {
        let per_day = if DAYDATA[day].tokens == 0.0 { 0 } else { 1 + (hash(day as u64, 7) * 2.2) as usize };
        for k in 0..per_day {
            let p = (hash(i, 3) * PROMPTS.len() as f32) as usize % PROMPTS.len();
            let (title, prompt, branch) = PROMPTS[p];
            let nsubs = (hash(i, 4) * 4.0) as usize;
            let subs = (0..nsubs)
                .map(|j| {
                    let (kind, desc) = SUB_KINDS[(hash(i, 50 + j as u64) * 5.0) as usize % 5];
                    Sub { kind, desc, model: if kind == "Explore" { 2 } else { 1 }, tokens: 0.2e6 + hash(i, 60 + j as u64) * 2.5e6 }
                })
                .collect();
            v.push(Sess {
                day,
                start_min: 9 * 60 + (k as u32) * 190 + (hash(i, 5) * 120.0) as u32,
                dur_min: 4 + (hash(i, 6) * 150.0) as u32,
                title,
                prompt,
                folder: PROMPT_FOLDER[p],
                branch,
                model: if hash(i, 8) < 0.7 { 0 } else { 1 },
                tokens: 1.0e6 + hash(i, 9) * 22.0e6,
                compactions: (hash(i, 11) * 3.0) as u32,
                version: if day < 20 { "2.4.1" } else if day < 70 { "2.3.8" } else { "2.2.0" },
                subs,
            });
            i += 1;
        }
        day += 1 + (hash(day as u64, 12) * 2.0) as usize;
    }
    v
});

// ---------- derived numbers ----------

fn series_count(split: usize) -> usize {
    match split {
        0 => MODELS.len(),
        1 => FOLDERS.len(),
        _ => KINDS.len(),
    }
}

fn series_name(split: usize, i: usize) -> &'static str {
    match split {
        0 => MODELS[i],
        1 => FOLDERS[i],
        _ => KINDS[i],
    }
}

fn series_color(split: usize, i: usize) -> Color {
    let pal = [t::accent(), t::chart_completed(), t::chart_started(), t::priority_high()];
    match split {
        2 => [t::accent(), t::chart_started()][i],
        _ => pal[i % pal.len()],
    }
}

/// One day's value per series, with filters applied.
fn day_series(s: &State, d: usize) -> Vec<f32> {
    let day = &DAYDATA[d];
    let mshare: Vec<f32> = (0..3).map(|i| if s.model.is_none_or(|m| m == i) { day.model[i] } else { 0.0 }).collect();
    let fshare = s.folder.map_or(1.0, |f| day.folder[f]);
    let tok_by_model: Vec<f32> = mshare.iter().map(|f| day.tokens * f * fshare).collect();
    let val_by_model: Vec<f32> =
        tok_by_model.iter().enumerate().map(|(i, x)| if s.y_cost { x / 1e6 * RATE[i] } else { *x }).collect();
    let total: f32 = val_by_model.iter().sum();
    match s.split {
        0 => val_by_model,
        1 => (0..4)
            .map(|f| match s.folder {
                Some(x) if x == f => total,
                Some(_) => 0.0,
                None => total * day.folder[f],
            })
            .collect(),
        _ => day.kind.iter().map(|k| total * k).collect(),
    }
}

/// Buckets for the chart: (label, per-series values), oldest first.
fn buckets(s: &State) -> Vec<(String, Vec<f32>)> {
    let days = RANGE_DAYS[s.range];
    let n = series_count(s.split);
    let weekly = days > 30;
    let step = if weekly { 7 } else { 1 };
    let mut out = Vec::new();
    let mut start = days;
    while start > 0 {
        let lo = start.saturating_sub(step);
        let mut v = vec![0.0; n];
        for d in lo..start {
            for (i, x) in day_series(s, d).into_iter().enumerate() {
                v[i] += x;
            }
        }
        let label = date_of(start - 1).format(if weekly { "%b %-d" } else { "%-d" }).to_string();
        out.push((label, v));
        start = lo;
    }
    out
}

fn sess_matches(s: &State, x: &Sess) -> bool {
    let q = s.search.to_lowercase();
    s.folder.is_none_or(|f| f == x.folder)
        && s.model.is_none_or(|m| m == x.model)
        && (q.is_empty() || x.prompt.to_lowercase().contains(&q) || x.title.is_some_and(|t| t.to_lowercase().contains(&q)))
}

fn sessions_in(s: &State, lo: usize, hi: usize) -> Vec<usize> {
    let mut v: Vec<usize> =
        SESSIONS.iter().enumerate().filter(|(_, x)| x.day >= lo && x.day < hi && sess_matches(s, x)).map(|(i, _)| i).collect();
    let key = |i: &usize| -> f32 {
        let x = &SESSIONS[*i];
        match s.sort.0 {
            0 => -(x.day as f32 * 2000.0) + x.start_min as f32,
            1 => x.dur_min as f32,
            2 => x.all_tokens(),
            _ => x.cost(),
        }
    };
    v.sort_by(|a, b| key(a).partial_cmp(&key(b)).unwrap());
    if s.sort.1 {
        v.reverse();
    }
    v
}

struct Totals {
    sessions: usize,
    subagents: usize,
    tokens: f32,
    cost: f32,
}

fn totals(s: &State, lo: usize, hi: usize) -> Totals {
    let mut tok = 0.0;
    let mut cost = 0.0;
    let mut tmp = State { y_cost: false, split: 0, search: String::new(), ..*s };
    for d in lo..hi.min(DAYS) {
        tmp.y_cost = false;
        tok += day_series(&tmp, d).iter().sum::<f32>();
        tmp.y_cost = true;
        cost += day_series(&tmp, d).iter().sum::<f32>();
    }
    let ss = sessions_in(s, lo, hi);
    Totals { sessions: ss.len(), subagents: ss.iter().map(|i| SESSIONS[*i].subs.len()).sum(), tokens: tok, cost }
}

fn fmt_tok(x: f32) -> String {
    if x >= 1e9 {
        format!("{:.2}B", x / 1e9)
    } else if x >= 1e6 {
        format!("{:.1}M", x / 1e6)
    } else if x >= 1e3 {
        format!("{:.0}k", x / 1e3)
    } else {
        format!("{x:.0}")
    }
}

fn fmt_cost(x: f32) -> String {
    if x >= 100.0 {
        format!("~${x:.0}")
    } else {
        format!("~${x:.2}")
    }
}

fn fmt_val(s: &State, x: f32) -> String {
    if s.y_cost { fmt_cost(x) } else { fmt_tok(x) }
}

fn fmt_dur(min: u32) -> String {
    if min >= 60 { format!("{}h {:02}m", min / 60, min % 60) } else { format!("{min}m") }
}

fn fmt_when(x: &Sess) -> String {
    let d = date_of(x.day);
    let day = match x.day {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => d.format("%b %-d").to_string(),
    };
    format!("{day} {:02}:{:02}", (x.start_min / 60) % 24, x.start_min % 60)
}

// ---------- small pieces ----------

fn claude_orange() -> Color {
    Color::from_rgb(0.85, 0.47, 0.34)
}

fn sym<'a>(g: &'static str, c: Color, size: u16) -> Element<'a, Message> {
    container(text(g).size(size as f32).font(fonts::SYMBOL).color(c)).width(16).align_x(Alignment::Center).into()
}

fn nowrap<'a>(s: impl Into<String>, size: u16, c: Color) -> Element<'a, Message> {
    container(text(s.into()).size(size as f32).color(c).wrapping(iced::widget::text::Wrapping::None)).clip(true).into()
}

fn mono<'a>(s: impl Into<String>, c: Color) -> Element<'a, Message> {
    text(s.into()).size(11).font(fonts::code()).color(c).wrapping(iced::widget::text::Wrapping::None).into()
}

fn plain(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    let c = t::bg_card_focused();
    button::Style {
        background: hovered.then(|| Background::Color(Color { a: c.a * 0.6, ..c })),
        text_color: t::text_primary(),
        border: Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    }
}

fn chip_style(on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |th, s| {
        let mut st = plain(th, s);
        if on {
            st.background = Some(Background::Color(t::bg_card_focused()));
        }
        st.text_color = if on { t::text_primary() } else { t::text_secondary() };
        st
    }
}

fn chip<'a>(label: impl Into<String>, on: bool, msg: ProtoMsg) -> Element<'a, Message> {
    button(text(label.into()).size(11).wrapping(iced::widget::text::Wrapping::None))
        .padding([2, 7])
        .on_press(m(msg))
        .style(chip_style(on))
        .into()
}

fn swatch<'a>(c: Color) -> Element<'a, Message> {
    container(Space::new().width(8).height(8))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: 2.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn block<'a>(w: Length, h: f32, c: Color, r: f32) -> Element<'a, Message> {
    container(Space::new().height(h))
        .width(w)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: r.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn hbar<'a>(frac: f32, c: Color, h: f32) -> Element<'a, Message> {
    let f = (frac.clamp(0.0, 1.0) * 1000.0) as u16;
    row![
        block(Length::FillPortion(f.max(1)), h, c, 2.0),
        Space::new().width(Length::FillPortion((1000 - f).max(1))),
    ]
    .into()
}

fn section_label<'a>(s: &'static str) -> Element<'a, Message> {
    container(text(s.to_uppercase()).size(10).color(t::text_faint())).padding([6, 0]).into()
}

fn kv<'a>(k: &'static str, v: impl Into<String>) -> Element<'a, Message> {
    row![
        container(text(k).size(12).color(t::text_secondary())).width(110),
        text(v.into()).size(12).color(t::text_primary()),
    ]
    .spacing(6)
    .into()
}

fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(t::bg_card())),
        border: Border { radius: 6.0.into(), ..Default::default() },
        ..Default::default()
    }
}

fn est_note<'a>() -> Element<'a, Message> {
    text("Costs are estimates at API rates").size(10).color(t::text_faint()).into()
}

// ---------- shared controls ----------

fn range_chips<'a>(s: &State) -> Element<'a, Message> {
    let mut r = row![].spacing(2);
    for (i, l) in RANGES.iter().enumerate() {
        r = r.push(chip(*l, s.range == i, ProtoMsg::Range(i)));
    }
    r.into()
}

fn y_chips<'a>(s: &State) -> Element<'a, Message> {
    row![chip("Cost", s.y_cost, ProtoMsg::YCost(true)), chip("Tokens", !s.y_cost, ProtoMsg::YCost(false))].spacing(2).into()
}

fn split_chips<'a>(s: &State) -> Element<'a, Message> {
    let mut r = row![text("by").size(11).color(t::text_faint())].spacing(2).align_y(Alignment::Center);
    for (i, l) in SPLITS.iter().enumerate() {
        r = r.push(chip(*l, s.split == i, ProtoMsg::Split(i)));
    }
    r.into()
}

fn filter_chips<'a>(s: &State) -> Element<'a, Message> {
    let f = s.folder.map_or("All folders".to_string(), |i| FOLDERS[i].to_string());
    let md = s.model.map_or("All models".to_string(), |i| MODELS[i].to_string());
    row![chip(format!("{f} \u{25BE}"), s.folder.is_some(), ProtoMsg::CycleFolder), chip(format!("{md} \u{25BE}"), s.model.is_some(), ProtoMsg::CycleModel)]
        .spacing(4)
        .into()
}

fn search<'a>(s: &State) -> Element<'a, Message> {
    text_input("Search titles and first prompts\u{2026}", &s.search)
        .on_input(|q| m(ProtoMsg::Search(q)))
        .size(12)
        .padding([3, 8])
        .width(Length::Fill)
        .into()
}

fn legend<'a>(s: &State) -> Element<'a, Message> {
    let mut r = Row::new().spacing(10);
    for i in 0..series_count(s.split) {
        if s.split == 0 && s.model.is_some_and(|m| m != i) || s.split == 1 && s.folder.is_some_and(|f| f != i) {
            continue;
        }
        r = r.push(row![swatch(series_color(s.split, i)), text(series_name(s.split, i)).size(11).color(t::text_secondary())].spacing(4).align_y(Alignment::Center));
    }
    r.wrap().into()
}

// ---------- chart ----------

fn chart<'a>(s: &State, h: f32, compact: bool) -> Element<'a, Message> {
    let bs = buckets(s);
    let max = bs.iter().map(|(_, v)| v.iter().sum::<f32>()).fold(0.0, f32::max).max(1e-6);
    let n = bs.len();
    let mut bars = Row::new().spacing(if n > 40 { 1 } else { 2 }).height(h).align_y(Alignment::End);
    let mut labels = Row::new().spacing(if n > 40 { 1 } else { 2 });
    let every = if compact { (n / 4).max(1) } else { (n / 8).max(1) };
    for (i, (label, vals)) in bs.into_iter().enumerate() {
        let mut col = Column::new().width(Length::FillPortion(1));
        col = col.push(Space::new().height(Length::Fill));
        for (si, v) in vals.iter().enumerate().rev() {
            let px = v / max * (h - 2.0);
            if px >= 0.5 {
                col = col.push(block(Length::Fill, px, series_color(s.split, si), 1.0));
            }
        }
        bars = bars.push(col.height(h));
        let show = (n - 1 - i) % every == 0;
        labels = labels.push(
            container(if show { text(label).size(9).color(t::text_faint()).wrapping(iced::widget::text::Wrapping::None) } else { text("") })
                .width(Length::FillPortion(1))
                .align_x(Alignment::Center),
        );
    }
    let yaxis = column![
        text(fmt_val(s, max)).size(9).color(t::text_faint()),
        Space::new().height(Length::Fill),
        text(fmt_val(s, max / 2.0)).size(9).color(t::text_faint()),
        Space::new().height(Length::Fill),
        text("0").size(9).color(t::text_faint()),
    ]
    .height(h)
    .width(40)
    .align_x(Alignment::End);
    column![
        row![yaxis, bars].spacing(6),
        row![Space::new().width(46), labels],
    ]
    .spacing(2)
    .into()
}

fn sparkline<'a>(vals: &[f32], h: f32, c: Color) -> Element<'a, Message> {
    let max = vals.iter().cloned().fold(0.0, f32::max).max(1e-6);
    let mut r = Row::new().spacing(1).height(h).align_y(Alignment::End);
    for v in vals {
        r = r.push(column![Space::new().height(Length::Fill), block(Length::Fill, (v / max * h).max(1.0), c, 1.0)].width(Length::FillPortion(1)).height(h));
    }
    r.into()
}

// ---------- list rows ----------

fn session_row<'a>(i: usize, compact: bool, wide_cols: bool) -> Element<'a, Message> {
    let x = &SESSIONS[i];
    let title = nowrap(x.label(), 12, if x.title.is_some() { t::text_primary() } else { t::text_secondary() });
    let subs: Element<'a, Message> = if x.subs.is_empty() {
        Space::new().width(30).into()
    } else {
        container(row![sym("\u{2442}", t::text_muted(), 10), text(x.subs.len().to_string()).size(11).color(t::text_muted())].align_y(Alignment::Center)).width(30).into()
    };
    let content: Element<'a, Message> = if compact {
        column![
            row![container(title).width(Length::Fill), mono(fmt_cost(x.cost()), t::text_primary())].spacing(6),
            nowrap(format!("{} · {} · {} · {}", FOLDERS[x.folder], fmt_when(x), fmt_dur(x.dur_min), fmt_tok(x.all_tokens())), 10, t::text_muted()),
        ]
        .spacing(1)
        .into()
    } else {
        let mut r = row![container(title).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        r = r.push(container(nowrap(FOLDERS[x.folder], 11, t::text_muted())).width(90));
        r = r.push(container(nowrap(fmt_when(x), 11, t::text_secondary())).width(100));
        if wide_cols {
            r = r.push(container(nowrap(fmt_dur(x.dur_min), 11, t::text_secondary())).width(52));
            r = r.push(container(nowrap(MODELS[x.model], 11, t::text_muted())).width(70));
        }
        r = r.push(container(mono(fmt_tok(x.all_tokens()), t::text_secondary())).width(48).align_x(Alignment::End));
        r = r.push(container(mono(fmt_cost(x.cost()), t::text_primary())).width(56).align_x(Alignment::End));
        r = r.push(subs);
        r.into()
    };
    button(content).width(Length::Fill).padding([4, 6]).on_press(m(ProtoMsg::Open(Some(i)))).style(plain).into()
}

fn totals_line<'a>(tot: &Totals, label: &str) -> Element<'a, Message> {
    row![
        text(label.to_string()).size(11).color(t::text_faint()),
        text(format!("{} sessions", tot.sessions)).size(12).color(t::text_primary()),
        text(format!("{} Subagents", tot.subagents)).size(12).color(t::text_secondary()),
        text(format!("{} tokens", fmt_tok(tot.tokens))).size(12).color(t::text_secondary()),
        text(fmt_cost(tot.cost)).size(12).font(fonts::code()).color(t::text_primary()),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .wrap()
    .into()
}

// ---------- pane shell ----------

fn scroll<'a>(body: Element<'a, Message>) -> Element<'a, Message> {
    crate::views::scrollbar::scrollable(container(body).padding(iced::Padding { right: 10.0, ..Default::default() })).height(Length::Fill).into()
}

fn pane<'a>(head: Element<'a, Message>, body: Element<'a, Message>) -> Element<'a, Message> {
    let inner = column![head, iced::widget::rule::horizontal(1), scroll(body)].spacing(6);
    let inner = container(inner)
        .padding(crate::terminal::panel::PANE_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style { background: Some(Background::Color(t::base(t::bg_primary()))), ..Default::default() });
    crate::views::panel_card::card(inner, Length::Fill, Length::Fill)
}

fn head<'a>(extra: Element<'a, Message>) -> Element<'a, Message> {
    row![
        sym("\u{2733}", claude_orange(), 13),
        text("Session archive").size(13).color(t::text_strong()),
        Space::new().width(Length::Fill),
        extra,
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

pub fn view<'a>(_slot: usize) -> Element<'a, Message> {
    iced::widget::responsive(move |size| {
        let s = st();
        let compact = size.width < 420.0;
        let wide = size.width > 760.0;
        if let Some(i) = s.open {
            return detail(&s, i, compact);
        }
        match s.variant {
            0 => variant_a(&s, compact, wide),
            1 => variant_b(&s, compact, wide),
            _ => variant_c(&s, compact, wide),
        }
    })
    .into()
}

// ---------- A: chart first ----------

fn variant_a<'a>(s: &State, compact: bool, wide: bool) -> Element<'a, Message> {
    let days = RANGE_DAYS[s.range];
    let tot = totals(s, 0, days);
    let controls = Row::new().push(y_chips(s)).push(split_chips(s)).push(filter_chips(s)).spacing(12).align_y(Alignment::Center).wrap();
    let mut body = column![
        controls,
        chart(s, if compact { 110.0 } else { 170.0 }, compact),
        legend(s),
        totals_line(&tot, &format!("Last {}", RANGES[s.range])),
        est_note(),
        iced::widget::rule::horizontal(1),
        search(s),
    ]
    .spacing(8);
    let list = sessions_in(s, 0, days);
    if list.is_empty() {
        body = body.push(text("No sessions match").size(12).color(t::text_muted()));
    }
    for i in list {
        body = body.push(session_row(i, compact, wide));
    }
    pane(head(range_chips(s)), body.into())
}

// ---------- B: table first ----------

fn tile<'a>(label: &'static str, value: String, spark: Vec<f32>, c: Color) -> Element<'a, Message> {
    container(
        column![
            text(label).size(10).color(t::text_faint()),
            text(value).size(17).font(fonts::code()).color(t::text_strong()),
            sparkline(&spark, 22.0, c),
        ]
        .spacing(3),
    )
    .padding(8)
    .width(Length::Fill)
    .style(card_style)
    .into()
}

fn sort_header<'a>(s: &State, col: usize, w: Length, right: bool) -> Element<'a, Message> {
    let arrow = if s.sort.0 == col { if s.sort.1 { " \u{25BE}" } else { " \u{25B4}" } } else { "" };
    let on = s.sort.0 == col;
    container(
        button(text(format!("{}{arrow}", SORT_COLS[col])).size(10).color(if on { t::text_primary() } else { t::text_faint() }))
            .padding([1, 3])
            .on_press(m(ProtoMsg::Sort(col)))
            .style(plain),
    )
    .width(w)
    .align_x(if right { Alignment::End } else { Alignment::Start })
    .into()
}

fn variant_b<'a>(s: &State, compact: bool, wide: bool) -> Element<'a, Message> {
    let days = RANGE_DAYS[s.range];
    let tot = totals(s, 0, days);
    // Sparklines: daily (≤30d) or weekly totals, sessions / tokens / cost.
    let mut tmp = State { y_cost: false, split: 0, search: String::new(), ..*s };
    let tok_s: Vec<f32> = buckets(&tmp).iter().map(|(_, v)| v.iter().sum()).collect();
    tmp.y_cost = true;
    let cost_s: Vec<f32> = buckets(&tmp).iter().map(|(_, v)| v.iter().sum()).collect();
    let step = if days > 30 { 7 } else { 1 };
    let sess_s: Vec<f32> = (0..days.div_ceil(step))
        .rev()
        .map(|b| sessions_in(s, b * step, (b + 1) * step).len() as f32)
        .collect();
    let tiles: Element<'a, Message> = if compact {
        column![
            row![tile("SESSIONS", tot.sessions.to_string(), sess_s, t::chart_scope()), tile("TOKENS", fmt_tok(tot.tokens), tok_s, t::chart_completed())].spacing(6),
            tile("ESTIMATED COST", fmt_cost(tot.cost), cost_s, t::accent()),
        ]
        .spacing(6)
        .into()
    } else {
        row![
            tile("SESSIONS", format!("{}  ·  {} Subagents", tot.sessions, tot.subagents), sess_s, t::chart_scope()),
            tile("TOKENS", fmt_tok(tot.tokens), tok_s, t::chart_completed()),
            tile("ESTIMATED COST", fmt_cost(tot.cost), cost_s, t::accent()),
        ]
        .spacing(6)
        .into()
    };
    let filters = row![container(search(s)).width(Length::Fill), filter_chips(s)].spacing(8).align_y(Alignment::Center);
    let mut body = column![tiles, est_note(), filters].spacing(8);
    if !compact {
        let mut hdr = row![container(text("Session").size(10).color(t::text_faint())).width(Length::Fill), container(text("Folder").size(10).color(t::text_faint())).width(90)]
            .spacing(10)
            .align_y(Alignment::Center);
        hdr = hdr.push(sort_header(s, 0, Length::Fixed(100.0), false));
        if wide {
            hdr = hdr.push(sort_header(s, 1, Length::Fixed(52.0), false));
            hdr = hdr.push(container(text("Model").size(10).color(t::text_faint())).width(70));
        }
        hdr = hdr.push(sort_header(s, 2, Length::Fixed(48.0), true));
        hdr = hdr.push(sort_header(s, 3, Length::Fixed(56.0), true));
        hdr = hdr.push(Space::new().width(30));
        body = body.push(container(hdr).padding([0, 6]));
        body = body.push(iced::widget::rule::horizontal(1));
    } else {
        let mut r = row![text("Sort").size(10).color(t::text_faint())].spacing(2).align_y(Alignment::Center);
        for c in 0..4 {
            r = r.push(sort_header(s, c, Length::Shrink, false));
        }
        body = body.push(r);
    }
    let list = sessions_in(s, 0, days);
    let maxc = list.iter().map(|i| SESSIONS[*i].cost()).fold(0.0, f32::max).max(1e-6);
    for i in list {
        body = body.push(column![session_row(i, compact, wide), container(hbar(SESSIONS[i].cost() / maxc, Color { a: 0.35, ..t::accent() }, 2.0)).padding([0, 6])]);
    }
    pane(head(range_chips(s)), body.into())
}

// ---------- C: calendar drill ----------

fn heat_color(frac: f32) -> Color {
    if frac <= 0.0 {
        return t::bg_card();
    }
    let a = t::accent();
    Color { a: 0.18 + 0.82 * frac.clamp(0.0, 1.0), ..a }
}

fn variant_c<'a>(s: &State, compact: bool, wide: bool) -> Element<'a, Message> {
    use chrono::Datelike;
    let days = RANGE_DAYS[s.range];
    let mut tmp = State { split: 0, search: String::new(), ..*s };
    tmp.y_cost = s.y_cost;
    let val = |d: usize| -> f32 { if d < DAYS { day_series(&tmp, d).iter().sum() } else { 0.0 } };
    let max = (0..days).map(val).fold(0.0, f32::max).max(1e-6);
    // Week rows, newest first. Week 0 holds today; columns Mon..Sun.
    let today_wd = today().weekday().num_days_from_monday() as usize;
    let weeks = (days + 6 - today_wd + 6) / 7;
    let cell = if compact { 18.0 } else { 22.0 };
    let mut grid = Column::new().spacing(3);
    let mut hdr = row![Space::new().width(52)].spacing(3);
    for d in ["M", "T", "W", "T", "F", "S", "S"] {
        hdr = hdr.push(container(text(d).size(9).color(t::text_faint())).width(cell).align_x(Alignment::Center));
    }
    grid = grid.push(hdr);
    for w in 0..weeks {
        let monday_day = w * 7 + today_wd; // day index of that week's Monday
        let mut r = row![].spacing(3).align_y(Alignment::Center);
        let wsel = s.sel_week == Some(w);
        r = r.push(
            button(text(date_of(monday_day).format("%b %-d").to_string()).size(9).color(if wsel { t::text_primary() } else { t::text_faint() }))
                .width(52)
                .padding([1, 3])
                .on_press(m(ProtoMsg::SelWeek(w)))
                .style(chip_style(wsel)),
        );
        let mut wk_total = 0.0;
        for c in 0..7usize {
            let d = monday_day as isize - c as isize;
            if d < 0 || d as usize >= days {
                r = r.push(Space::new().width(cell).height(cell));
                continue;
            }
            let d = d as usize;
            let v = val(d);
            wk_total += v;
            let sel = s.sel_day == Some(d) || wsel;
            let col = heat_color(v / max);
            r = r.push(
                button(Space::new().width(cell).height(cell))
                    .padding(0)
                    .on_press(m(ProtoMsg::SelDay(d)))
                    .style(move |_th: &Theme, st: button::Status| button::Style {
                        background: Some(Background::Color(col)),
                        border: Border {
                            radius: 3.0.into(),
                            width: if sel || matches!(st, button::Status::Hovered) { 1.5 } else { 0.0 },
                            color: t::text_primary(),
                        },
                        ..Default::default()
                    }),
            );
        }
        r = r.push(container(mono(fmt_val(s, wk_total), t::text_muted())).width(56).align_x(Alignment::End));
        grid = grid.push(r);
    }
    let scale = row![
        text("less").size(9).color(t::text_faint()),
        swatch(heat_color(0.0)),
        swatch(heat_color(0.25)),
        swatch(heat_color(0.5)),
        swatch(heat_color(0.75)),
        swatch(heat_color(1.0)),
        text("more").size(9).color(t::text_faint()),
    ]
    .spacing(3)
    .align_y(Alignment::Center);
    let left = column![y_chips(s), grid, scale].spacing(8);

    // Selected period.
    let (lo, hi, label) = match (s.sel_day, s.sel_week) {
        (Some(d), _) => (d, d + 1, match d {
            0 => "Today".to_string(),
            1 => "Yesterday".to_string(),
            _ => date_of(d).format("%a %b %-d").to_string(),
        }),
        (_, Some(w)) => {
            let mon = w * 7 + today_wd;
            (mon.saturating_sub(6), mon + 1, format!("Week of {}", date_of(mon).format("%b %-d")))
        }
        _ => (0, 1, "Today".to_string()),
    };
    let tot = totals(s, lo, hi);
    let breakdown = |split: usize| -> Element<'a, Message> {
        let mut t2 = State { split, y_cost: true, search: String::new(), ..*s };
        t2.folder = s.folder;
        let mut sums = vec![0.0; series_count(split)];
        for d in lo..hi.min(DAYS) {
            for (i, v) in day_series(&t2, d).into_iter().enumerate() {
                sums[i] += v;
            }
        }
        let total: f32 = sums.iter().sum::<f32>().max(1e-6);
        let mut col = Column::new().spacing(3);
        for (i, v) in sums.iter().enumerate() {
            if *v <= 0.0 {
                continue;
            }
            col = col.push(
                row![
                    container(nowrap(series_name(split, i), 11, t::text_secondary())).width(90),
                    container(hbar(v / total, series_color(split, i), 8.0)).width(Length::Fill),
                    container(mono(fmt_cost(*v), t::text_primary())).width(56).align_x(Alignment::End),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        col.into()
    };
    let mut right = column![
        text(label).size(14).color(t::text_strong()),
        totals_line(&tot, ""),
        est_note(),
        section_label("By model"),
        breakdown(0),
        section_label("By folder"),
        breakdown(1),
        section_label("Sessions"),
    ]
    .spacing(4);
    let list = sessions_in(s, lo, hi);
    if list.is_empty() {
        right = right.push(text("No sessions").size(12).color(t::text_muted()));
    }
    for i in list {
        right = right.push(session_row(i, compact || !wide, false));
    }
    let body: Element<'a, Message> = if compact {
        column![filter_chips(s), left, iced::widget::rule::horizontal(1), right].spacing(10).into()
    } else {
        column![
            filter_chips(s),
            row![container(left).width(Length::Shrink), iced::widget::rule::vertical(1), container(right).width(Length::Fill)].spacing(14)
        ]
        .spacing(10)
        .into()
    };
    pane(head(range_chips(s)), body)
}

// ---------- detail (shared) ----------

fn detail<'a>(s: &State, i: usize, compact: bool) -> Element<'a, Message> {
    let x = &SESSIONS[i];
    let back = button(row![sym("\u{2190}", t::text_secondary(), 12), text("Session archive").size(12).color(t::text_secondary())].spacing(2).align_y(Alignment::Center))
        .padding([2, 6])
        .on_press(m(ProtoMsg::Open(None)))
        .style(plain);
    let end = x.start_min + x.dur_min;
    let mut body = column![
        text(x.label()).size(15).color(t::text_strong()),
        container(column![text("FIRST PROMPT").size(9).color(t::text_faint()), text(x.prompt).size(12).color(t::text_body())].spacing(3)).padding(8).width(Length::Fill).style(card_style),
        kv("Folder", format!("~/Documents/dev/pers/{}", FOLDERS[x.folder])),
        kv("Git branch", x.branch),
        kv("When", format!("{} → {:02}:{:02} ({})", fmt_when(x), (end / 60) % 24, end % 60, fmt_dur(x.dur_min))),
        kv("Claude Code", x.version),
        kv("Compactions", x.compactions.to_string()),
    ]
    .spacing(6);

    body = body.push(section_label("Tokens and estimated cost"));
    let tk = x.tokens;
    let rows: [(&str, f32); 5] = [("Cache read", 0.86), ("Cache write 5m", 0.06), ("Cache write 1h", 0.03), ("Input", 0.01), ("Output", 0.04)];
    let mut tbl = Column::new().spacing(3);
    tbl = tbl.push(row![
        container(text(MODELS[x.model]).size(11).color(t::text_secondary())).width(Length::Fill),
        container(mono(fmt_tok(tk), t::text_secondary())).width(60).align_x(Alignment::End),
        container(mono(fmt_cost(tk / 1e6 * RATE[x.model]), t::text_primary())).width(60).align_x(Alignment::End),
    ]);
    if !compact {
        for (k, f) in rows {
            tbl = tbl.push(row![
                container(text(format!("    {k}")).size(11).color(t::text_muted())).width(Length::Fill),
                container(mono(fmt_tok(tk * f), t::text_muted())).width(60).align_x(Alignment::End),
                Space::new().width(60),
            ]);
        }
    }
    let mut by_model = [0.0f32; 3];
    for sub in &x.subs {
        by_model[sub.model] += sub.tokens;
    }
    for (mi, t2) in by_model.iter().enumerate() {
        if *t2 > 0.0 {
            tbl = tbl.push(row![
                container(text(format!("{} (Subagents)", MODELS[mi])).size(11).color(t::text_secondary())).width(Length::Fill),
                container(mono(fmt_tok(*t2), t::text_secondary())).width(60).align_x(Alignment::End),
                container(mono(fmt_cost(t2 / 1e6 * RATE[mi]), t::text_primary())).width(60).align_x(Alignment::End),
            ]);
        }
    }
    tbl = tbl.push(iced::widget::rule::horizontal(1));
    tbl = tbl.push(row![
        container(text("Total").size(11).color(t::text_primary())).width(Length::Fill),
        container(mono(fmt_tok(x.all_tokens()), t::text_primary())).width(60).align_x(Alignment::End),
        container(mono(fmt_cost(x.cost()), t::text_strong())).width(60).align_x(Alignment::End),
    ]);
    body = body.push(tbl).push(est_note());

    // Hourly token buckets for this session.
    let hours = (x.dur_min / 60 + 1) as usize;
    let hv: Vec<f32> = (0..hours).map(|h| 0.3 + hash(i as u64, 200 + h as u64)).collect();
    body = body.push(section_label("Tokens per hour"));
    body = body.push(container(sparkline(&hv, 34.0, t::chart_completed())).width(if compact { Length::Fill } else { Length::Fixed((hours as f32 * 28.0).max(60.0)) }));

    body = body.push(section_label(if x.subs.is_empty() { "No Subagents" } else { "Subagents" }));
    for sub in &x.subs {
        let mut r = row![sym("\u{2442}", t::text_muted(), 11), text(sub.kind).size(12).color(t::text_primary()), container(nowrap(sub.desc, 12, t::text_secondary())).width(Length::Fill)]
            .spacing(6)
            .align_y(Alignment::Center);
        if !compact {
            r = r.push(container(nowrap(MODELS[sub.model], 11, t::text_muted())).width(70));
        }
        r = r.push(container(mono(fmt_tok(sub.tokens), t::text_secondary())).width(48).align_x(Alignment::End));
        r = r.push(container(mono(fmt_cost(sub.tokens / 1e6 * RATE[sub.model]), t::text_primary())).width(56).align_x(Alignment::End));
        body = body.push(r);
    }

    body = body.push(section_label("Transcript"));
    if x.kept() {
        body = body.push(
            button(row![sym("\u{2197}", t::accent(), 12), text("Open Transcript").size(12)].spacing(4).align_y(Alignment::Center))
                .padding([4, 10])
                .on_press(m(ProtoMsg::OpenTranscript))
                .style(chip_style(true)),
        );
        body = body.push(text(format!("Claude Code keeps it for {} more days.", KEPT_DAYS - x.day)).size(11).color(t::text_muted()));
        if s.transcript_note {
            body = body.push(
                container(text("(prototype) This would swap this pane to a pinned Claude pane on this session, in place, with Back to the archive.").size(11).color(t::warning()))
                    .padding(6)
                    .style(card_style),
            );
        }
    } else {
        body = body.push(
            container(
                column![
                    text("No longer kept by Claude Code").size(12).color(t::text_secondary()),
                    text(format!("Claude Code removes transcripts after {KEPT_DAYS} days. The usage above is all the archive keeps.")).size(11).color(t::text_muted()),
                ]
                .spacing(3),
            )
            .padding(8)
            .width(Length::Fill)
            .style(card_style),
        );
    }
    pane(head(back.into()), body.into())
}

// ---------- floating switcher ----------

pub fn switcher<'a>() -> Element<'a, Message> {
    let s = st();
    let v = s.variant;
    let on = s.on;
    drop(s);
    let btn = |label: &'static str, msg: ProtoMsg| {
        button(text(label).size(13).color(Color::WHITE)).on_press(m(msg)).padding([4, 10]).style(|_theme: &Theme, s| button::Style {
            background: matches!(s, button::Status::Hovered).then(|| Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.15))),
            text_color: Color::WHITE,
            border: Border { radius: 10.0.into(), ..Default::default() },
            ..Default::default()
        })
    };
    let pill = container(
        row![
            text("PROTOTYPE").size(10).color(Color::from_rgb(1.0, 0.8, 0.3)),
            btn("\u{2190}", ProtoMsg::Prev),
            text(NAMES[v]).size(13).color(Color::WHITE),
            btn("\u{2192}", ProtoMsg::Next),
            btn(if on { "Session archive: on" } else { "Session archive: off" }, ProtoMsg::Toggle),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 14])
    .style(|_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.08, 0.08, 0.1, 0.92))),
        border: Border { radius: 16.0.into(), width: 1.0, color: Color::from_rgb(1.0, 0.8, 0.3) },
        ..Default::default()
    });
    container(pill).width(Length::Fill).height(Length::Fill).align_x(Alignment::Center).align_y(Alignment::Start).padding(10).into()
}
