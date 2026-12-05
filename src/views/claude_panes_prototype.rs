//! PROTOTYPE (JRST-662), throwaway, never merge to dev.
//!
//! Question: what do the Claude panes (Transcript, Context, Cache) look like
//! inside the Terminal panel, and are they three Pane kinds or one Claude pane?
//!
//! With the prototype on (pill at the bottom of the window), every pane after
//! the first renders a Claude pane over FAKE data instead of its Terminal.
//! Split the panel (up to 4 panes) and move the Dock to see side vs bottom.
//!
//! - A "Three pane kinds": each pane is one kind. Pane 2 is Transcript, 3 is
//!   Context, 4 is Cache; the kind label in the header cycles the kind.
//! - B "One pane, tabs": one Claude pane with a header (session, status,
//!   cost, follow/pin) and tabs Transcript | Subagents | Context | Cache.
//! - C "One pane, gauges + transcript": an always-on strip of gauges
//!   (Context %, Cache hit, cost) over the Transcript; a gauge expands its
//!   detail in place. Subagents are rows inside the Transcript.
//!
//! In every variant, picking a Subagent opens its Transcript in the same pane
//! with a back control. State is all statics: no App state is touched.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use iced::widget::{button, column, container, row, Column, Space};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::fonts;
use crate::theme as t;
use crate::views::text;

static ON: AtomicBool = AtomicBool::new(true);
static VARIANT: AtomicUsize = AtomicUsize::new(0);
const NAMES: [&str; 3] = ["A · Three pane kinds", "B · One pane, tabs", "C · One pane, gauges + transcript"];

// Per-slot state (slot 0..4).
static KIND: [AtomicUsize; 4] = [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(1), AtomicUsize::new(2)];
static TAB: [AtomicUsize; 4] = [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)];
/// 0 = the session itself, n = Subagent n-1.
static DRILL: [AtomicUsize; 4] = [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)];
static EARLIER: [AtomicBool; 4] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false)];
/// C: 0 none, 1 Context, 2 Cache.
static EXPAND: [AtomicUsize; 4] = [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)];
static PINNED: [AtomicBool; 4] = [AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(false), AtomicBool::new(true)];

#[derive(Debug, Clone, Copy)]
pub enum ProtoMsg {
    Prev,
    Next,
    Toggle,
    CycleKind(usize),
    Tab(usize, usize),
    Drill(usize, usize),
    Earlier(usize),
    Expand(usize, usize),
    Pin(usize),
}

pub fn update(msg: ProtoMsg) {
    let n = NAMES.len();
    match msg {
        ProtoMsg::Prev => {
            let v = VARIANT.load(Ordering::Relaxed);
            VARIANT.store((v + n - 1) % n, Ordering::Relaxed);
        }
        ProtoMsg::Next => {
            let v = VARIANT.load(Ordering::Relaxed);
            VARIANT.store((v + 1) % n, Ordering::Relaxed);
        }
        ProtoMsg::Toggle => {
            ON.fetch_xor(true, Ordering::Relaxed);
        }
        ProtoMsg::CycleKind(s) => {
            let k = KIND[s].load(Ordering::Relaxed);
            KIND[s].store((k + 1) % 3, Ordering::Relaxed);
        }
        ProtoMsg::Tab(s, i) => {
            TAB[s].store(i, Ordering::Relaxed);
            DRILL[s].store(0, Ordering::Relaxed);
        }
        ProtoMsg::Drill(s, d) => DRILL[s].store(d, Ordering::Relaxed),
        ProtoMsg::Earlier(s) => {
            EARLIER[s].fetch_xor(true, Ordering::Relaxed);
        }
        ProtoMsg::Expand(s, e) => {
            let cur = EXPAND[s].load(Ordering::Relaxed);
            EXPAND[s].store(if cur == e { 0 } else { e }, Ordering::Relaxed);
        }
        ProtoMsg::Pin(s) => {
            PINNED[s].fetch_xor(true, Ordering::Relaxed);
        }
    }
}

