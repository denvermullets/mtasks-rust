//! Building blocks for the full-page create/edit forms (issue, project,
//! recurring issue), which mirror the web's `new`/`edit` pages instead of
//! floating in a modal (JRST-454). The app header supplies the top bar
//! (`‹ Back` + crumbs); these pieces lay out the page below it.

use iced::widget::{button, column, container, row, svg, text_editor, text_input, Column, Space};
use iced::{Alignment, Border, Color, Element, Length, Theme};

use crate::app::Message;
use jait_core::models::Label;
use crate::theme::{self as t, radius, space, type_scale};
use crate::views::text;
use crate::views::util;

/// Web `max-w-4xl`: the issue page's column.
pub const WIDTH_4XL: f32 = 896.0;
/// Web `max-w-3xl`: the project and recurring pages' column.
pub const WIDTH_3XL: f32 = 768.0;

/// The page body: scrolls, `p-8`, content capped at `max_width` and centered.
pub fn centered<'a>(content: impl Into<Element<'a, Message>>, max_width: f32) -> Element<'a, Message> {
    crate::views::scrollbar::scrollable(
        container(container(content).max_width(max_width).width(Length::Fill))
            .center_x(Length::Fill)
            .padding(space::S8),
    )
    .height(Length::Fill)
    .into()
}

/// Same padding and scrolling as `centered`, left-aligned (the project page's
/// left column sits against its Properties sidebar).
pub fn left<'a>(content: impl Into<Element<'a, Message>>, max_width: f32) -> Element<'a, Message> {
    crate::views::scrollbar::scrollable(
        container(container(content).max_width(max_width).width(Length::Fill))
            .width(Length::Fill)
            .padding(space::S8),
    )
    .height(Length::Fill)
    .into()
}

/// The big borderless title field (web `text-2xl font-semibold`, `p-0`).
pub fn title_input<'a>(
    placeholder: &str,
    value: &str,
    on_input: fn(String) -> Message,
) -> Element<'a, Message> {
    crate::undo_input::text_input(title_input_key(placeholder), placeholder, value, on_input)
        .padding(0)
        .size(type_scale::XXL)
        .style(borderless_input)
        .into()
}

/// The `undo_input` key of the [`title_input`] built with `placeholder`.
pub fn title_input_key(placeholder: &str) -> String {
    format!("title-{placeholder}")
}

/// The `Id` of the [`title_input`] built with `placeholder`, to focus it.
pub fn title_input_id(placeholder: &str) -> iced::widget::Id {
    crate::undo_input::id(title_input_key(placeholder))
}

fn borderless_input(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: iced::Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: t::text_muted(),
        placeholder: t::text_muted(),
        value: t::text_strong(),
        selection: Color { a: 0.35, ..t::accent() },
    }
}

/// A borderless text field inside a chip (the due date), in chip text color.
pub fn borderless_chip_input(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: iced::Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: t::text_muted(),
        placeholder: t::text_muted(),
        value: t::text_body(),
        selection: Color { a: 0.35, ..t::accent() },
    }
}

/// Borderless text editor style: the description reads as page text (web
/// `bg-transparent border-0 p-0`).
pub fn borderless_editor(_theme: &Theme, _status: text_editor::Status) -> text_editor::Style {
    text_editor::Style {
        background: iced::Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: t::text_muted(),
        value: t::text_body(),
        selection: Color { a: 0.35, ..t::accent() },
    }
}

/// A field caption (web `text-sm font-medium text-gray-400 mb-…`).
pub fn caption<'a>(label: &str) -> Element<'a, Message> {
    text(label.to_string()).size(type_scale::SM).color(t::text_secondary()).into()
}

/// A small caption over a control (web `text-xs font-medium text-gray-500`).
pub fn small_caption<'a>(label: &str) -> Element<'a, Message> {
    text(label.to_string()).size(type_scale::XS).color(t::text_muted()).into()
}

/// A section heading (web `text-lg font-medium text-gray-100`).
pub fn heading<'a>(label: &str) -> Element<'a, Message> {
    text(label.to_string()).size(type_scale::LG).color(t::text_strong()).into()
}

/// Inline validation text under a field.
pub fn error_text<'a>(msg: &str) -> Element<'a, Message> {
    text(msg.to_string()).size(type_scale::XS).color(t::danger()).into()
}

