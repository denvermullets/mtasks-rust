//! A text link that sits dim until hovered, then eases up to full color (and
//! back down when the cursor leaves). For secondary actions on the issue
//! detail ("Dependencies", "+ Attach file", ...) that shouldn't compete with
//! the content around them.
//!
//! iced can't apply opacity to an arbitrary child, so this draws its own text.
//! The fade lives in the widget's tree state and asks for frames only while it
//! runs, so hovering costs repaints, not app messages or view rebuilds.

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{mouse, Clipboard, Shell, Widget};
use iced::alignment::{Horizontal, Vertical};
use iced::time::Instant;
use iced::widget::text::{LineHeight, Shaping, Wrapping};
use iced::{window, Animation, Color, Element, Event, Font, Length, Pixels, Rectangle, Size, Theme};

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// Opacity, as a fraction of the link's color, while not hovered.
const DIM: f32 = 0.4;
/// How long the fade in or out takes.
const FADE: Duration = Duration::from_millis(180);

pub struct FadeLink<Message> {
    label: String,
    size: f32,
    font: Font,
    color: Color,
    on_press: Message,
}

/// `label` at `size` in `color`, dimmed until hovered; clicking emits `on_press`.
pub fn fade_link<Message>(label: impl Into<String>, size: f32, color: Color, on_press: Message) -> FadeLink<Message> {
    FadeLink { label: label.into(), size, font: crate::fonts::active(), color, on_press }
}

struct State {
    hover: Animation<bool>,
    /// Content, size and font `paragraph` was built for.
    key: Option<(String, u32, Font)>,
    paragraph: Paragraph,
    pressed: bool,
}

/// The alpha multiplier for a hover fade `progress` (0 = resting, 1 = hovered). Pure.
fn alpha(progress: f32) -> f32 {
    DIM + (1.0 - DIM) * progress.clamp(0.0, 1.0)
}

impl<Message: Clone> Widget<Message, Theme, iced::Renderer> for FadeLink<Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            hover: Animation::new(false).duration(FADE),
            key: None,
            paragraph: Paragraph::default(),
            pressed: false,
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, _renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let key = (self.label.clone(), self.size.to_bits(), self.font);
        if state.key.as_ref() != Some(&key) {
            state.paragraph = Paragraph::with_text(text::Text {
                content: self.label.as_str(),
                bounds: Size::INFINITE,
                size: Pixels(self.size),
                line_height: LineHeight::default(),
                font: self.font,
                align_x: Horizontal::Left.into(),
                align_y: Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::None,
            });
            state.key = Some(key);
        }
        layout::Node::new(limits.resolve(Length::Shrink, Length::Shrink, state.paragraph.min_bounds()))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let over = cursor.is_over(layout.bounds());
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                if state.hover.value() != over {
                    state.hover.go_mut(over, *now);
                }
                if state.hover.is_animating(*now) {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                if state.hover.value() != over {
                    state.hover.go_mut(over, Instant::now());
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                state.pressed = true;
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.pressed => {
                state.pressed = false;
                if over {
                    shell.publish(self.on_press.clone());
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let progress = state.hover.interpolate(0.0f32, 1.0, Instant::now());
        let color = self.color.scale_alpha(alpha(progress));
        renderer.fill_paragraph(&state.paragraph, layout.bounds().position(), color, *viewport);
    }
}

impl<'a, Message: Clone + 'a> From<FadeLink<Message>> for Element<'a, Message> {
    fn from(link: FadeLink<Message>) -> Self {
        Element::new(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rests_dim_and_reaches_full_color_when_hovered() {
        assert!((alpha(0.0) - DIM).abs() < 1e-6);
        assert!((alpha(1.0) - 1.0).abs() < 1e-6);
        assert!(alpha(0.5) > DIM && alpha(0.5) < 1.0);
    }
}
