//! The Claude pane's body. A placeholder for now: later tickets replace
//! `body` with the real view (header, gauges, Transcript).

use iced::widget::container;
use iced::{Element, Length};

use crate::app::Message;
use crate::theme as t;
use crate::views::text;

/// What a Claude pane draws inside its panel.
pub fn body<'a>() -> Element<'a, Message> {
    container(text("Claude").size(13).color(t::text_muted()))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}
