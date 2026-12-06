//! The Claude pane's view (project 348): a header (Claude mark, session
//! name, status), the empty and ended states, and a body slot for the
//! Transcript (`transcript_slot`, filled by JRST-713). The strings are
//! prepared by `TerminalState::panel_view` from `claude::pane`, so this
//! module only lays them out.

use iced::widget::{column, container, row, Space};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme as t;
use crate::views::text;

/// Everything one Claude pane draws.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudePaneView {
    /// The pane's position in tree order.
    pub slot: usize,
    pub pinned: bool,
    pub subject: Subject,
}

/// What the pane is showing.
#[derive(Debug, Clone, PartialEq)]
pub enum Subject {
    /// A following pane in a tab that has had no Claude session yet.
    NoSession,
    Session(SessionHeader),
}

/// The header's content for one session.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionHeader {
    pub session_id: String,
    /// Session name (or its folder / id while it has no name).
    pub title: String,
    /// "Working · 12m 40s", "Idle", "Waiting" or "Ended · 14:32".
    pub status: String,
    /// The session ended: the pane keeps it, its gauges and Transcript
    /// frozen. The gauge strip (JRST-725) reads this.
    pub frozen: bool,
    /// A following pane whose focused Terminal runs no Claude (or whose
    /// session ended): the Terminal the session was last seen in.
    pub last_from: Option<String>,
}

impl ClaudePaneView {
    /// The session's name for the strip button, once the pane has one.
    pub fn session_title(&self) -> Option<String> {
        match &self.subject {
            Subject::Session(h) => Some(h.title.clone()),
            Subject::NoSession => None,
        }
    }
}

/// What a Claude pane draws inside its panel.
pub fn body<'a>(pane: ClaudePaneView) -> Element<'a, Message> {
    match pane.subject {
        Subject::NoSession => centred(EMPTY_TEXT),
        Subject::Session(h) => {
            let head = header(&h);
            let rule = iced::widget::rule::horizontal(1);
            let mut col = column![head, rule].spacing(6).height(Length::Fill);
            if let Some(line) = following_line(&h) {
                col = col.push(text(line).size(11).color(t::text_muted()));
            }
            col.push(transcript_slot(&h)).into()
        }
    }
}

/// What a following pane with no session says.
pub const EMPTY_TEXT: &str = "No Claude session yet \u{2014} run `claude` in a Terminal, or pin one";

/// "Following \u{b7} last from <Terminal>" when the session shown isn't in the
/// focused Terminal.
pub fn following_line(h: &SessionHeader) -> Option<String> {
    h.last_from.as_ref().map(|t| format!("Following \u{b7} last from {t}"))
}

fn centred<'a>(label: &'static str) -> Element<'a, Message> {
    container(text(label).size(13).color(t::text_muted()))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

fn header<'a>(h: &SessionHeader) -> Element<'a, Message> {
    let status_color = if h.frozen { t::text_muted() } else { t::text_secondary() };
    row![
        crate::views::terminal_mark::mark(crate::terminal_list::ProgramKind::Claude),
        container(
            text(h.title.clone())
                .size(12)
                .color(t::text_strong())
                .wrapping(iced::widget::text::Wrapping::None)
        )
        .clip(true)
        .width(Length::Fill),
        text(h.status.clone()).size(11).color(status_color),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// Where the Transcript goes (JRST-713 fills this): everything under the
/// header, gauge strip included. For now it is empty space.
pub fn transcript_slot<'a>(_session: &SessionHeader) -> Element<'a, Message> {
    Space::new().width(Length::Fill).height(Length::Fill).into()
}