/// Whether slot `slot` should render a Claude pane instead of its Terminal.
pub fn takes_slot(slot: usize) -> bool {
    ON.load(Ordering::Relaxed) && slot >= 1 && slot < 4
}

fn m(p: ProtoMsg) -> Message {
    Message::ClaudePanesPrototype(p)
}

// ---------- fake data ----------

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Read,
    Search,
    Edit(u32, u32),
    Bash,
    Agent(usize),
    Think,
}

#[derive(Clone, Copy, PartialEq)]
enum St {
    Ok,
    Fail,
    Running,
}

struct Row {
    step: Step,
    what: &'static str,
    detail: &'static str,
    st: St,
}

struct Turn {
    prompt: &'static str,
    at: &'static str,
    took: &'static str,
    rows: &'static [Row],
}

const TURNS: [Turn; 3] = [
    Turn {
        prompt: "the git bar flickers when a Terminal is off screen, look into it",
        at: "13:41",
        took: "3m 12s",
        rows: &[
            Row { step: Step::Search, what: "git_tick", detail: "6 files", st: St::Ok },
            Row { step: Step::Read, what: "src/terminal/git.rs", detail: "472 lines", st: St::Ok },
            Row { step: Step::Edit(9, 2), what: "src/terminal/git.rs", detail: "", st: St::Ok },
        ],
    },
    Turn {
        prompt: "ok now commit that",
        at: "13:47",
        took: "22s",
        rows: &[Row { step: Step::Bash, what: "git commit -m \"fix(JRST-641): …\"", detail: "", st: St::Ok }],
    },
    Turn {
        prompt: "now slow the git cadence when the panel is hidden, and get a review of it before you finish",
        at: "14:05",
        took: "12m 40s",
        rows: &[
            Row { step: Step::Think, what: "Plan: cadence lives in sampler.rs, hidden flag is on PanelState", detail: "", st: St::Ok },
            Row { step: Step::Read, what: "src/terminal/sampler.rs", detail: "349 lines", st: St::Ok },
            Row { step: Step::Agent(0), what: "Explore: find every caller of git_tick", detail: "", st: St::Ok },
            Row { step: Step::Edit(18, 4), what: "src/terminal/sampler.rs", detail: "", st: St::Ok },
            Row { step: Step::Edit(6, 1), what: "src/terminal/state.rs", detail: "", st: St::Ok },
            Row { step: Step::Bash, what: "cargo test terminal::", detail: "exit 101 · 41s", st: St::Fail },
            Row { step: Step::Edit(2, 2), what: "src/terminal/sampler.rs", detail: "", st: St::Ok },
            Row { step: Step::Bash, what: "cargo test terminal::", detail: "214 passed · 38s", st: St::Ok },
            Row { step: Step::Agent(1), what: "code-review: review the cadence change", detail: "", st: St::Running },
        ],
    },
];

struct Sub {
    kind: &'static str,
    task: &'static str,
    model: &'static str,
    took: &'static str,
    st: St,
    tokens: &'static str,
    ctx: &'static str,
    cost: &'static str,
    rows: &'static [Row],
}

