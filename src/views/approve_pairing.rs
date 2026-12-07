//! The Approve dialog (JRST-855): a device on the tailnet wants to pair; show
//! its Tailscale node name and login with Approve and Deny. The state is
//! `host_client::approve`. Drawn over everything, whatever modal is open.

use iced::widget::{button, column, container, row};
use iced::{Color, Element, Theme};

use crate::app::Message;
use crate::host_client::approve::Request;
use crate::theme as t;
use crate::views::text;

/// The dialog for `req`; `behind` more are waiting after it.
pub fn view<'a>(req: &'a Request, behind: usize) -> Element<'a, Message> {
    let mut body = column![]
        .spacing(16)
        .push(text("Approve this device?").size(18).color(t::text_primary()))
        .push(
            text("A device on your Tailscale network wants to pair with your Terminals.")
                .size(14)
                .color(t::text_secondary()),
        )
        .push(
            column![]
                .spacing(4)
                .push(text(req.node_name.clone()).size(16).color(t::text_primary()))
                .push(text(req.login.clone()).size(14).color(t::text_secondary())),
        );
    if behind > 0 {
        body = body.push(text(format!("{behind} more waiting")).size(13).color(t::text_secondary()));
    }
    body = body.push(
        row![]
            .spacing(8)
            .push(
                button(text("Approve").size(14).color(Color::WHITE))
                    .on_press(Message::PairingApprove)
                    .padding([8, 24])
                    .style(button::primary),
            )
            .push(
                button(text("Deny").size(14))
                    .on_press(Message::PairingDeny)
                    .padding([8, 24])
                    .style(button::secondary),
            ),
    );
    let card = container(body).padding(28).max_width(420).style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_modal())),
        border: iced::Border { color: t::border(), width: 1.0, radius: 8.0.into() },
        ..Default::default()
    });
    crate::views::util::modal_backdrop(card).into()
}
