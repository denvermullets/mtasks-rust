//! The "Pair a phone" sheet (JRST-854): a QR, the time left, and a new code
//! when it runs out. The logic is `host_client::pair`; this only draws it.

use iced::mouse;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path};
use iced::widget::{button, column, container, row};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use crate::app::Message;
use crate::host_client::pair::{self, Sheet};
use crate::theme as t;
use crate::views::text;

/// The QR's side in pixels, quiet zone included.
const QR_SIDE: f32 = 240.0;
/// Quiet zone around the modules, in modules (the spec asks for 4).
const QUIET: usize = 4;

/// The sheet's card, for the modal layer. `now` is unix seconds.
pub fn view<'a>(sheet: &'a Sheet, now: u64) -> Element<'a, Message> {
    let mut body = column![].spacing(16).align_x(Alignment::Center);
    body = body.push(text("Pair a phone").size(18).color(t::text_primary()));
    let new_code = || action("New code", Message::PairPhoneNew);
    match sheet {
        Sheet::Showing(code) => {
            let left = sheet.remaining(now).unwrap_or(0);
            body = body.push(text("Scan this with JAIT on your phone. Your phone must be on the same Tailscale network.").size(14).color(t::text_secondary()));
            if sheet.is_expired(now) {
                body = body
                    .push(text("This code has expired.").size(14).color(t::danger()))
                    .push(new_code());
            } else {
                body = body
                    .push(qr_view(&code.payload))
                    .push(text(format!("Expires in {}", pair::clock(left))).size(14).color(t::text_secondary()));
            }
        }
        Sheet::Starting => {
            body = body.push(text("Getting a code…").size(14).color(t::text_secondary()));
        }
        Sheet::NoTailscale => {
            body = body
                .push(
                    text(
                        "Tailscale is not running on this Mac, so a phone could not reach it. \
                         Open Tailscale, sign in, then try again.",
                    )
                    .size(14)
                    .color(t::text_secondary()),
                )
                .push(new_code());
        }
        Sheet::HostOffline => {
            body = body
                .push(
                    text("The Terminal Host is not running, so there is nothing to pair with yet.")
                        .size(14)
                        .color(t::text_secondary()),
                )
                .push(new_code());
        }
        Sheet::Failed(why) => {
            body = body
                .push(text(why.clone()).size(14).color(t::danger()))
                .push(new_code());
        }
        Sheet::Closed => {}
    }
    body = body.push(
        button(text("Close").size(14))
            .on_press(Message::CloseModal)
            .padding([8, 24])
            .style(button::secondary),
    );
    let card = container(body).padding(28).max_width(420).style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_modal())),
        border: iced::Border { color: t::border(), width: 1.0, radius: 8.0.into() },
        ..Default::default()
    });
    crate::views::util::modal_backdrop(card).into()
}

fn action<'a>(label: &'static str, on_press: Message) -> Element<'a, Message> {
    row![button(text(label).size(14).color(Color::WHITE))
        .on_press(on_press)
        .padding([8, 24])
        .style(|_theme: &Theme, _status| button::Style {
            background: Some(iced::Background::Color(t::accent())),
            text_color: Color::WHITE,
            border: iced::Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        })]
    .into()
}

pub(crate) fn qr_view<'a>(payload: &str) -> Element<'a, Message> {
    match pair::modules(payload) {
        Some(modules) => Canvas::new(Qr { modules })
            .width(Length::Fixed(QR_SIDE))
            .height(Length::Fixed(QR_SIDE))
            .into(),
        None => text("This code is too long to draw.").size(14).color(t::danger()).into(),
    }
}

/// Dark modules on white whatever the theme: scanners need the contrast.
struct Qr {
    modules: Vec<Vec<bool>>,
}

impl canvas::Program<Message> for Qr {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), Color::WHITE);
        let n = self.modules.len();
        let cell = (bounds.width.min(bounds.height) / (n + 2 * QUIET) as f32).floor().max(1.0);
        let side = cell * n as f32;
        let origin = Point::new(
            ((bounds.width - side) / 2.0).floor(),
            ((bounds.height - side) / 2.0).floor(),
        );
        for (y, line) in self.modules.iter().enumerate() {
            for (x, dark) in line.iter().enumerate() {
                if *dark {
                    let p = Point::new(origin.x + x as f32 * cell, origin.y + y as f32 * cell);
                    frame.fill(&Path::rectangle(p, Size::new(cell, cell)), Color::BLACK);
                }
            }
        }
        vec![frame.into_geometry()]
    }
}
