//! The Terminal's program mark and state dot, shared by the sidebar's
//! Terminals section and the command palette so both draw the same thing:
//! the real Claude mark or the `>_` glyph, with the state dot sitting on the
//! mark's lower-right corner, and one Dot to colour mapping.

use iced::widget::{container, stack};
use iced::{alignment, Background, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::terminal_list::{Dot, ProgramKind};
use crate::theme as t;
use crate::views::text;

/// The square the mark and its dot share.
const SLOT: f32 = 20.0;
const MARK_SIZE: f32 = 14.0;
const DOT_SIZE: f32 = 7.0;

/// The colour of a state dot.
pub fn dot_color(dot: Dot) -> Color {
    match dot {
        Dot::NeedsYou => t::warning(),
        Dot::NeedsYouError => t::danger(),
        Dot::Working => t::accent(),
        Dot::Idle => t::text_muted(),
    }
}

/// A plain state dot (the header's counts use it on its own).
pub fn dot<'a>(c: Color) -> Element<'a, Message> {
    container(iced::widget::Space::new().width(DOT_SIZE).height(DOT_SIZE))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

/// The official Claude mark, fetched unmodified from Anthropic's own site:
/// https://claude.ai/favicon.svg (same file at https://claude.com/favicon.svg).
/// Never redraw or approximate it; replace the file with a newer official one.
const CLAUDE_MARK: &[u8] = include_bytes!("../../assets/claude-mark.svg");

fn claude_mark<'a>() -> Element<'a, Message> {
    static HANDLE: std::sync::OnceLock<iced::widget::svg::Handle> = std::sync::OnceLock::new();
    let handle = HANDLE.get_or_init(|| iced::widget::svg::Handle::from_memory(CLAUDE_MARK)).clone();
    iced::widget::svg(handle).width(MARK_SIZE).height(MARK_SIZE).into()
}

/// The program's mark: the Claude mark for Claude Code, the generic terminal
/// glyph for everything else.
pub fn mark<'a>(kind: ProgramKind) -> Element<'a, Message> {
    match kind {
        ProgramKind::Claude => claude_mark(),
        ProgramKind::Generic => text(">_").size(13).font(crate::fonts::SYMBOL).color(t::text_secondary()).into(),
    }
}

/// The mark with the state dot overlaid on its lower-right corner.
pub fn marked<'a>(kind: ProgramKind, state: Dot) -> Element<'a, Message> {
    let mark = container(mark(kind)).center_x(Length::Fill).center_y(Length::Fill);
    let corner = container(dot(dot_color(state)))
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Bottom)
        .width(Length::Fill)
        .height(Length::Fill);
    container(stack![mark, corner]).width(SLOT).height(SLOT).into()
}
