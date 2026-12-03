//! Rounded panels inset from the window, the way macOS apps (Finder, Xcode,
//! Notes) float their content areas on the window background.
//!
//! iced clips to rectangles, so a rounded container's children would still
//! paint square corners. Instead the panel lays its content out as usual and
//! a canvas above it paints the four corners outside the rounded outline in
//! the window's color, then strokes a hairline along that outline.
//!
//! The gaps between panels are where they resize: `sash` is a gap that shows
//! a line while the pointer is over it.

use iced::widget::canvas::{self, Canvas, Fill, Path, Stroke};
use iced::widget::{container, stack};
use iced::{mouse, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use iced::widget::mouse_area;

use crate::theme as t;

/// Corner radius of a panel.
pub const RADIUS: f32 = 10.0;
/// Space between panels, and between a panel and the window's edge.
pub const GUTTER: f32 = 8.0;

/// `content` as a rounded panel `width` x `height`.
pub fn card<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    width: Length,
    height: Length,
) -> Element<'a, Message> {
    card_outlined(content, width, height, None)
}

/// `card` with its outline in `outline` (say, the accent on a focused pane)
/// instead of the usual hairline.
pub fn card_outlined<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    width: Length,
    height: Length,
    outline: Option<Color>,
) -> Element<'a, Message> {
    // The shadow quad has no fill, so it only shades the gap around the panel.
    let body = container(content).width(width).height(height).clip(true).style(|_theme: &Theme| {
        container::Style {
            border: iced::Border { radius: RADIUS.into(), ..Default::default() },
            shadow: iced::Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if t::tok().light { 0.10 } else { 0.35 }),
                offset: iced::Vector::new(0.0, 1.0),
                blur_radius: 6.0,
            },
            ..Default::default()
        }
    });
    // The mask asks for no mouse interaction, so the stack passes every
    // event through to the content beneath it.
    let mask = Canvas::new(CornerMask { outline }).width(Length::Fill).height(Length::Fill);
    stack![body, mask].width(width).height(height).into()
}

/// The window color around panels: what the mask paints into the corners.
pub fn window_color() -> Color {
    t::base(t::bg_menu())
}

/// Hairline around a panel: the theme's stroke, softened so it reads as an
/// edge rather than a box.
fn outline_color() -> Color {
    let c = t::border();
    Color { a: c.a * 0.8, ..c }
}

struct CornerMask {
    outline: Option<Color>,
}

impl<Message> canvas::Program<Message> for CornerMask {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let size = bounds.size();
        let r = RADIUS.min(size.width / 2.0).min(size.height / 2.0);

        // The rectangle less the rounded outline: just the four corners.
        let corners = Path::new(|p| {
            p.rectangle(Point::ORIGIN, size);
            p.rounded_rectangle(Point::ORIGIN, size, r.into());
        });
        frame.fill(
            &corners,
            Fill {
                style: canvas::Style::Solid(window_color()),
                rule: canvas::fill::Rule::EvenOdd,
            },
        );

        // Half a pixel in, so the hairline lands on whole pixels.
        let outline = Path::rounded_rectangle(
            Point::new(0.5, 0.5),
            Size::new((size.width - 1.0).max(0.0), (size.height - 1.0).max(0.0)),
            (r - 0.5).max(0.0).into(),
        );
        let color = self.outline.unwrap_or_else(outline_color);
        frame.stroke(&outline, Stroke::default().with_width(1.0).with_color(color));

        vec![frame.into_geometry()]
    }
}

/// Which way a sash's gap runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SashAxis {
    /// A gap between side-by-side panels; dragging it moves sideways.
    Vertical,
    /// A gap between stacked panels; dragging it moves up and down.
    Horizontal,
}

/// A gap between panels that resizes them: invisible until the pointer is
/// over it, then a short accent line down its middle. `thickness` is the
/// gap's; `on_press` starts the drag, `on_double_click` (if any) resets.
pub fn sash<'a, Message: Clone + 'a>(
    axis: SashAxis,
    thickness: f32,
    on_press: Message,
    on_double_click: Option<Message>,
) -> Element<'a, Message> {
    let (w, h, cursor) = match axis {
        SashAxis::Vertical => (Length::Fixed(thickness), Length::Fill, mouse::Interaction::ResizingHorizontally),
        SashAxis::Horizontal => (Length::Fill, Length::Fixed(thickness), mouse::Interaction::ResizingVertically),
    };
    let line = Canvas::new(SashLine { axis }).width(w).height(h);
    let mut area = mouse_area(line).on_press(on_press).interaction(cursor);
    if let Some(msg) = on_double_click {
        area = area.on_double_click(msg);
    }
    area.into()
}

struct SashLine {
    axis: SashAxis,
}

impl<Message> canvas::Program<Message> for SashLine {
    /// Whether the pointer is over the sash, as last drawn.
    type State = bool;

    fn update(
        &self,
        hovered: &mut bool,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if let canvas::Event::Mouse(_) = event {
            let over = cursor.is_over(bounds);
            if over != *hovered {
                *hovered = over;
                return Some(canvas::Action::request_redraw());
            }
        }
        None
    }

    fn draw(
        &self,
        hovered: &bool,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        if !*hovered {
            return Vec::new();
        }
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let size = bounds.size();
        const LINE: f32 = 2.0;
        // Inset from the ends by the panels' corner radius, so the line
        // runs along their straight edges.
        let (pos, line) = match self.axis {
            SashAxis::Vertical => (
                Point::new((size.width - LINE) / 2.0, RADIUS),
                Size::new(LINE, (size.height - 2.0 * RADIUS).max(0.0)),
            ),
            SashAxis::Horizontal => (
                Point::new(RADIUS, (size.height - LINE) / 2.0),
                Size::new((size.width - 2.0 * RADIUS).max(0.0), LINE),
            ),
        };
        frame.fill(&Path::rounded_rectangle(pos, line, (LINE / 2.0).into()), t::accent());
        vec![frame.into_geometry()]
    }
}