const SUBS: [Sub; 2] = [
    Sub {
        kind: "Explore",
        task: "find every caller of git_tick",
        model: "Haiku 4.5",
        took: "38s",
        st: St::Ok,
        tokens: "41.2k in · 1.9k out",
        ctx: "28.4k / 200k",
        cost: "~$0.04",
        rows: &[
            Row { step: Step::Search, what: "git_tick(", detail: "4 matches", st: St::Ok },
            Row { step: Step::Read, what: "src/terminal/state.rs", detail: "lines 1180–1260", st: St::Ok },
            Row { step: Step::Read, what: "src/terminal/sampler.rs", detail: "", st: St::Ok },
        ],
    },
    Sub {
        kind: "code-review",
        task: "review the cadence change",
        model: "Sonnet 4.5",
        took: "2m 04s",
        st: St::Running,
        tokens: "88.0k in · 3.4k out",
        ctx: "61.7k / 200k",
        cost: "~$0.31",
        rows: &[
            Row { step: Step::Bash, what: "git diff dev", detail: "", st: St::Ok },
            Row { step: Step::Read, what: "src/terminal/sampler.rs", detail: "", st: St::Ok },
            Row { step: Step::Read, what: "docs/adr/0004-…", detail: "", st: St::Ok },
            Row { step: Step::Search, what: "hidden", detail: "", st: St::Running },
        ],
    },
];

struct Session {
    name: &'static str,
    folder: &'static str,
    model: &'static str,
    where_: &'static str,
}

const FOLLOWED: Session = Session { name: "slow git cadence when hidden", folder: "~/dev/mtasks-rusty", model: "Opus 4.5", where_: "Terminal “claude”" };
const PINNED_S: Session = Session { name: "JRST-201 api tokens", folder: "~/dev/mtasks", model: "Sonnet 4.5", where_: "outside the app · iTerm" };

fn session(slot: usize) -> &'static Session {
    if PINNED[slot].load(Ordering::Relaxed) {
        &PINNED_S
    } else {
        &FOLLOWED
    }
}

// ---------- small pieces ----------

fn claude_orange() -> Color {
    Color::from_rgb(0.85, 0.47, 0.34)
}

fn sym<'a>(g: &'static str, c: Color, size: u16) -> Element<'a, Message> {
    container(text(g).size(size as f32).font(fonts::SYMBOL).color(c)).width(16).align_x(Alignment::Center).into()
}

fn nowrap<'a>(s: impl Into<String>, size: u16, c: Color) -> Element<'a, Message> {
    container(text(s.into()).size(size as f32).color(c).wrapping(iced::widget::text::Wrapping::None))
        .clip(true)
        .into()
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

fn dot<'a>(c: Color, d: f32) -> Element<'a, Message> {
    container(Space::new().width(d).height(d))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: (d / 2.0).into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn st_color(s: St) -> Color {
    match s {
        St::Ok => t::priority_low(),
        St::Fail => t::danger(),
        St::Running => t::accent(),
    }
}

fn est<'a>(s: &'static str) -> Element<'a, Message> {
    // Estimated cost: always a "~" and muted, with a tooltip-ish suffix.
    text(s).size(11).color(t::text_muted()).into()
}

/// Follow/pin control: "Following" (accent dot) or "Pinned" (pin glyph).
fn follow_chip<'a>(slot: usize) -> Element<'a, Message> {
    let pinned = PINNED[slot].load(Ordering::Relaxed);
    let content: Element<'a, Message> = if pinned {
        row![text("\u{1F4CC}").size(10), text("Pinned").size(11)].spacing(4).align_y(Alignment::Center).into()
    } else {
        row![dot(t::accent(), 6.0), text("Following").size(11)].spacing(4).align_y(Alignment::Center).into()
    };
    button(content).padding([1, 6]).on_press(m(ProtoMsg::Pin(slot))).style(chip_style(false)).into()
}

fn status_line<'a>() -> Element<'a, Message> {
    row![dot(t::accent(), 6.0), text("Working · 12m 40s").size(11).color(t::text_secondary())]
        .spacing(5)
        .align_y(Alignment::Center)
        .into()
}

fn bar<'a>(parts: &[(f32, Color)], h: f32) -> Element<'a, Message> {
    // Portions must sum under u16::MAX (iced adds them as u16): scale to 1000.
    let total: f32 = parts.iter().map(|(w, _)| *w).sum::<f32>().max(f32::EPSILON);
    let mut r = row![].spacing(1).height(h);
    for (w, c) in parts {
        let c = *c;
        r = r.push(
            container(Space::new().height(h))
                .width(Length::FillPortion((w / total * 1000.0).max(1.0) as u16))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(c)),
                    border: Border { radius: 2.0.into(), ..Default::default() },
                    ..Default::default()
                }),
        );
    }
    r.into()
}

