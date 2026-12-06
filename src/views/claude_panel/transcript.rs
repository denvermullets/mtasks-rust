//! A session's Transcript as the Claude panel draws it (project 348): turns
//! under each prompt, with time and duration, and compact step rows (think,
//! search, read, edit +/-, bash exit, Subagent). Read-only.
//!
//! The list is lazy: only the newest turns are built (older ones sit behind
//! "Show N earlier turns"), and a turn with very many steps shows its newest.
//!
//! `transcript(session_id, rows, scroll)` renders any Transcript from a rows
//! holder (`claude::held::HeldRows`), so the session archive can reuse it for
//! an ended session read from its file (JRST-743).

use chrono::{DateTime, Local, Utc};
use iced::widget::{button, container, row, Column, Space};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::claude::held::{Key, Held, HeldRows, ScrollUi, SessionUi, Transcripts, TurnSlice, INITIAL_TURNS, REVEAL_CHUNK};
use crate::claude::transcript::rows::{Row, Step, SubagentStatus, SubagentStep};
use crate::claude::watcher::SubagentGauges;
use crate::theme as t;
use crate::views::text;

/// Steps built for one turn (its newest); a turn with more says so.
pub const MAX_STEPS: usize = 150;

/// What the reader did in a Transcript.
#[derive(Debug, Clone)]
pub enum Msg {
    /// "Show N earlier turns" on the session's Transcript.
    ShowEarlier(String),
    /// The scroll area moved: the absolute offset, and whether it is at the end.
    Scrolled { session_id: String, offset: f32, at_bottom: bool },
    /// A Subagent row: open its Transcript in this panel.
    Drill { session_id: String, agent_id: String },
    /// "Back to session".
    Back(String),
}

/// Everything the panel's Transcript draws for one session.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptView {
    pub session_id: String,
    pub rows: Held,
    pub ui: SessionUi,
    /// The Subagent whose Transcript replaces the session's, when open.
    pub drill: Option<DrillView>,
    /// The session ended and Claude Code no longer keeps its file.
    pub gone: bool,
}

/// A Subagent's Transcript with its facts.
#[derive(Debug, Clone, PartialEq)]
pub struct DrillView {
    pub rows: Held,
    /// The session's row for it: model, status, duration, tokens.
    pub step: Option<SubagentStep>,
    pub stats: Option<SubagentGauges>,
}

impl TranscriptView {
    pub fn new(store: &Transcripts, session_id: &str) -> TranscriptView {
        let ui = store.ui_of(session_id);
        let rows = store.rows(&Key::main(session_id));
        let drill = ui.drill.as_ref().map(|agent| DrillView {
            rows: store.rows(&Key::agent(session_id, agent)),
            step: rows.get().and_then(|r| {
                r.rows().iter().find_map(|row| match row {
                    Row::Step { step: Step::Subagent(s), .. } if s.agent_id.as_deref() == Some(agent) => {
                        Some(s.clone())
                    }
                    _ => None,
                })
            }),
            stats: store.stats(session_id),
        });
        TranscriptView { session_id: session_id.to_string(), rows, ui, drill, gone: store.is_gone(session_id) }
    }
}

/// The scroll area's id: one per session, shared by whatever it shows.
pub fn scroll_id(session_id: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!("claude-transcript-{session_id}"))
}

/// The panel's Transcript.
/// `narrow`: Subagent rows drop the model (see `super::is_narrow`).
pub fn view<'a>(v: &TranscriptView, narrow: bool) -> Element<'a, Message> {
    if let Some(d) = &v.drill {
        return drill_view(&v.session_id, d, &v.ui.sub, narrow);
    }
    match v.rows.get() {
        Some(rows) if !rows.is_empty() => list(&v.session_id, Some(rows), v.ui.current(), narrow),
        _ if v.gone => container(text(crate::claude::kept::GONE_TEXT).size(12).color(t::text_muted())).padding(16).into(),
        rows => list(&v.session_id, rows, v.ui.current(), narrow),
    }
}

fn list<'a>(session_id: &str, rows: Option<&HeldRows>, scroll: &ScrollUi, narrow: bool) -> Element<'a, Message> {
    match rows {
        Some(rows) if !rows.is_empty() => transcript_with(session_id, rows, scroll, narrow, true),
        _ => container(text("No messages yet").size(12).color(t::text_muted()))
            .center_x(Length::Fill)
            .padding(16)
            .into(),
    }
}

