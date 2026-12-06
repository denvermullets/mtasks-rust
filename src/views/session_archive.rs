//! The Session archive Tab's body. A placeholder for now; later tickets fill
//! in the totals, chart, breakdowns and session list.

use iced::widget::{column, container};
use iced::{Element, Length};

use crate::app::Message;
use crate::theme as t;
use crate::views::text;

/// What the Session archive Tab keeps while it is open. Empty until its
/// tickets add the range, search and selection.
#[derive(Debug, Clone, Default)]
pub struct SessionArchiveState {}

/// The Session archive page (entry point for later tickets).
pub fn view<'a>(_state: &'a SessionArchiveState) -> Element<'a, Message> {
    let content = column![
        text("Session archive").size(20).color(t::text_primary()),
        text("Coming soon").size(14).color(t::text_muted()),
    ]
    .spacing(8)
    .align_x(iced::Alignment::Center);
    container(content).center_x(Length::Fill).center_y(Length::Fill).into()
}