fn kv<'a>(k: &'static str, v: impl Into<String>, note: Option<&'static str>) -> Element<'a, Message> {
    row![
        container(text(k).size(12).color(t::text_secondary())).width(Length::Fill),
        text(v.into()).size(12).font(fonts::code()).color(t::text_primary()),
    ]
    .push(note.map(|n| text(n).size(10).color(t::text_faint())))
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

fn section_label<'a>(s: &'static str) -> Element<'a, Message> {
    container(text(s.to_uppercase()).size(10).color(t::text_faint())).padding([6, 0]).into()
}

// ---------- Transcript ----------

fn step_glyph(s: Step) -> (&'static str, Color) {
    match s {
        Step::Read => ("\u{25A4}", t::text_secondary()),   // ▤
        Step::Search => ("\u{2315}", t::text_secondary()), // ⌕
        Step::Edit(..) => ("\u{270E}", t::text_secondary()), // ✎
        Step::Bash => ("$", t::text_secondary()),
        Step::Agent(_) => ("\u{273B}", claude_orange()), // ✻
        Step::Think => ("\u{2026}", t::text_faint()),
    }
}

fn step_row<'a>(slot: usize, r: &'static Row, compact_agent: bool) -> Element<'a, Message> {
    let (g, gc) = step_glyph(r.step);
    let mut line = row![sym(g, gc, 11)].spacing(6).align_y(Alignment::Center);
    let what_color = if r.step == Step::Think { t::text_muted() } else { t::text_primary() };
    match r.step {
        Step::Agent(i) => {
            let s = &SUBS[i];
            line = line.push(container(nowrap(format!("{} · {}", s.kind, s.task), 12, t::text_primary())).width(Length::Fill));
            if !compact_agent {
                line = line.push(text(s.model).size(10).color(t::text_faint()));
            }
            line = line.push(text(s.took).size(10).color(t::text_faint()));
            line = line.push(dot(st_color(s.st), 6.0));
            line = line.push(text("\u{203A}").size(13).color(t::text_muted()));
            return button(line)
                .padding([3, 4])
                .width(Length::Fill)
                .on_press(m(ProtoMsg::Drill(slot, i + 1)))
                .style(plain)
                .into();
        }
        Step::Edit(a, d) => {
            line = line.push(container(nowrap(r.what, 12, what_color)).width(Length::Fill));
            line = line.push(text(format!("+{a}")).size(11).font(fonts::code()).color(t::priority_low()));
            line = line.push(text(format!("\u{2212}{d}")).size(11).font(fonts::code()).color(t::danger()));
        }
        _ => {
            let font = if r.step == Step::Bash { fonts::code() } else { fonts::active() };
            line = line.push(
                container(text(r.what).size(12).font(font).color(what_color).wrapping(iced::widget::text::Wrapping::None))
                    .clip(true)
                    .width(Length::Fill),
            );
            if !r.detail.is_empty() {
                line = line.push(text(r.detail).size(10).color(if r.st == St::Fail { t::danger() } else { t::text_faint() }));
            }
        }
    }
    if r.st == St::Running {
        line = line.push(dot(t::accent(), 6.0));
    }
    container(line).padding([3, 4]).into()
}