/// A 1px stroke-colored rule (web `border-t border-stroke`).
pub fn rule<'a>() -> Element<'a, Message> {
    container(Space::new().width(Length::Fill).height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::border())),
            ..Default::default()
        })
        .into()
}

/// The bottom bar: a rule, then `left` and the right-aligned `actions`
/// (web `flex justify-between pt-6 border-t`).
pub fn actions_bar<'a>(
    left: Option<Element<'a, Message>>,
    actions: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![]
        .spacing(space::S6)
        .push(rule())
        .push(
            row![]
                .align_y(Alignment::Center)
                .push(left)
                .push(Space::new().width(Length::Fill))
                .push(actions),
        )
        .into()
}

/// The submit button (web `px-4 py-2 rounded-md border border-accent
/// text-accent hover:bg-accent`).
pub fn submit_button<'a>(label: &str, on_press: Message) -> button::Button<'a, Message> {
    button(text(label.to_string()).size(type_scale::SM))
        .on_press(on_press)
        .padding([space::S2, space::S4])
        .style(|_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: hovered.then(|| iced::Background::Color(t::accent())),
                text_color: if hovered { t::on_fill(t::accent()) } else { t::accent() },
                border: Border { color: t::accent(), width: 1.0, radius: radius::MD.into() },
                ..Default::default()
            }
        })
}

/// The quiet Cancel link (web `px-4 py-2 text-gray-400 hover:text-gray-300`).
pub fn cancel_button<'a>() -> button::Button<'a, Message> {
    button(text("Cancel").size(type_scale::SM))
        .on_press(Message::CloseModal)
        .padding([space::S2, space::S4])
        .style(|_theme: &Theme, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered) {
                t::text_body()
            } else {
                t::text_secondary()
            },
            ..Default::default()
        })
}

/// A property chip button (web `px-3 py-1.5 rounded-md bg-foreground border
/// border-stroke text-sm`), sized like the pick lists beside it.
/// `focused`: the keyboard is on it (Tab), drawn as an accent ring.
pub fn chip_button<'a>(
    content: impl Into<Element<'a, Message>>,
    on_press: Message,
    open: bool,
    focused: bool,
) -> Element<'a, Message> {
    button(content)
        .on_press(on_press)
        .padding(util::SIDEBAR_CONTROL_PADDING)
        .style(move |_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(if matches!(status, button::Status::Hovered) {
                t::bg_card_focused()
            } else {
                t::bg_secondary()
            })),
            text_color: t::text_body(),
            border: Border {
                color: if focused {
                    t::accent()
                } else if open || matches!(status, button::Status::Hovered) {
                    t::text_muted()
                } else {
                    t::border()
                },
                width: if focused { 1.5 } else { 1.0 },
                radius: radius::MD.into(),
            },
            ..Default::default()
        })
        .into()
}

/// A full-width select field (the sidebar pick list's look) whose menu is
/// an [`option_menu`] as wide as the field. Unlike iced's `pick_list` it can
/// hold the keyboard: `focused` draws the accent ring, and the owner opens
/// it (`open`) from Enter/Space as well as a click.
pub fn select<'a>(
    value: impl Into<String>,
    open: bool,
    focused: bool,
    on_toggle: Message,
    on_dismiss: Message,
    menu: impl FnOnce() -> Element<'a, Message>,
) -> Element<'a, Message> {
    let face = row![]
        .spacing(space::S2)
        .align_y(Alignment::Center)
        .push(text(value.into()).size(type_scale::SM).color(t::text_body()).width(Length::Fill))
        .push(text("\u{25be}").size(type_scale::SM).color(t::text_muted()));
    let anchor = button(face)
        .on_press(on_toggle)
        .width(Length::Fill)
        .padding(util::SIDEBAR_CONTROL_PADDING)
        .style(move |_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(t::bg_secondary())),
            text_color: t::text_body(),
            border: Border {
                color: if focused {
                    t::accent()
                } else if open || matches!(status, button::Status::Hovered) {
                    t::text_muted()
                } else {
                    t::border()
                },
                width: if focused { 1.5 } else { 1.0 },
                radius: radius::MD.into(),
            },
            ..Default::default()
        });
    crate::views::dropdown::dropdown(anchor, open.then(menu), 0.0, on_dismiss)
        .align_left()
        .anchor_width()
        .keyboard_escape()
        .into()
}

