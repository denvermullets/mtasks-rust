//! The "Sign in a phone" sheet (JRAN-131): a QR, the time left, and a new code
//! when it runs out. The logic is `phone_signin`; this only draws it.

use iced::widget::{button, column, container};
use iced::{Alignment, Color, Element, Theme};

use crate::app::Message;
use crate::host_client::pair::clock;
use crate::phone_signin::Sheet;
use crate::theme as t;
use crate::views::pair_phone::qr_view;
use crate::views::text;

/// The sheet's card, for the modal layer. `now` is unix seconds.
pub fn view<'a>(sheet: &'a Sheet, now: u64) -> Element<'a, Message> {
    let mut body = column![].spacing(16).align_x(Alignment::Center);
    body = body.push(text("Sign in a phone").size(18).color(t::text_primary()));
    let new_code = || action("New code");
    match sheet {
        Sheet::Showing(code) => {
            body = body.push(
                text("Scan this with JAIT on your phone. It signs the phone in as you, on all your teams.")
                    .size(14)
                    .color(t::text_secondary()),
            );
            if sheet.is_expired(now) {
                body = body.push(text("This code has expired.").size(14).color(t::danger())).push(new_code());
            } else {
                let left = sheet.remaining(now).unwrap_or(0);
                body = body
                    .push(qr_view(&code.payload))
                    .push(text(format!("Expires in {}", clock(left))).size(14).color(t::text_secondary()));
            }
        }
        Sheet::Requesting => {
            body = body.push(text("Getting a code…").size(14).color(t::text_secondary()));
        }
        Sheet::NotSignedIn => {
            body = body.push(
                text("Add your API token in Settings, Connection, then try again.")
                    .size(14)
                    .color(t::text_secondary()),
            );
        }
        Sheet::Failed(why) => {
            body = body.push(text(why.clone()).size(14).color(t::danger())).push(new_code());
        }
        Sheet::Closed => {}
    }
    body = body.push(
        button(text("Close").size(14)).on_press(Message::CloseModal).padding([8, 24]).style(button::secondary),
    );
    let card = container(body).padding(28).max_width(420).style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_modal())),
        border: iced::Border { color: t::border(), width: 1.0, radius: 8.0.into() },
        ..Default::default()
    });
    crate::views::util::modal_backdrop(card).into()
}

fn action<'a>(label: &'static str) -> Element<'a, Message> {
    button(text(label).size(14).color(Color::WHITE))
        .on_press(Message::SignInPhoneNew)
        .padding([8, 24])
        .style(|_theme: &Theme, _status| button::Style {
            background: Some(iced::Background::Color(t::accent())),
            text_color: Color::WHITE,
            border: iced::Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}