fn turn_block<'a>(slot: usize, turn: &'static Turn, compact: bool) -> Element<'a, Message> {
    let prompt = container(
        row![
            text("\u{276F}").size(11).font(fonts::SYMBOL).color(claude_orange()),
            text(turn.prompt).size(12).color(t::text_strong()),
        ]
        .spacing(6),
    )
    .padding([5, 6])
    .width(Length::Fill)
    .style(|_theme: &Theme| container::Style {
        background: Some(Background::Color(t::bg_card())),
        border: Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    });
    let mut col = column![
        row![
            text(turn.at).size(10).color(t::text_faint()),
            Space::new().width(Length::Fill),
            text(turn.took).size(10).color(t::text_faint()),
        ],
        prompt
    ]
    .spacing(3);
    let mut steps = Column::new().spacing(0).padding(iced::Padding { left: 8.0, ..Default::default() });
    for r in turn.rows {
        steps = steps.push(step_row(slot, r, compact));
    }
    col = col.push(steps);
    col.into()
}

fn earlier_button<'a>(slot: usize, hidden: usize) -> Element<'a, Message> {
    let open = EARLIER[slot].load(Ordering::Relaxed);
    let label = if open { "Hide earlier turns".to_string() } else { format!("Show {hidden} earlier turns") };
    button(text(label).size(11).color(t::text_muted()))
        .padding([2, 6])
        .on_press(m(ProtoMsg::Earlier(slot)))
        .style(plain)
        .into()
}

/// The session's Transcript body: earlier turns collapsed to one control.
fn transcript_body<'a>(slot: usize, compact: bool) -> Element<'a, Message> {
    let open = EARLIER[slot].load(Ordering::Relaxed);
    let mut col = Column::new().spacing(10);
    col = col.push(earlier_button(slot, TURNS.len() - 1));
    for (i, turn) in TURNS.iter().enumerate() {
        if i < TURNS.len() - 1 && !open {
            continue;
        }
        col = col.push(turn_block(slot, turn, compact));
    }
    col.into()
}