/// A heroicon from the web templates, tinted `color` (`currentColor`).
pub fn icon<'a>(source: &'static str, size: f32, color: Color) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(source.as_bytes()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme: &Theme, _status| svg::Style { color: Some(color) })
        .into()
}

/// A property chip's face: icon then label (web `inline-flex gap-2`).
pub fn chip_face<'a>(icon_src: &'static str, label: impl Into<String>) -> Element<'a, Message> {
    row![]
        .spacing(space::S2)
        .align_y(Alignment::Center)
        .push(icon(icon_src, space::S4, t::text_body()))
        .push(text(label.into()).size(type_scale::SM).color(t::text_body()))
        .into()
}

/// The chip frame without a button (web `<label>` chips such as the due
/// date): same padding, fill and stroke as `chip_button`.
pub fn chip_frame<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(util::SIDEBAR_CONTROL_PADDING)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_secondary())),
            border: Border { color: t::border(), width: 1.0, radius: radius::MD.into() },
            ..Default::default()
        })
        .into()
}

/// A chip's open dropdown (web `min-w-[200px] bg-foreground border
/// rounded-md shadow-lg`): one `px-3 py-2` row per option, the current one
/// in the strong text color, the keyboard's `cursor` row filled like a
/// hover. Scrolls past ~10 rows.
pub fn option_menu<'a>(options: Vec<(String, bool, Message)>, cursor: Option<usize>) -> Element<'a, Message> {
    container(option_list(options, cursor))
        .max_height(OPTION_MENU_MAX_HEIGHT)
        .width(Length::Fill)
        .style(menu_style)
        .into()
}

/// An `option_menu` under a search field that filters it as you type (the
/// owner filters `options`). With nothing left, `empty` shows instead.
pub fn search_option_menu<'a>(
    search: impl Into<Element<'a, Message>>,
    options: Vec<(String, bool, Message)>,
    cursor: Option<usize>,
    empty: &'a str,
) -> Element<'a, Message> {
    let list: Element<'a, Message> = if options.is_empty() {
        container(text(empty).size(type_scale::SM).color(t::text_muted()))
            .padding([space::S4, space::S3])
            .center_x(Length::Fill)
            .into()
    } else {
        container(option_list(options, cursor)).max_height(OPTION_MENU_MAX_HEIGHT).into()
    };
    container(column![container(search).padding(space::S2), rule(), list])
        .width(Length::Fill)
        .style(menu_style)
        .into()
}

fn option_list<'a>(options: Vec<(String, bool, Message)>, cursor: Option<usize>) -> Element<'a, Message> {
    let rows = options.into_iter().enumerate().map(|(i, (label, current, msg))| {
        let under_cursor = cursor == Some(i);
        button(text(label).size(type_scale::SM))
            .on_press(msg)
            .width(Length::Fill)
            .padding([space::S2, space::S3])
            .style(move |_theme: &Theme, status| button::Style {
                background: (under_cursor || matches!(status, button::Status::Hovered))
                    .then(|| iced::Background::Color(t::bg_card_focused())),
                text_color: if current { t::text_strong() } else { t::text_body() },
                border: Border { radius: radius::MD.into(), ..Default::default() },
                ..Default::default()
            })
            .into()
    });
    crate::views::scrollbar::scrollable(Column::with_children(rows).width(Length::Fill))
        .id(menu_scroll_id())
        .height(Length::Shrink)
        .into()
}

/// Height of one `option_menu` / `label_menu` row (`py-2` around `text-sm`).
pub const MENU_ROW_HEIGHT: f32 = 36.0;
const OPTION_MENU_MAX_HEIGHT: f32 = 320.0;
const LABEL_MENU_MAX_HEIGHT: f32 = 240.0;

/// Rows an `option_menu` (or, `labels`, a `label_menu`) shows unscrolled.
pub fn menu_visible_rows(labels: bool) -> usize {
    let max = if labels { LABEL_MENU_MAX_HEIGHT } else { OPTION_MENU_MAX_HEIGHT };
    (max / MENU_ROW_HEIGHT).floor() as usize
}

