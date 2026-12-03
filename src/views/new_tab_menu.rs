//! The "Open in new Tab" right-click menu shared by every row that can open
//! a Tab (ADR 0004).

use iced::widget::{column, container};
use iced::{Border, Color, Element, Length, Theme};

use crate::app::{Message, NewTabTarget};
use crate::theme::{self as t, radius, space};
use crate::views::context_menu::context_menu;
use crate::views::team_list::{context_item, SAVED_VIEW_MENU_WIDTH};

/// `content` with a right-click menu holding one item, "Open in new Tab"
/// (ADR 0004: the only way, besides Cmd+T and Cmd+click, to get a new Tab).
pub fn with_new_tab_menu<'a>(
    content: impl Into<Element<'a, Message>>,
    target: NewTabTarget,
) -> Element<'a, Message> {
    let menu = container(
        column![context_item("Open in new Tab", false, Some(Message::OpenInNewTab(target)))].spacing(0),
    )
    .width(Length::Fill)
    .padding(space::S1)
    .style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_secondary())),
        border: Border { color: t::border(), width: 1.0, radius: radius::MD.into() },
        shadow: iced::Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
            offset: iced::Vector::new(0.0, space::S1),
            blur_radius: space::S3,
        },
        ..Default::default()
    });
    context_menu(content, menu, SAVED_VIEW_MENU_WIDTH).into()
}