fn subagent_list<'a>(slot: usize) -> Element<'a, Message> {
    let mut col = Column::new().spacing(2);
    for (i, s) in SUBS.iter().enumerate() {
        let line = column![
            row![
                sym("\u{273B}", claude_orange(), 11),
                container(nowrap(format!("{} · {}", s.kind, s.task), 12, t::text_primary())).width(Length::Fill),
                dot(st_color(s.st), 6.0),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            row![
                Space::new().width(22),
                text(format!("{} · {} · {}", s.model, s.took, s.tokens)).size(10).color(t::text_faint()),
                Space::new().width(Length::Fill),
                est(s.cost),
            ]
            .spacing(4),
        ]
        .spacing(1);
        col = col.push(button(line).padding([4, 4]).width(Length::Fill).on_press(m(ProtoMsg::Drill(slot, i + 1))).style(plain));
    }
    col.into()
}

/// A Subagent's own Transcript, with back and its facts.
fn subagent_view<'a>(slot: usize, i: usize) -> Element<'a, Message> {
    let s = &SUBS[i];
    let back = button(row![text("\u{2039}").size(14), text("Back to session").size(11)].spacing(4).align_y(Alignment::Center))
        .padding([1, 6])
        .on_press(m(ProtoMsg::Drill(slot, 0)))
        .style(plain);
    let facts = column![
        row![sym("\u{273B}", claude_orange(), 12), text(format!("{} · {}", s.kind, s.task)).size(13).color(t::text_strong())]
            .spacing(6)
            .align_y(Alignment::Center),
        row![
            dot(st_color(s.st), 6.0),
            text(match s.st {
                St::Running => "Working",
                St::Ok => "Done",
                St::Fail => "Failed",
            })
            .size(11)
            .color(t::text_secondary()),
            text(format!("· {} · {}", s.model, s.took)).size(11).color(t::text_muted()),
        ]
        .spacing(5)
        .align_y(Alignment::Center),
        kv("Tokens", s.tokens, None),
        kv("Context", s.ctx, None),
        kv("Cost", s.cost, Some("estimate")),
    ]
    .spacing(4);
    let mut steps = Column::new().spacing(0);
    for r in s.rows {
        steps = steps.push(step_row(slot, r, true));
    }
    column![back, facts, iced::widget::rule::horizontal(1), steps].spacing(8).into()
}

// ---------- Context ----------

fn context_body<'a>(compact: bool) -> Element<'a, Message> {
    // Exact: used 128.4k, window 200k, buffer 33k. Categories: estimates.
    let used = 128.4;
    let buffer = 33.0;
    let free = 200.0 - used - buffer;
    let header = row![
        text("128.4k").size(20).font(fonts::code()).color(t::text_strong()),
        text("/ 200k").size(12).color(t::text_muted()),
        Space::new().width(Length::Fill),
        text("64%").size(12).color(t::text_secondary()),
    ]
    .spacing(6)
    .align_y(Alignment::End);
    let gauge = bar(&[(used, t::accent()), (buffer, t::warning()), (free, t::bg_card_focused())], 8.0);
    let exact = column![
        kv("Used", "128.4k", None),
        kv("Autocompact buffer", "33.0k", None),
        kv("Free", format!("{free:.1}k"), None),
    ]
    .spacing(3);
    let cats: [(&str, &str); 5] = [
        ("System prompt", "3.1k"),
        ("System tools", "14.2k"),
        ("MCP tools", "9.8k"),
        ("Memory files", "4.4k"),
        ("Messages", "96.9k"),
    ];
    let mut est_col = Column::new().spacing(3);
    for (k, v) in cats {
        est_col = est_col.push(
            row![
                container(text(k).size(12).color(t::text_muted())).width(Length::Fill),
                text(format!("~{v}")).size(12).font(fonts::code()).color(t::text_muted()),
            ]
            .spacing(6),
        );
    }
    let compaction = column![
        row![
            sym("\u{21E3}", t::warning(), 11),
            text("Compacted 13:58").size(12).color(t::text_primary()),
            Space::new().width(Length::Fill),
            text("171.2k \u{2192} 22.6k").size(11).font(fonts::code()).color(t::text_muted()),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ];
    let mut col = column![header, gauge, exact].spacing(8);
    col = col.push(section_label("Breakdown (estimate)"));
    col = col.push(est_col);
    if !compact {
        col = col.push(section_label("Compactions"));
        col = col.push(compaction);
    }
    col.into()
}

// ---------- Cache ----------

fn cache_body<'a>(compact: bool) -> Element<'a, Message> {
    let header = row![
        text("94%").size(20).font(fonts::code()).color(t::text_strong()),
        text("hit rate").size(12).color(t::text_muted()),
        Space::new().width(Length::Fill),
        est("~$3.42 session"),
    ]
    .spacing(6)
    .align_y(Alignment::End);
    let gauge = bar(&[(4100.0, t::priority_low()), (210.0, t::warning()), (12.4, t::accent())], 8.0);
    let totals = column![
        kv("Cache read", "4.10M", Some("~$2.05")),
        kv("Cache write 5m", "210.4k", Some("~$1.31")),
        kv("Cache write 1h", "0", None),
        kv("Input", "12.4k", Some("~$0.06")),
        kv("Output", "38.1k", Some("~$0.95")),
    ]
    .spacing(3);
    let ev = |g: &'static str, c: Color, what: &'static str, at: &'static str, cost: &'static str| -> Element<'a, Message> {
        row![
            sym(g, c, 11),
            container(nowrap(what, 12, t::text_primary())).width(Length::Fill),
            text(at).size(10).color(t::text_faint()),
            est(cost),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    let events = column![
        ev("\u{21BB}", t::warning(), "Rewritten after 6m idle · 118k", "14:31", "~$0.74"),
        ev("\u{2715}", t::danger(), "Dropped by compaction", "13:58", ""),
        ev("\u{21BB}", t::warning(), "Rewritten after 9m idle · 96k", "13:20", "~$0.60"),
    ]
    .spacing(4);
    let mut col = column![header, gauge, totals].spacing(8);
    col = col.push(section_label("Events"));
    col = col.push(if compact { column![ev("\u{21BB}", t::warning(), "Rewritten after 6m idle · 118k", "14:31", "~$0.74")].into() } else { Element::from(events) });
    col.into()
}

// ---------- pane shell ----------

fn scroll<'a>(body: Element<'a, Message>) -> Element<'a, Message> {
    crate::views::scrollbar::scrollable(container(body).padding(iced::Padding { right: 10.0, ..Default::default() }))
        .height(Length::Fill)
        .into()
}

fn pane<'a>(head: Element<'a, Message>, body: Element<'a, Message>) -> Element<'a, Message> {
    let inner = column![head, iced::widget::rule::horizontal(1), scroll(body)].spacing(6);
    let inner = container(inner)
        .padding(crate::terminal::panel::PANE_PADDING)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(t::base(t::bg_primary()))),
            ..Default::default()
        });
    crate::views::panel_card::card(inner, Length::Fill, Length::Fill)
}

