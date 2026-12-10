//! Hover-card anchor for a whole row (JRST-312, 313, 314).
//!
//! Wraps any element and reports when the pointer enters or leaves its bounds,
//! together with the row's rectangle in window pixels, which `mouse_area`
//! cannot give (it has enter and exit but no bounds). Chosen over a
//! `mouse_area` plus a cursor subscription because no per-move app message is
//! sent: the widget watches events itself and publishes only when "inside"
//! changes.
//!
//! The rectangle comes the way `hover_rich` does it: inside a scrollable the
//! layout and the cursor are both in content space, so their difference is
//! the row's offset from the pointer in window pixels. Adding the last raw
//! `CursorMoved` position (window space, passed through scrollables
//! untranslated) gives the window rectangle. Enter always follows a pointer
//! move, so that position is known when it matters.
//!
//! Inside also changes when the content scrolls under a still pointer. A
//! scrollable hands its content the wheel event before it moves, so that event
//! sees the old offset; the redraw that follows sees the new one, and the
//! widget re-checks there too. Without it the hovered row lags a scroll behind
//! the pointer, and a card shortcut acts on the row the list scrolled away.
//!
//! The widget never captures an event, so the row's own buttons (open, remove)
//! and focus behave as before. Hand the result to `BodyHover::body_hover` with
//! the widget's owner id, like a body span.

use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::widget::Operation;
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, Vector};

use crate::card_content::Anchor;
use crate::views::hover_rich::window_rect;

/// Source of owner ids. Starts high so a row's id can never equal a body
/// widget's (those count up from 1 in `hover_rich`).
static NEXT_OWNER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 32);

/// Remembers whether the pointer is inside so only changes are reported. Pure.
#[derive(Debug, Default)]
pub struct InsideTracker {
    inside: bool,
}

impl InsideTracker {
    /// `Some(now_inside)` when the state changed since the last call.
    pub fn observe(&mut self, inside: bool) -> Option<bool> {
        (self.inside != inside).then(|| {
            self.inside = inside;
            inside
        })
    }
}

type OnHover<'a, T, Message> = Box<dyn Fn(u64, Option<(T, Rectangle)>) -> Message + 'a>;

/// `T` is what the row stands for: a hover-card `Anchor` on detail pages, a
/// card's issue id on the board.
pub struct RowHover<'a, Message, T = Anchor> {
    content: Element<'a, Message>,
    anchor: T,
    on_hover: OnHover<'a, T, Message>,
    dismiss_on_press: bool,
    track_rect: bool,
}

/// Wrap `content` as the hover anchor for `anchor`. `on_hover` gets this
/// widget's owner id and `Some((anchor, window rectangle))` on enter, `None`
/// on leave.
pub fn row_hover<'a, Message, T: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    anchor: T,
    on_hover: impl Fn(u64, Option<(T, Rectangle)>) -> Message + 'a,
) -> RowHover<'a, Message, T> {
    RowHover {
        content: content.into(),
        anchor,
        on_hover: Box::new(on_hover),
        dismiss_on_press: false,
        track_rect: false,
    }
}

impl<'a, Message, T> RowHover<'a, Message, T> {
    /// A press inside the row reports a leave, so the card gets out of the
    /// way of what the press opens (a pick list's menu, say). It comes back
    /// only after the pointer leaves and re-enters.
    pub fn dismiss_on_press(mut self) -> Self {
        self.dismiss_on_press = true;
        self
    }

    /// While inside, report the enter again whenever the row's window
    /// rectangle moves (the list scrolled under a still pointer), so whatever
    /// is anchored to the row lands beside it. Off for hover cards, where a
    /// repeated enter would restart the card.
    pub fn track_rect(mut self) -> Self {
        self.track_rect = true;
        self
    }
}

struct State {
    inside: InsideTracker,
    owner: u64,
    /// Last pointer position seen in a raw `CursorMoved` (window space).
    window_cursor: Option<Point>,
    /// The rectangle last reported with an enter.
    rect: Option<Rectangle>,
}

impl<'a, Message: 'a, T: Clone + 'a> Widget<Message, Theme, iced::Renderer> for RowHover<'a, Message, T> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            inside: InsideTracker::default(),
            owner: NEXT_OWNER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            window_cursor: None,
            rect: None,
        })
    }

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
        let redraw = matches!(event, Event::Window(iced::window::Event::RedrawRequested(_)));
        if matches!(event, Event::Mouse(_)) || redraw {
            let state = tree.state.downcast_mut::<State>();
            if let Event::Mouse(mouse::Event::CursorMoved { position }) = event {
                state.window_cursor = Some(*position);
            }
            let bounds = layout.bounds();
            // Content space inside a scrollable; window space otherwise.
            // Without a seen move, fall back to the layout bounds.
            let rect = match (cursor.position(), state.window_cursor) {
                (Some(at), Some(w)) => window_rect(bounds, at, w),
                _ => bounds,
            };
            if let Some(entered) = state.inside.observe(cursor.is_over(bounds)) {
                let hover = if entered {
                    state.rect = Some(rect);
                    Some((self.anchor.clone(), rect))
                } else {
                    state.rect = None;
                    None
                };
                shell.publish((self.on_hover)(state.owner, hover));
            } else if self.track_rect && state.inside.inside && redraw && state.rect != Some(rect) {
                state.rect = Some(rect);
                shell.publish((self.on_hover)(state.owner, Some((self.anchor.clone(), rect))));
            } else if self.dismiss_on_press
                && state.inside.inside
                && matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)))
            {
                shell.publish((self.on_hover)(state.owner, None));
            }
        }

        // Never captures: the row's own buttons and focus are untouched.
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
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
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a, T: Clone + 'a> From<RowHover<'a, Message, T>> for Element<'a, Message> {
    fn from(row: RowHover<'a, Message, T>) -> Self {
        Element::new(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_changes_of_inside() {
        let mut t = InsideTracker::default();
        let rows = [
            (false, None),
            (true, Some(true)),
            (true, None),
            (true, None),
            (false, Some(false)),
            (false, None),
            (true, Some(true)),
        ];
        for (inside, want) in rows {
            assert_eq!(t.observe(inside), want, "observe({inside})");
        }
    }
}
