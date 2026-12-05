//! The sidebar's Terminals section: every Open Terminal in every open Tab,
//! pinned between the scrolling team list and the footer. It only draws the
//! rows `crate::terminal_list` already ordered; it has no keyboard focus.

use iced::widget::{column, container, row, Column};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::terminal_list::{Dot, TerminalList, TerminalRow};
use crate::theme as t;
use crate::views::text;

/// Rows shown before the section scrolls inside itself.
pub const MAX_ROWS: usize = 6;
const ROW_HEIGHT: f32 = 24.0;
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

fn header<'a>(list: &TerminalList) -> Element<'a, Message> {
    let mut counts = row![].spacing(8).align_y(Alignment::Center);
    for (d, n) in header_counts(list) {
        counts = counts.push(counted(n, dot_color(d)));
    }
    container(
        row![text("Terminals").size(12).color(t::text_muted()), iced::widget::space::horizontal(), counts]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .padding([10, 14])
    .width(Length::Fill)
    .into()
}

fn simple_row<'a>(r: &TerminalRow) -> Element<'a, Message> {
    container(text(r.name.clone()).size(13).color(t::text_primary()))
        .padding([0, 14])
        .height(ROW_HEIGHT)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// The section, or `None` when no Terminal is open (it takes no space then).
pub fn view<'a>(list: &TerminalList) -> Option<Element<'a, Message>> {
    if list.rows.is_empty() {
        return None;
    }
    let mut body = Column::new().spacing(0);
    for r in &list.rows {
        body = body.push(simple_row(r));
    }
    let col = column![
        iced::widget::rule::horizontal(1),
        header(list),
        crate::views::scrollbar::scrollable(body).height(Length::Fixed(body_height(list.rows.len()))),
    ];
    Some(
        container(col)
            .padding([0.0, ROW_INSET])
            .width(Length::Fill)
            .style(|_theme: &Theme| container::Style { background: t::repaint(t::bg_menu()), ..Default::default() })
            .into(),
    )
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

    #[test]
    fn no_rows_means_no_section() {
        assert!(view(&list(0, 0, 0)).is_none());
    }
}
