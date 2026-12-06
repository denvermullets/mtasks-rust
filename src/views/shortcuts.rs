//! The Shortcuts page: every keyboard shortcut, grouped by where it works.

use iced::widget::{column, container, row, scrollable};
use iced::{Element, Length};

use crate::app::Message;
use crate::shortcuts::GROUPS;
use crate::theme as t;
use crate::views::text;

pub fn view<'a>() -> Element<'a, Message> {
    let mut page = column![text("Shortcuts").size(20).color(t::text_primary())].spacing(18);
    for group in GROUPS {
        let mut block = column![text(group.title).size(13).color(t::text_muted())].spacing(6);
        for sc in group.shortcuts {
            block = block.push(
                row![
                    text(sc.keys).size(13).color(t::text_primary()).width(Length::Fixed(140.0)),
                    text(sc.does).size(13).color(t::text_secondary()),
                ]
                .spacing(12),
            );
        }
        page = page.push(block);
    }
    scrollable(container(page).padding(24).width(Length::Fill)).into()
}
