//! The sidebar's Terminals section: every Open Terminal in every open Tab,
//! pinned between the scrolling team list and the footer. It only draws the
//! rows `crate::terminal_list` already ordered; it has no keyboard focus.

use std::time::Instant;

use iced::widget::{button, column, container, row, Column};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::terminal::age::compact_age;
use crate::terminal_list::{Dot, ProgramKind, TerminalList, TerminalRow};
use crate::theme as t;
use crate::views::text;

/// Rows shown before the section scrolls inside itself.
pub const MAX_ROWS: usize = 6;
const ROW_HEIGHT: f32 = 40.0;
const ROW_INSET: f32 = 8.0;

/// The body's height for `rows` rows: the rows, capped at `MAX_ROWS`.
pub fn body_height(rows: usize) -> f32 {
    rows.min(MAX_ROWS) as f32 * ROW_HEIGHT
}

/// The header's counts in display order, empty buckets left out.
pub fn header_counts(list: &TerminalList) -> Vec<(Dot, usize)> {
    [
        (Dot::NeedsYou, list.counts.needs_you),
        (Dot::Working, list.counts.working),
        (Dot::Idle, list.counts.idle),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .collect()
}

pub fn dot_color(dot: Dot) -> Color {
    match dot {
        Dot::NeedsYou => t::warning(),
        Dot::NeedsYouError => t::danger(),
        Dot::Working => t::accent(),
        Dot::Idle => t::text_muted(),
    }
}

fn dot<'a>(c: Color) -> Element<'a, Message> {
    container(iced::widget::Space::new().width(7).height(7))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn counted<'a>(n: usize, c: Color) -> Element<'a, Message> {
    row![dot(c), text(n.to_string()).size(11).color(t::text_muted())]
        .spacing(3)
        .align_y(Alignment::Center)
        .into()
}

/// The chevron: down while the rows show, right while collapsed.
pub fn chevron(collapsed: bool) -> &'static str {
    if collapsed {
        "\u{25B8}"
    } else {
        "\u{25BE}"
    }
}

fn header_style(_theme: &Theme, status: button::Status) -> button::Style {
    let c = t::bg_card_focused();
    button::Style {
        background: if matches!(status, button::Status::Hovered) {
            Some(Background::Color(Color { a: c.a * 0.5, ..c }))
        } else {
            None
        },
        text_color: t::text_primary(),
        border: Border { radius: 6.0.into(), ..Default::default() },
        ..Default::default()
    }
}

/// The header toggles the rows. Its counts show open or collapsed.
fn header<'a>(list: &TerminalList, collapsed: bool) -> Element<'a, Message> {
    let mut counts = row![].spacing(8).align_y(Alignment::Center);
    for (d, n) in header_counts(list) {
        counts = counts.push(counted(n, dot_color(d)));
    }
    button(
        row![
            text(chevron(collapsed)).size(10).font(crate::fonts::SYMBOL).color(t::text_muted()),
            text("Terminals").size(12).color(t::text_muted()),
            iced::widget::space::horizontal(),
            counts,
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .on_press(Message::ToggleTerminalsSection)
    .padding([10, 14])
    .width(Length::Fill)
    .style(header_style)
    .into()
}

/// The official Claude mark, fetched unmodified from Anthropic's own site:
/// https://claude.ai/favicon.svg (same file at https://claude.com/favicon.svg).
/// Never redraw or approximate it; replace the file with a newer official one.
const CLAUDE_MARK: &[u8] = include_bytes!("../../assets/claude-mark.svg");
const MARK_SIZE: f32 = 14.0;

fn claude_mark<'a>() -> Element<'a, Message> {
    static HANDLE: std::sync::OnceLock<iced::widget::svg::Handle> = std::sync::OnceLock::new();
    let handle = HANDLE.get_or_init(|| iced::widget::svg::Handle::from_memory(CLAUDE_MARK)).clone();
    iced::widget::svg(handle).width(MARK_SIZE).height(MARK_SIZE).into()
}

/// The program's mark: the Claude mark for Claude Code, the generic terminal
/// glyph for everything else.
fn mark<'a>(kind: ProgramKind) -> Element<'a, Message> {
    match kind {
        ProgramKind::Claude => claude_mark(),
        ProgramKind::Generic => text(">_").size(13).font(crate::fonts::SYMBOL).color(t::text_secondary()).into(),
    }
}

/// The second line: the Tab's title, then what the Terminal is on.
pub fn second_line(r: &TerminalRow) -> String {
    if r.middle.is_empty() {
        r.tab_title.clone()
    } else {
        format!("{} \u{b7} {}", r.tab_title, r.middle)
    }
}

fn row_view<'a>(r: &TerminalRow, now: Instant) -> Element<'a, Message> {
    let icon = row![mark(r.kind), dot(dot_color(r.dot))].spacing(2).align_y(Alignment::End).width(24);
    let lines = column![
        row![
            text(r.name.clone()).size(13).color(t::text_primary()).wrapping(text::Wrapping::None),
            iced::widget::space::horizontal(),
            text(compact_age(now.saturating_duration_since(r.entered))).size(11).color(t::text_faint()),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        container(text(second_line(r)).size(11).color(t::text_muted()).wrapping(text::Wrapping::None)).clip(true),
    ]
    .spacing(1)
    .width(Length::Fill);
    let bar = if r.current { t::accent() } else { Color::TRANSPARENT };
    let content = row![
        container(iced::widget::Space::new().width(3).height(28)).style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(bar)),
            border: Border { radius: 2.0.into(), ..Default::default() },
            ..Default::default()
        }),
        icon,
        lines,
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    // A plain button: only a left click picks, so a right click does nothing.
    button(content)
        .on_press(Message::PickTerminal(r.id))
        .padding([0, 6])
        .height(ROW_HEIGHT)
        .width(Length::Fill)
        .style(header_style)
        .into()
}

/// The section, or `None` when no Terminal is open (it takes no space then).
pub fn view<'a>(list: &TerminalList, collapsed: bool, now: Instant) -> Option<Element<'a, Message>> {
    if list.rows.is_empty() {
        return None;
    }
    let mut col = column![iced::widget::rule::horizontal(1), header(list, collapsed)];
    if !collapsed {
        col = col.push(rows_body(list, now));
    }
    Some(
        container(col)
            .padding([0.0, ROW_INSET])
            .width(Length::Fill)
            .style(|_theme: &Theme| container::Style { background: t::repaint(t::bg_menu()), ..Default::default() })
            .into(),
    )
}

/// The rows, scrolling inside a fixed height once there are more than six.
fn rows_body<'a>(list: &TerminalList, now: Instant) -> Element<'a, Message> {
    let mut body = Column::new().spacing(0);
    let mut prev = None;
    for r in &list.rows {
        if prev.is_some_and(|b| b != r.bucket) {
            body = body.push(container(iced::widget::rule::horizontal(1)).padding([3, 14]));
        }
        prev = Some(r.bucket);
        body = body.push(row_view(r, now));
    }
    crate::views::scrollbar::scrollable(body).height(Length::Fixed(body_height(list.rows.len()) + 14.0)).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_list::BucketCounts;

    fn list(needs_you: usize, working: usize, idle: usize) -> TerminalList {
        TerminalList { rows: Vec::new(), counts: BucketCounts { needs_you, working, idle } }
    }

    #[test]
    fn header_counts_skip_empty_buckets() {
        assert_eq!(header_counts(&list(2, 0, 1)), vec![(Dot::NeedsYou, 2), (Dot::Idle, 1)]);
        assert!(header_counts(&list(0, 0, 0)).is_empty());
    }

    #[test]
    fn body_scrolls_after_six_rows() {
        assert_eq!(body_height(3), 3.0 * ROW_HEIGHT);
        assert_eq!(body_height(6), body_height(40));
    }

    fn row(tab: &str, middle: &str) -> TerminalRow {
        TerminalRow {
            id: crate::terminal::TerminalId(1),
            tab_id: Default::default(),
            bucket: crate::terminal_list::Bucket::Idle,
            entered: Instant::now(),
            kind: ProgramKind::Generic,
            dot: Dot::Idle,
            name: "zsh".into(),
            tab_title: tab.into(),
            middle: middle.into(),
            current: false,
        }
    }

    #[test]
    fn second_line_is_tab_then_middle() {
        assert_eq!(second_line(&row("JAIT App", "cargo")), "JAIT App \u{b7} cargo");
        assert_eq!(second_line(&row("JAIT App", "")), "JAIT App");
    }

    #[test]
    fn chevron_points_down_open_and_right_collapsed() {
        assert_eq!(chevron(false), "\u{25BE}");
        assert_eq!(chevron(true), "\u{25B8}");
    }

    #[test]
    fn no_rows_means_no_section() {
        assert!(view(&list(0, 0, 0), false, Instant::now()).is_none());
    }
}
