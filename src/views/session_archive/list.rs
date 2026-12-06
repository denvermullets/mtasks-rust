//! The session list: newest first, one row per past session in the window.

use chrono::{DateTime, Local};
use iced::widget::{button, column, container, row, Column};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::db::claude_archive_queries::SessionRow;
use crate::theme as t;
use crate::views::session_archive::{fmt, ui, ArchiveMsg};
use crate::views::text;

/// Rows drawn before "Show more". Keeps a long history cheap to lay out.
pub const PAGE: usize = 100;

/// `Dec 6 14:05` in local time; `unknown` when the transcript showed no start.
pub fn when(started_at: Option<&str>) -> String {
    started_at
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or_else(|| "unknown".to_string(), |d| d.with_timezone(&Local).format("%b %-d %H:%M").to_string())
}

fn session_row<'a>(r: &'a SessionRow) -> Element<'a, Message> {
    let title = r.display_title().map(|t| t.lines().next().unwrap_or("").to_string());
    let (title, color) = match title {
        Some(t) if !t.is_empty() => (t, t::text_primary()),
        _ => ("Untitled session".to_string(), t::text_muted()),
    };
    let subs: Element<'a, Message> = if r.subagent_count > 0 {
        ui::nowrap(format!("{} sub", r.subagent_count), 11, t::text_muted())
    } else {
        ui::nowrap("", 11, t::text_muted())
    };
    let cells = row![
        container(ui::nowrap(title, 12, color)).width(Length::FillPortion(4)),
        container(ui::nowrap(fmt::folder(&r.folder), 11, t::text_muted())).width(Length::FillPortion(2)),
        container(ui::nowrap(when(r.started_at.as_deref()), 11, t::text_secondary())).width(96),
        container(ui::nowrap(r.duration_secs.map_or(String::new(), fmt::duration), 11, t::text_secondary())).width(58),
        container(ui::nowrap(r.main_model.as_deref().map_or(String::new(), fmt::model), 11, t::text_muted())).width(Length::FillPortion(2)),
        container(subs).width(48),
        container(ui::mono(fmt::tokens(r.usage.total_tokens()), t::text_secondary())).width(56).align_x(Alignment::End),
        container(ui::mono(if r.usage.has_unpriced() && r.usage.usd() == 0.0 { "n/a".to_string() } else { fmt::cost(r.usage.usd()) }, t::text_primary()))
            .width(64)
            .align_x(Alignment::End),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    button(cells)
        .padding([4, 6])
        .width(Length::Fill)
        .on_press(Message::Archive(ArchiveMsg::OpenSession(r.session_id.clone())))
        .style(ui::plain)
        .into()
}

fn header<'a>() -> Element<'a, Message> {
    let h = |s: &'static str| text(s).size(10).color(t::text_faint());
    row![
        container(h("Session")).width(Length::FillPortion(4)),
        container(h("Folder")).width(Length::FillPortion(2)),
        container(h("When")).width(96),
        container(h("Duration")).width(58),
        container(h("Model")).width(Length::FillPortion(2)),
        container(h("Subagents")).width(48),
        container(h("Tokens")).width(56).align_x(Alignment::End),
        container(h("~Cost")).width(64).align_x(Alignment::End),
    ]
    .spacing(8)
    .padding([0, 6])
    .into()
}

/// The search box over titles and first prompts.
pub fn search_box<'a>(value: &str) -> Element<'a, Message> {
    iced::widget::text_input("Search titles and first prompts\u{2026}", value)
        .on_input(|q| Message::Archive(ArchiveMsg::Search(q)))
        .size(12)
        .padding([3, 8])
        .width(Length::Fill)
        .into()
}

pub fn view<'a>(rows: &'a [SessionRow], shown: usize) -> Element<'a, Message> {
    if rows.is_empty() {
        return text("No sessions match").size(12).color(t::text_muted()).into();
    }
    let mut col = Column::new().spacing(1).push(header());
    for r in rows.iter().take(shown) {
        col = col.push(session_row(r));
    }
    if rows.len() > shown {
        col = col.push(ui::chip(
            format!("Show more ({} of {})", shown, rows.len()),
            false,
            Message::Archive(ArchiveMsg::ShowMore),
        ));
    }
    column![col].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_start_reads_unknown() {
        assert_eq!(when(None), "unknown");
        assert_eq!(when(Some("not a date")), "unknown");
        assert!(when(Some("2026-12-06T14:05:00Z")).contains(':'));
    }
}