/// A Subagent's Transcript under "Back to session" and its facts.
fn drill_view<'a>(session_id: &str, d: &DrillView, scroll: &ScrollUi, narrow: bool) -> Element<'a, Message> {
    let back = button(row![text("\u{2039}").size(14), text("Back to session").size(11)].spacing(4).align_y(Alignment::Center))
        .padding([1, 6])
        .on_press(Message::ClaudeTranscript(Msg::Back(session_id.to_string())))
        .style(plain);
    let step = d.step.as_ref();
    let name = step.and_then(|s| s.description.clone()).unwrap_or_else(|| "Subagent".into());
    let (status, colour) = match step.map(|s| s.status) {
        Some(SubagentStatus::Finished) => ("Done", t::priority_low()),
        _ => ("Working", t::accent()),
    };
    let model = step.and_then(|s| s.model.clone()).filter(|_| !narrow);
    let gauges = d.stats.as_ref().map(|g| &g.gauges);
    // Known once it finished (the watcher totals a Subagent's tokens then).
    let tokens = step.and_then(|s| s.tokens);
    let context =
        gauges.and_then(|g| g.context.as_ref()).map(|c| format!("{:.0}% of {}", c.percent_used, compact_tokens(c.window)));
    let cost = gauges.map(|g| match g.cost_usd {
        Some(usd) => format!("~${usd:.2}"),
        None => "unavailable".to_string(),
    });
    let mut facts = Column::new().spacing(4).push(
        row![sym("\u{273B}", claude_orange()), text(name).size(13).color(t::text_strong())]
            .spacing(6)
            .align_y(Alignment::Center),
    );
    let took = step.and_then(|s| s.duration_ms).map(|ms| format!(" \u{b7} {}", duration_text(ms))).unwrap_or_default();
    facts = facts.push(
        row![
            dot(colour),
            text(status).size(11).color(t::text_secondary()),
            text(format!("\u{b7} {}{took}", model.unwrap_or_default())).size(11).color(t::text_muted()),
        ]
        .spacing(5)
        .align_y(Alignment::Center),
    );
    for (label, value) in [("Tokens", tokens.map(compact_tokens)), ("Context", context), ("Est. cost", cost)] {
        if let Some(value) = value {
            facts = facts.push(
                row![
                    container(text(label).size(11).color(t::text_muted())).width(70),
                    text(value).size(11).color(t::text_primary())
                ]
                .spacing(6),
            );
        }
    }
    iced::widget::column![back, facts, iced::widget::rule::horizontal(1), list(session_id, d.rows.get(), scroll, narrow)]
        .spacing(8)
        .height(Length::Fill)
        .into()
}

/// "1.2M", "128k", "950".
fn compact_tokens(n: u64) -> String {
    match n {
        1_000_000.. => format!("{:.1}M", n as f64 / 1e6),
        10_000.. => format!("{}k", n / 1000),
        1_000.. => format!("{:.1}k", n as f64 / 1e3),
        _ => n.to_string(),
    }
}

/// A Transcript from its rows: the newest turns (plus any the reader
/// revealed) in a scroll area that reports where it is.
/// Subagent rows are plain here (no drill-in): only the panel can open one.
pub fn transcript<'a>(session_id: &str, rows: &HeldRows, scroll: &ScrollUi) -> Element<'a, Message> {
    transcript_with(session_id, rows, scroll, false, false)
}

fn transcript_with<'a>(session_id: &str, rows: &HeldRows, scroll: &ScrollUi, narrow: bool, drill: bool) -> Element<'a, Message> {
    let total = rows.turn_count();
    let shown = (INITIAL_TURNS + scroll.extra_turns).min(total);
    let first = total - shown;
    let mut col = Column::new().spacing(10).padding(iced::Padding { right: 8.0, ..Default::default() });
    if first > 0 {
        col = col.push(earlier_button(session_id, first));
    }
    for i in first..total {
        if let Some(turn) = rows.turn(i) {
            col = col.push(turn_block(session_id, turn, narrow, drill));
        }
    }
    let id = session_id.to_string();
    let track = scroll.track.clone();
    let was_at_bottom = scroll.at_bottom;
    let list = crate::views::scrollbar::scrollable(Element::from(col).map(Some))
        .id(scroll_id(session_id))
        .width(Length::Fill)
        .height(Length::Fill)
        .on_scroll(move |vp| {
            let max = (vp.content_bounds().height - vp.bounds().height).max(0.0);
            let offset = vp.absolute_offset().y;
            track.set(offset);
            scroll_message(&id, was_at_bottom, offset, max)
        });
    crate::views::publish_some::publish_some(list).into()
}

