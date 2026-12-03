//! Scrollbars that keep out of the way, like macOS overlay scrollbars and
//! browsers: hidden until the pointer is over the scrolling area, faint then,
//! and solid while the pointer is on the bar or dragging it.
//!
//! Build every scrollable with `scrollable` or `with_direction` here, so they
//! all share `style`.

use iced::border;
use iced::widget::scrollable::{self, Direction, Rail, Scroller, Scrollable, Status, Style};
use iced::{Color, Element, Theme};

use crate::theme as t;

/// Scroller opacity while the pointer is elsewhere.
const IDLE: f32 = 0.0;
/// While the pointer is over the scrolling area.
const NEAR: f32 = 0.35;
/// While the pointer is on the bar, or dragging it.
const HOT: f32 = 0.7;

/// A vertical scrollable with the app's scrollbars.
pub fn scrollable<'a, Message>(content: impl Into<Element<'a, Message>>) -> Scrollable<'a, Message> {
    Scrollable::new(content).style(style)
}

/// A scrollable along `direction` with the app's scrollbars.
pub fn with_direction<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    direction: impl Into<Direction>,
) -> Scrollable<'a, Message> {
    Scrollable::with_direction(content, direction).style(style)
}

/// The app's scrollbar style: no track, and a rounded scroller whose opacity
/// follows the pointer.
pub fn style(theme: &Theme, status: Status) -> Style {
    let base = scrollable::default(theme, status);
    let (horizontal, vertical) = match status {
        Status::Active { .. } => (IDLE, IDLE),
        Status::Hovered { is_horizontal_scrollbar_hovered: h, is_vertical_scrollbar_hovered: v, .. } => {
            (if h { HOT } else { NEAR }, if v { HOT } else { NEAR })
        }
        Status::Dragged { is_horizontal_scrollbar_dragged: h, is_vertical_scrollbar_dragged: v, .. } => {
            (if h { HOT } else { NEAR }, if v { HOT } else { NEAR })
        }
    };
    Style {
        horizontal_rail: rail(horizontal),
        vertical_rail: rail(vertical),
        gap: None,
        ..base
    }
}

fn rail(opacity: f32) -> Rail {
    let c = t::text_muted();
    Rail {
        background: None,
        border: border::rounded(4),
        scroller: Scroller {
            background: Color { a: c.a * opacity, ..c }.into(),
            border: border::rounded(4),
        },
    }
}
