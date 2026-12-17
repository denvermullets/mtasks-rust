use iced::widget::{column, container};
use crate::views::text;
use iced::{Element, Length};

use crate::app::Message;
use crate::theme as t;

/// A titled "Coming soon" stub for right-pane views not yet implemented
/// (Projects, Roadmap, My Issues, …). Filled in by their respective tickets.
pub fn view<'a>(title: &'a str) -> Element<'a, Message> {
    let content = column![
        text(title).size(20).color(t::text_primary()),
        text("Coming soon").size(14).color(t::text_muted()),
    ]
    .spacing(8)
    .align_x(iced::Alignment::Center);

    container(content)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

/// Shown when the item a Tab is on is gone: deleted on web, or moved to
/// another team (which renumbers it). `kind` is "issue" or "project".
pub fn moved<'a>(kind: &'a str) -> Element<'a, Message> {
    let content = column![
        text(format!("This {kind} has moved")).size(20).color(t::text_primary()),
        text("Please close this tab.").size(14).color(t::text_muted()),
    ]
    .spacing(8)
    .align_x(iced::Alignment::Center);

    container(content)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}