/// Scroll the open form menu so `cursor`'s first visible row is at the top.
pub fn scroll_menu_to<T>(cursor: crate::form_focus::MenuCursor) -> iced::Task<T> {
    iced::widget::operation::scroll_to(
        menu_scroll_id(),
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: cursor.top as f32 * MENU_ROW_HEIGHT },
    )
}

/// The open form menu's scrollable. One form menu is open at a time, so
/// they share it; the keyboard scrolls it to keep the cursor row in view.
pub fn menu_scroll_id() -> iced::widget::Id {
    iced::widget::Id::new("form-menu-scroll")
}

fn menu_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(iced::Background::Color(t::bg_secondary())),
        border: Border { color: t::border(), width: 1.0, radius: radius::MD.into() },
        shadow: iced::Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..Default::default()
    }
}

/// The Labels chip's text: "Labels", or the picked names.
pub fn labels_summary(labels: &[Label], selected: &[String]) -> String {
    let names: Vec<&str> = labels
        .iter()
        .filter(|l| selected.contains(&l.id))
        .map(|l| l.name.as_str())
        .collect();
    match names.len() {
        0 => "Labels".to_string(),
        1..=2 => names.join(", "),
        n => format!("{n} labels"),
    }
}

/// The open Labels dropdown: one row per label (check, color dot, name), the
/// web's label picker list. `None` labels → an empty-state line.
pub fn label_menu<'a>(
    labels: &'a [Label],
    is_selected: impl Fn(&Label) -> bool,
    on_toggle: impl Fn(&Label) -> Message,
    cursor: Option<usize>,
) -> Element<'a, Message> {
    let mut list = column![].spacing(0).width(Length::Fill);
    if labels.is_empty() {
        list = list.push(
            container(text("No labels available").size(type_scale::SM).color(t::text_muted()))
                .padding([space::S4, space::S3])
                .center_x(Length::Fill),
        );
    }
    for (i, label) in labels.iter().enumerate() {
        let under_cursor = cursor == Some(i);
        let selected = is_selected(label);
        let dot_color = crate::views::labels::chip_color(label.color.as_deref());
        let check = text(if selected { "\u{2713}" } else { "" })
            .size(type_scale::SM)
            .color(t::accent())
            .width(Length::Fixed(14.0));
        let dot = container(Space::new().width(Length::Fixed(8.0)).height(Length::Fixed(8.0))).style(move |_theme: &Theme| {
            container::Style {
                background: Some(iced::Background::Color(dot_color)),
                border: Border { radius: radius::FULL.into(), ..Default::default() },
                ..Default::default()
            }
        });
        let line = row![]
            .spacing(space::S2)
            .align_y(Alignment::Center)
            .push(check)
            .push(dot)
            .push(text(label.name.as_str()).size(type_scale::SM).color(t::text_body()));
        list = list.push(
            button(line)
                .on_press(on_toggle(label))
                .width(Length::Fill)
                .padding([space::S2, space::S3])
                .style(move |_theme: &Theme, status| button::Style {
                    background: (under_cursor || matches!(status, button::Status::Hovered))
                        .then(|| iced::Background::Color(t::bg_card_focused())),
                    text_color: t::text_body(),
                    ..Default::default()
                }),
        );
    }
    container(crate::views::scrollbar::scrollable(list).id(menu_scroll_id()).height(Length::Shrink))
        .max_height(LABEL_MENU_MAX_HEIGHT)
        .width(Length::Fixed(320.0))
        .padding([space::S1, 0.0])
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_card())),
            border: Border { color: t::border(), width: 1.0, radius: radius::MD.into() },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(id: &str, name: &str) -> Label {
        Label {
            id: id.into(),
            remote_id: None,
            team_id: "t".into(),
            name: name.into(),
            color: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn labels_summary_names_up_to_two_then_counts() {
        let labels = vec![label("a", "bug"), label("b", "ui"), label("c", "p1")];
        assert_eq!(labels_summary(&labels, &[]), "Labels");
        assert_eq!(labels_summary(&labels, &["b".into()]), "ui");
        assert_eq!(labels_summary(&labels, &["a".into(), "b".into()]), "bug, ui");
        assert_eq!(labels_summary(&labels, &["a".into(), "b".into(), "c".into()]), "3 labels");
    }
}
