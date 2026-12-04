//! Full-window image viewer: dark backdrop, the image scaled to fit, and the
//! filename. Clicking anywhere (or Esc) closes it. Right-clicking the image
//! offers "Copy image" ([`with_copy_menu`], shared with thumbnails and inline
//! images).

use std::path::PathBuf;

use iced::widget::{button, column, container, image};
use crate::views::context_menu::context_menu;
use crate::views::text;
use iced::{Alignment, Border, Color, ContentFit, Element, Length, Theme};

use crate::app::Message;
use crate::files::images::{ImageState, ImageStore};
use crate::files::lightbox::LightboxState;
use crate::theme::{self as t, radius, space, type_scale};

pub fn view<'a>(state: &'a LightboxState, images: &'a ImageStore) -> Element<'a, Message> {
    let current = state.current();
    let key = current.key();
    let picture: Element<'a, Message> = match key.as_deref().and_then(|k| images.path(k)) {
        Some(path) => with_copy_menu(
            image(path)
                .content_fit(ContentFit::Contain)
                .width(Length::Fill)
                .height(Length::Fill),
            Some(path.to_path_buf()),
        ),
        None => {
            let failed = key.is_none()
                || key.as_deref().and_then(|k| images.state(k)) == Some(&ImageState::Failed);
            let label = if failed { "Couldn't load this image" } else { "Loading…" };
            container(text(label).size(14).color(iced::Color::WHITE))
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into()
        }
    };
    let content = column![]
        .spacing(12)
        .align_x(Alignment::Center)
        .push(picture)
        .push(
            text(match state.position_label() {
                Some(pos) => format!(
                    "{pos}  ·  {}  ·  ←/→: step  ·  o: open in Preview",
                    current.filename()
                ),
                None => format!("{}  ·  o: open in Preview", current.filename()),
            })
                .size(13)
                .color(t::text_muted()),
        );
    // The whole backdrop is one button so a click anywhere dismisses.
    button(
        container(content)
            .padding(32)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(iced::Background::Color(iced::Color::from_rgba(
                    0.0, 0.0, 0.0, 0.88,
                ))),
                ..Default::default()
            }),
    )
    .padding(0)
    .width(Length::Fill)
    .height(Length::Fill)
    .on_press(Message::CloseModal)
    .style(|_theme: &Theme, _status| button::Style::default())
    .into()
}

/// Width of the "Copy image" right-click menu.
const MENU_WIDTH: f32 = 160.0;

/// `content` with a right-click "Copy image" menu for the file at `path`;
/// `content` unchanged when there is no drawn image yet.
pub fn with_copy_menu<'a>(
    content: impl Into<Element<'a, Message>>,
    path: Option<PathBuf>,
) -> Element<'a, Message> {
    match path {
        Some(path) => context_menu(content, copy_menu(path), MENU_WIDTH).into(),
        None => content.into(),
    }
}

fn copy_menu<'a>(path: PathBuf) -> Element<'a, Message> {
    let copy = button(text("Copy image").size(type_scale::SM))
        .on_press(Message::CopyImage(path))
        .width(Length::Fill)
        .padding([space::S2, space::S4])
        .style(|_theme: &Theme, status| button::Style {
            background: matches!(status, button::Status::Hovered)
                .then(|| iced::Background::Color(t::bg_card_focused())),
            text_color: t::text_body(),
            border: Border { radius: radius::MD.into(), ..Default::default() },
            ..Default::default()
        });
    container(copy)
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
        })
        .into()
}
