//! Command palette (Cmd+K): a searchable launcher modal. Renders a
//! `PaletteState` (text field plus one button per result row); the state and
//! results logic live in `palette_results`.

use iced::widget::{button, column, container, mouse_area, row, scrollable};
use crate::views::text;
use iced::{Border, Element, Length, Theme};

use crate::app::Message;
use crate::palette_results::{PaletteNav, PaletteState};
use crate::scroll::{self, ScrollKey};
use crate::theme as t;

const INPUT_KEY: &str = "command-palette-input";

pub fn input_id() -> iced::widget::Id {
    crate::undo_input::id(INPUT_KEY)
}

/// Palette modal. A click on the backdrop closes it; a click on the panel
/// itself is swallowed.
pub fn view(state: &PaletteState) -> Element<'_, Message> {
    let mut content = column![].spacing(14).width(Length::Fixed(520.0)).push(
        crate::undo_input::text_input(INPUT_KEY, "Search views, teams, projects, issues\u{2026}", &state.query, Message::PaletteQueryChanged)
            .list_keys()
            .on_submit(Message::PaletteSubmit)
            .padding(8)
            .size(14)
            .width(Length::Fill),
    );
    let mut list = column![].spacing(scroll::PALETTE_SPACING);
    for (i, r) in state.rows.iter().enumerate() {
        let highlighted = i == state.selected;
        list = list.push(
            button(
                row![
                    text(r.nav.label())
                        .size(11)
                        .color(t::text_muted())
                        .width(Length::Fixed(56.0)),
                    terminal_mark(&r.nav),
                    text(r.primary.as_str()).size(14).color(t::text_primary()),
                    text(r.secondary.as_str()).size(12).color(t::text_secondary()),
                ]
                .spacing(10)
                .align_y(iced::Alignment::Center),
            )
            .on_press(Message::PaletteChoose(r.nav.clone()))
            .padding([6, 8])
            .width(Length::Fill)
            .height(Length::Fixed(scroll::PALETTE_ROW_H))
            .style(move |_theme: &Theme, status| button::Style {
                background: (highlighted || matches!(status, button::Status::Hovered))
                    .then(|| iced::Background::Color(t::bg_card_focused())),
                text_color: t::text_primary(),
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        );
    }
    // The list scrolls past `PALETTE_VISIBLE_ROWS`, keeping the search field
    // in place; Up/Down scroll the highlighted row into view (see app.rs).
    if !state.rows.is_empty() {
        let list = scroll::track(
            crate::views::scrollbar::scrollable(list).direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(4).scroller_width(4).spacing(4),
            )),
            ScrollKey::Palette,
        )
        .width(Length::Fill)
        .height(Length::Fixed(scroll::palette_list_height(state.rows.len())));
        content = content.push(list).push(
            text("\u{21b5} open   \u{2318}T open in new Tab").size(11).color(t::text_muted()),
        );
    }
    if state.rows.is_empty() {
        content = content.push(text("No results").size(13).color(t::text_muted()));
    }

    let panel = container(content)
        .padding(20)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_modal())),
            border: Border {
                color: t::border(),
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        });
    let panel = mouse_area(panel).on_press(Message::Noop);

    let backdrop = crate::views::util::modal_backdrop_top(panel);
    mouse_area(backdrop).on_press(Message::CloseModal).into()
}


/// A Terminal row's program mark and state dot; nothing for other rows.
fn terminal_mark(nav: &PaletteNav) -> Element<'_, Message> {
    use crate::terminal_list::{Dot, ProgramKind};
    let PaletteNav::Terminal { kind, dot, .. } = nav else {
        return iced::widget::Space::new().width(0).height(0).into();
    };
    let color = match dot {
        Dot::NeedsYou => t::warning(),
        Dot::NeedsYouError => t::danger(),
        Dot::Working => t::accent(),
        Dot::Idle => t::text_muted(),
    };
    let mark = match kind {
        ProgramKind::Claude => "\u{2733}",
        ProgramKind::Generic => "\u{276f}",
    };
    row![text(mark).size(12).color(t::text_secondary()), text("\u{25cf}").size(12).color(color)]
        .spacing(4)
        .into()
}