/// The message for a scroll event, if the app needs to hear of it: only when
/// the view crossed into or out of "at the end" (the one fact `update` uses).
/// The offset itself goes to the [`ScrollTrack`](crate::claude::held::ScrollTrack).
fn scroll_message(session_id: &str, was_at_bottom: bool, offset: f32, max_offset: f32) -> Option<Message> {
    let at_bottom = max_offset - offset <= AT_BOTTOM_SLACK;
    (at_bottom != was_at_bottom)
        .then(|| Message::ClaudeTranscript(Msg::Scrolled { session_id: session_id.to_string(), offset, at_bottom }))
}

/// How far from the end still counts as being at the end, in pixels.
const AT_BOTTOM_SLACK: f32 = 4.0;

fn earlier_button<'a>(session_id: &str, hidden: usize) -> Element<'a, Message> {
    let label = if hidden <= REVEAL_CHUNK {
        format!("Show {hidden} earlier turns")
    } else {
        format!("Show {REVEAL_CHUNK} earlier turns ({hidden} hidden)")
    };
    button(text(label).size(11).color(t::text_muted()))
        .padding([2, 6])
        .on_press(Message::ClaudeTranscript(Msg::ShowEarlier(session_id.to_string())))
        .style(plain)
        .into()
}

fn claude_orange() -> Color {
    Color::from_rgb(0.85, 0.47, 0.34)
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

fn sym<'a>(glyph: &'static str, colour: Color) -> Element<'a, Message> {
    container(text(glyph).size(11).font(crate::fonts::SYMBOL).color(colour))
        .width(16)
        .align_x(Alignment::Center)
        .into()
}

fn nowrap<'a>(s: impl Into<String>, size: f32, colour: Color) -> Element<'a, Message> {
    container(text(s.into()).size(size).color(colour).wrapping(iced::widget::text::Wrapping::None))
        .clip(true)
        .width(Length::Fill)
        .into()
}

fn dot<'a>(colour: Color) -> Element<'a, Message> {
    container(Space::new().width(6).height(6))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(colour)),
            border: Border { radius: 3.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn turn_block<'a>(session_id: &str, turn: TurnSlice<'_>, narrow: bool, drill: bool) -> Element<'a, Message> {
    let mut col = Column::new().spacing(3);
    if let Some(Row::Prompt { text: prompt, time, duration_ms, .. }) = turn.prompt {
        let took = duration_ms.filter(|d| *d > 0).or_else(|| span_ms(*time, turn.steps));
        let meta = row![
            text(time_text(*time)).size(10).color(t::text_faint()),
            Space::new().width(Length::Fill),
            text(took.map(duration_text).unwrap_or_default()).size(10).color(t::text_faint()),
        ];
        let prompt = container(
            row![
                text("\u{276F}").size(11).font(crate::fonts::SYMBOL).color(claude_orange()),
                text(prompt.clone()).size(12).color(t::text_strong()),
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
        col = col.push(meta).push(prompt);
    }
    let hidden = turn.steps.len().saturating_sub(MAX_STEPS);
    let mut steps = Column::new().padding(iced::Padding { left: 8.0, ..Default::default() });
    if hidden > 0 {
        steps = steps.push(
            container(text(format!("{hidden} earlier steps")).size(10).color(t::text_faint())).padding([3, 4]),
        );
    }
    for r in &turn.steps[hidden..] {
        steps = steps.push(step_row(drill.then_some(session_id), r, narrow));
    }
    col.push(steps).into()
}

/// The span from the prompt to the turn's last step, while Claude has not
/// written the turn's own duration.
fn span_ms(prompt_time: Option<DateTime<Utc>>, steps: &[Row]) -> Option<u64> {
    let start = prompt_time?;
    let end = steps.iter().rev().find_map(|r| match r {
        Row::Step { time, .. } => *time,
        _ => None,
    })?;
    Some((end - start).num_milliseconds().max(0) as u64)
}

fn time_text(time: Option<DateTime<Utc>>) -> String {
    time.map(|t| t.with_timezone(&Local).format("%H:%M").to_string()).unwrap_or_default()
}

/// "40s", "12m 40s", "1h 05m".
pub fn duration_text(ms: u64) -> String {
    crate::claude::panel::elapsed((ms / 1000) as i64)
}

/// The last parts of a path, so the file name stays visible in a narrow panel.
fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 {
        return path.to_string();
    }
    format!("\u{2026}/{}", parts[parts.len() - 3..].join("/"))
}

