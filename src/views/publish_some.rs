//! Lets a widget say "no message" for an event (performance first).
//!
//! iced's `Scrollable::on_scroll` must return a message for every viewport
//! change, and every message runs `update` and redraws. Wrap the scrollable
//! (built with `Message = Option<M>`) in [`publish_some`]: `Some` messages
//! reach the app, `None` ones are dropped here, before `update`.

use std::cell::RefCell;

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::tree::Tree;
use iced::advanced::widget::Operation;
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector};

pub struct PublishSome<'a, Message> {
    content: Element<'a, Option<Message>>,
}

/// Wrap `content` so only its `Some` messages are published.
pub fn publish_some<'a, Message: 'a>(content: impl Into<Element<'a, Option<Message>>>) -> PublishSome<'a, Message> {
    PublishSome { content: content.into() }
}

impl<'a, Message: 'a> Widget<Message, Theme, iced::Renderer> for PublishSome<'a, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let mut buffer: Vec<Option<Message>> = Vec::new();
        let mut inner = Shell::new(&mut buffer);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut inner,
            viewport,
        );
        // Drain the inner messages into `kept`, leaving only the shell's
        // flags (redraw, layout, capture) in `flags`.
        let kept = RefCell::new(Vec::new());
        let mut sink: Vec<()> = Vec::new();
        let mut flags = Shell::new(&mut sink);
        flags.merge(inner, |message| {
            if let Some(message) = message {
                kept.borrow_mut().push(message);
            }
        });
        // `flags` holds no messages, so the mapping is never called.
        shell.merge(flags, |()| unreachable!("the flags shell holds no messages"));
        for message in kept.into_inner() {
            shell.publish(message);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        // Overlays (tooltips and the like) are not scroll-driven; none of
        // their messages are filtered.
        let _ = (tree, layout, renderer, viewport, translation);
        None
    }
}

impl<'a, Message: 'a> From<PublishSome<'a, Message>> for Element<'a, Message> {
    fn from(widget: PublishSome<'a, Message>) -> Self {
        Element::new(widget)
    }
}