/// One pane slot. `width` is the pane's laid-out width, from `responsive`.
pub fn view<'a>(slot: usize) -> Element<'a, Message> {
    iced::widget::responsive(move |size| {
        let compact = size.width < 340.0;
        match VARIANT.load(Ordering::Relaxed) {
            0 => variant_a(slot, compact),
            1 => variant_b(slot, compact),
            _ => variant_c(slot, compact),
        }
    })
    .into()
}

// ---------- A: three pane kinds ----------

const KINDS: [&str; 3] = ["Transcript", "Context", "Cache"];

fn variant_a<'a>(slot: usize, compact: bool) -> Element<'a, Message> {
    let kind = KIND[slot].load(Ordering::Relaxed);
    let drill = DRILL[slot].load(Ordering::Relaxed);
    let s = session(slot);
    let kind_btn = button(
        row![text(KINDS[kind]).size(12).color(t::text_strong()), text("\u{25BE}").size(9).font(fonts::SYMBOL).color(t::text_muted())]
            .spacing(4)
            .align_y(Alignment::Center),
    )
    .padding([1, 6])
    .on_press(m(ProtoMsg::CycleKind(slot)))
    .style(chip_style(true));
    let mut head = row![kind_btn].spacing(6).align_y(Alignment::Center);
    head = head.push(container(nowrap(s.name, 11, t::text_muted())).width(Length::Fill));
    if !compact {
        head = head.push(est("~$3.42"));
    }
    head = head.push(follow_chip(slot));
    let body: Element<'a, Message> = match (kind, drill) {
        (0, 0) => {
            let mut c = column![transcript_body(slot, compact)].spacing(10);
            c = c.push(section_label("Subagents · 2"));
            c = c.push(subagent_list(slot));
            c.into()
        }
        (0, d) => subagent_view(slot, d - 1),
        (1, _) => context_body(compact),
        _ => cache_body(compact),
    };
    pane(head.into(), body)
}

// ---------- B: one pane, tabs ----------

fn variant_b<'a>(slot: usize, compact: bool) -> Element<'a, Message> {
    let tab = TAB[slot].load(Ordering::Relaxed);
    let drill = DRILL[slot].load(Ordering::Relaxed);
    let s = session(slot);
    let title = row![
        sym("\u{273B}", claude_orange(), 12),
        container(nowrap(s.name, 13, t::text_strong())).width(Length::Fill),
        est("~$3.42"),
        follow_chip(slot),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let mut meta = row![status_line()].spacing(6).align_y(Alignment::Center);
    if !compact {
        meta = meta.push(text(format!("· {} · {} · {}", s.model, s.folder, s.where_)).size(11).color(t::text_faint()));
    }
    let labels: [String; 4] = [
        "Transcript".into(),
        if compact { "Subagents".into() } else { "Subagents 2".into() },
        "Context".into(),
        "Cache".into(),
    ];
    let mut tabs = row![].spacing(2);
    for (i, l) in labels.iter().enumerate() {
        tabs = tabs.push(button(text(l.clone()).size(11)).padding([2, 7]).on_press(m(ProtoMsg::Tab(slot, i))).style(chip_style(i == tab)));
    }
    let head = column![title, meta, tabs].spacing(5);
    let body: Element<'a, Message> = match (tab, drill) {
        (0 | 1, d) if d > 0 => subagent_view(slot, d - 1),
        (0, _) => transcript_body(slot, compact),
        (1, _) => subagent_list(slot),
        (2, _) => context_body(compact),
        _ => cache_body(compact),
    };
    pane(head.into(), body)
}