fn step_row<'a>(session_id: Option<&str>, r: &Row, narrow: bool) -> Element<'a, Message> {
    let Row::Step { step, .. } = r else { return Space::new().into() };
    let secondary = t::text_secondary();
    let mut line = row![].spacing(6).align_y(Alignment::Center);
    match step {
        Step::Think => {
            line = line.push(sym("\u{2026}", t::text_faint())).push(nowrap("Thinking", 12.0, t::text_muted()));
        }
        Step::Search { query } => {
            line = line
                .push(sym("\u{2315}", secondary))
                .push(nowrap(query.clone().unwrap_or_else(|| "Search".into()), 12.0, t::text_primary()));
        }
        Step::Read { path } => {
            line = line.push(sym("\u{25A4}", secondary)).push(nowrap(
                path.as_deref().map(short_path).unwrap_or_else(|| "Read".into()),
                12.0,
                t::text_primary(),
            ));
        }
        Step::Edit { path, added, removed } => {
            line = line
                .push(sym("\u{270E}", secondary))
                .push(nowrap(
                    path.as_deref().map(short_path).unwrap_or_else(|| "Edit".into()),
                    12.0,
                    t::text_primary(),
                ))
                .push(text(format!("+{added}")).size(11).font(crate::fonts::code()).color(t::priority_low()))
                .push(text(format!("\u{2212}{removed}")).size(11).font(crate::fonts::code()).color(t::danger()));
        }
        Step::Bash { command, exit } => {
            line = line.push(sym("$", secondary)).push(container(
                text(command.clone().unwrap_or_else(|| "bash".into()))
                    .size(12)
                    .font(crate::fonts::code())
                    .color(t::text_primary())
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .clip(true)
            .width(Length::Fill));
            line = match exit {
                Some(0) => line,
                Some(code) => line.push(text(format!("exit {code}")).size(10).color(t::danger())),
                None => line.push(dot(t::accent())),
            };
        }
        Step::Subagent(s) => {
            let name = s.description.clone().unwrap_or_else(|| "Subagent".into());
            line = line.push(sym("\u{273B}", claude_orange())).push(nowrap(name, 12.0, t::text_primary()));
            if let Some(model) = s.model.as_ref().filter(|_| !narrow) {
                line = line.push(text(model.clone()).size(10).color(t::text_faint()));
            }
            if let Some(ms) = s.duration_ms {
                line = line.push(text(duration_text(ms)).size(10).color(t::text_faint()));
            }
            let status = match s.status {
                SubagentStatus::Running => t::accent(),
                SubagentStatus::Finished => t::priority_low(),
            };
            line = line.push(dot(status));
            // Picking a linked Subagent opens its Transcript in this panel.
            if let (Some(agent_id), Some(session_id)) = (&s.agent_id, session_id) {
                line = line.push(text("\u{203A}").size(13).color(t::text_muted()));
                return button(line)
                    .padding([3, 4])
                    .width(Length::Fill)
                    .on_press(Message::ClaudeTranscript(Msg::Drill {
                        session_id: session_id.to_string(),
                        agent_id: agent_id.clone(),
                    }))
                    .style(plain)
                    .into();
            }
        }
        Step::Other { name } => {
            line = line.push(sym("\u{b7}", secondary)).push(nowrap(name.clone(), 12.0, t::text_muted()));
        }
    }
    container(line).padding([3, 4]).width(Length::Fill).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_only_messages_when_at_the_end_changes() {
        // Wheel ticks while away from the end, or while staying at it: silent.
        assert!(scroll_message("s", false, 100.0, 1000.0).is_none());
        assert!(scroll_message("s", false, 500.0, 1000.0).is_none());
        assert!(scroll_message("s", true, 998.0, 1000.0).is_none());
        // Leaving the end, then reaching it again.
        let left = scroll_message("s", true, 900.0, 1000.0);
        assert!(matches!(left, Some(Message::ClaudeTranscript(Msg::Scrolled { at_bottom: false, .. }))));
        let back = scroll_message("s", false, 997.0, 1000.0);
        assert!(matches!(back, Some(Message::ClaudeTranscript(Msg::Scrolled { at_bottom: true, .. }))));
    }

    #[test]
    fn long_paths_keep_their_last_three_parts() {
        assert_eq!(short_path("src/a.rs"), "src/a.rs");
        assert_eq!(short_path("/Users/me/dev/proj/src/views/a.rs"), "\u{2026}/src/views/a.rs");
    }

    #[test]
    fn a_turn_without_a_written_duration_spans_to_its_last_step() {
        use chrono::TimeZone;
        let at = |s: i64| Some(Utc.timestamp_opt(1_700_000_000 + s, 0).unwrap());
        let steps = [Row::Step { seq: 1, time: at(95), step: Step::Think }];
        assert_eq!(span_ms(at(0), &steps), Some(95_000));
        assert_eq!(span_ms(None, &steps), None);
    }
}
