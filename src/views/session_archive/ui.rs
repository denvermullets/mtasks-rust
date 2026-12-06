//! Small widgets shared by the Session archive's parts.

use iced::widget::{button, container, row, Space};
use iced::{Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::theme as t;
use crate::views::text;

pub fn plain(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    let c = t::bg_card_focused();
    button::Style {
        background: hovered.then(|| Background::Color(Color { a: c.a * 0.6, ..c })),
        text_color: t::text_primary(),
        border: Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    }
}

pub fn chip_style(on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |th, s| {
        let mut st = plain(th, s);
        if on {
            st.background = Some(Background::Color(t::bg_card_focused()));
        }
        st.text_color = if on { t::text_primary() } else { t::text_secondary() };
        st
    }
}

pub fn chip<'a>(label: impl Into<String>, on: bool, msg: Message) -> Element<'a, Message> {
    button(text(label.into()).size(11).wrapping(iced::widget::text::Wrapping::None))
        .padding([2, 7])
        .on_press(msg)
        .style(chip_style(on))
        .into()
}

pub fn swatch<'a>(c: Color) -> Element<'a, Message> {
    container(Space::new().width(8).height(8))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: 2.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

pub fn block<'a>(w: Length, h: f32, c: Color, r: f32) -> Element<'a, Message> {
    container(Space::new().height(h))
        .width(w)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: r.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

/// A horizontal bar filling `frac` of the width.
pub fn hbar<'a>(frac: f32, c: Color, h: f32) -> Element<'a, Message> {
    let f = (frac.clamp(0.0, 1.0) * 1000.0) as u16;
    row![block(Length::FillPortion(f.max(1)), h, c, 2.0), Space::new().width(Length::FillPortion((1000 - f).max(1)))].into()
}

pub fn section_label<'a>(s: &'static str) -> Element<'a, Message> {
    container(text(s.to_uppercase()).size(10).color(t::text_faint())).padding([6, 0]).into()
}

pub fn nowrap<'a>(s: impl Into<String>, size: u16, c: Color) -> Element<'a, Message> {
    container(text(s.into()).size(size as f32).color(c).wrapping(iced::widget::text::Wrapping::None)).clip(true).into()
}

pub fn mono<'a>(s: impl Into<String>, c: Color) -> Element<'a, Message> {
    text(s.into()).size(11).font(crate::fonts::code()).color(c).wrapping(iced::widget::text::Wrapping::None).into()
}

pub fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(t::bg_card())),
        border: Border { radius: 6.0.into(), ..Default::default() },
        ..Default::default()
    }
}

/// Style for something pickable (a bar, a calendar cell): a ring while
/// picked, a lighter one on hover. Draws no fill, so the content shows.
pub fn pick_style(on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_th, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: (on || hovered).then(|| Background::Color(Color { a: if on { 0.16 } else { 0.08 }, ..t::text_primary() })),
            border: Border { radius: 3.0.into(), width: if on { 1.0 } else { 0.0 }, color: t::text_primary() },
            ..Default::default()
        }
    }
}
