//! A session's Transcript as the Claude pane draws it (project 348): turns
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
use crate::claude::held::{Held, HeldRows, ScrollUi, SessionUi, Transcripts, TurnSlice, INITIAL_TURNS, REVEAL_CHUNK};
use crate::claude::transcript::rows::{Row, Step};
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
}

/// Everything the pane's Transcript draws for one session.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptView {
    pub session_id: String,
    pub rows: Held,
    pub ui: SessionUi,
}

impl TranscriptView {
    pub fn new(store: &Transcripts, session_id: &str) -> TranscriptView {
        TranscriptView {
            session_id: session_id.to_string(),
            rows: store.rows(&crate::claude::held::Key::main(session_id)),
            ui: store.ui_of(session_id),
        }
    }
}

/// The scroll area's id: one per session, shared by whatever it shows.
pub fn scroll_id(session_id: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!("claude-transcript-{session_id}"))
}

/// The pane's Transcript.
pub fn view<'a>(v: &TranscriptView) -> Element<'a, Message> {
    match v.rows.get() {
        Some(rows) if !rows.is_empty() => transcript(&v.session_id, rows, v.ui.current()),
        _ => container(text("No messages yet").size(12).color(t::text_muted()))
            .center_x(Length::Fill)
            .padding(16)
            .into(),
    }
}

/// A Transcript from its rows: the newest turns (plus any the reader
/// revealed) in a scroll area that reports where it is.
pub fn transcript<'a>(session_id: &str, rows: &HeldRows, scroll: &ScrollUi) -> Element<'a, Message> {
    let total = rows.turn_count();
    let shown = (INITIAL_TURNS + scroll.extra_turns).min(total);
    let first = total - shown;
    let mut col = Column::new().spacing(10).padding(iced::Padding { right: 8.0, ..Default::default() });
    if first > 0 {
        col = col.push(earlier_button(session_id, first));
    }
    for i in first..total {
        if let Some(turn) = rows.turn(i) {
            col = col.push(turn_block(turn));
        }
    }
    let id = session_id.to_string();
    crate::views::scrollbar::scrollable(col)
        .id(scroll_id(session_id))
        .width(Length::Fill)
        .height(Length::Fill)
        .on_scroll(move |vp| {
            let max = (vp.content_bounds().height - vp.bounds().height).max(0.0);
            let offset = vp.absolute_offset().y;
            Message::ClaudeTranscript(Msg::Scrolled {
                session_id: id.clone(),
                offset,
                at_bottom: max - offset <= AT_BOTTOM_SLACK,
            })
        })
        .into()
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

fn turn_block<'a>(turn: TurnSlice<'_>) -> Element<'a, Message> {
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
        steps = steps.push(step_row(r));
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
    crate::claude::pane::elapsed((ms / 1000) as i64)
}

/// The last parts of a path, so the file name stays visible in a narrow pane.
fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 3 {
        return path.to_string();
    }
    format!("\u{2026}/{}", parts[parts.len() - 3..].join("/"))
}

fn step_row<'a>(r: &Row) -> Element<'a, Message> {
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
            if let Some(model) = &s.model {
                line = line.push(text(model.clone()).size(10).color(t::text_faint()));
            }
            if let Some(ms) = s.duration_ms {
                line = line.push(text(duration_text(ms)).size(10).color(t::text_faint()));
            }
            use crate::claude::transcript::rows::SubagentStatus;
            let status = match s.status {
                SubagentStatus::Running => t::accent(),
                SubagentStatus::Finished => t::priority_low(),
            };
            line = line.push(dot(status));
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