// ---------- C: one pane, gauges + transcript ----------

fn gauge_tile<'a>(slot: usize, which: usize, label: &'static str, value: &'static str, parts: &[(f32, Color)]) -> Element<'a, Message> {
    let open = EXPAND[slot].load(Ordering::Relaxed) == which;
    let content = column![
        row![
            text(label).size(10).color(t::text_muted()),
            Space::new().width(Length::Fill),
            text(value).size(11).font(fonts::code()).color(t::text_primary()),
        ]
        .spacing(4),
        bar(parts, 4.0),
    ]
    .spacing(3);
    button(content).padding([4, 6]).width(Length::Fill).on_press(m(ProtoMsg::Expand(slot, which))).style(chip_style(open)).into()
}

fn variant_c<'a>(slot: usize, compact: bool) -> Element<'a, Message> {
    let expand = EXPAND[slot].load(Ordering::Relaxed);
    let drill = DRILL[slot].load(Ordering::Relaxed);
    let s = session(slot);
    let title = row![
        sym("\u{273B}", claude_orange(), 12),
        container(nowrap(s.name, 12, t::text_strong())).width(Length::Fill),
        status_line(),
        follow_chip(slot),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let ctx = gauge_tile(slot, 1, "Context", "64%", &[(128.4, t::accent()), (33.0, t::warning()), (38.6, t::bg_card_focused())]);
    let cache = gauge_tile(slot, 2, "Cache hit", "94%", &[(94.0, t::priority_low()), (6.0, t::bg_card_focused())]);
    let cost = container(
        column![text("Cost").size(10).color(t::text_muted()), text("~$3.42").size(11).font(fonts::code()).color(t::text_primary())].spacing(1),
    )
    .padding([4, 6]);
    let gauges: Element<'a, Message> = if compact {
        column![row![ctx, cache].spacing(4), row![Space::new().width(Length::Fill), cost]].spacing(2).into()
    } else {
        row![ctx, cache, cost].spacing(4).align_y(Alignment::Center).into()
    };
    let head = column![title, gauges].spacing(5);
    let detail: Option<Element<'a, Message>> = match expand {
        1 => Some(container(context_body(compact)).padding(8).style(card_style).into()),
        2 => Some(container(cache_body(compact)).padding(8).style(card_style).into()),
        _ => None,
    };
    let body: Element<'a, Message> = if drill > 0 {
        subagent_view(slot, drill - 1)
    } else {
        column![].spacing(10).push(detail).push(transcript_body(slot, compact)).into()
    };
    pane(head.into(), body)
}

fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(t::bg_card())),
        border: Border { radius: 6.0.into(), ..Default::default() },
        ..Default::default()
    }
}

// ---------- floating switcher ----------

pub fn switcher<'a>() -> Element<'a, Message> {
    let v = VARIANT.load(Ordering::Relaxed);
    let on = ON.load(Ordering::Relaxed);
    let btn = |label: &'static str, msg: ProtoMsg| {
        button(text(label).size(13).color(Color::WHITE))
            .on_press(m(msg))
            .padding([4, 10])
            .style(|_theme: &Theme, s| button::Style {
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
            btn(if on { "Claude panes: on" } else { "Claude panes: off" }, ProtoMsg::Toggle),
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
