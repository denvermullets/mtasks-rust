//! The Claude panel's view (project 348): a header (Claude mark, session
//! name, status, Following/Pinned chip), the empty and ended states, and a
//! body slot for the Transcript (`transcript_slot`, filled by JRST-713). The
//! strings are prepared by `TerminalState::panel_view` from `claude::panel`,
//! so this module only lays them out.

use iced::widget::{button, column, container, row, Space};
use iced::{Alignment, Element, Length, Theme};

use crate::app::Message;
use crate::claude::panel::{PickGroups, PickRow};
use crate::terminal::TerminalMessage;
use crate::theme as t;
use crate::views::text;

pub mod transcript;
mod gauges;

/// Everything the Claude panel draws.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudePanelView {
    pub pinned: bool,
    pub subject: Subject,
    /// The pin picker's sessions, when it is open (always in the empty state).
    pub picker: Option<PickGroups>,
}

/// What the panel is showing.
#[derive(Debug, Clone, PartialEq)]
pub enum Subject {
    /// A following panel in a tab that has had no Claude session yet.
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
    /// The session ended: the panel keeps it, its gauges and Transcript
    /// frozen. The gauge strip (JRST-725) reads this.
    pub frozen: bool,
    /// A following panel whose focused Terminal runs no Claude (or whose
    /// session ended): the Terminal the session was last seen in.
    pub last_from: Option<String>,
    /// The session's Transcript (rows held while a panel shows them).
    pub transcript: transcript::TranscriptView,
    /// The gauge strip's figures and open detail (JRST-725).
    pub gauges: crate::claude::gauge_store::GaugePanel,
}

/// What the Claude panel draws.
pub fn body<'a>(pane: ClaudePanelView) -> Element<'a, Message> {
    // A press anywhere in the panel that no button took marks it focused.
    iced::widget::mouse_area(content(pane))
        .on_press(Message::Terminal(TerminalMessage::FocusClaudePanel))
        .into()
}

fn content<'a>(pane: ClaudePanelView) -> Element<'a, Message> {
    let pinned = pane.pinned;
    let picker = pane.picker.map(picker_list);
    match pane.subject {
        Subject::NoSession => {
            let head = row![Space::new().width(Length::Fill), chip(pinned, None), close_button()]
                .spacing(8)
                .align_y(Alignment::Center);
            let mut col = column![head, centred(EMPTY_TEXT)].spacing(6).height(Length::Fill);
            if let Some(list) = picker {
                col = col.push(list);
            }
            col.into()
        }
        Subject::Session(h) => {
            let head = header(&h, chip(pinned, Some(&h.session_id)));
            let rule = iced::widget::rule::horizontal(1);
            let mut col = column![head, rule].spacing(6).height(Length::Fill);
            if let Some(line) = following_line(&h) {
                col = col.push(text(line).size(11).color(t::text_muted()));
            }
            if let Some(list) = picker {
                col = col.push(list);
            }
            col.push(transcript_slot(&h)).into()
        }
    }
}

/// The pin picker: live sessions in three groups. A row pins the panel.
fn picker_list<'a>(groups: PickGroups) -> Element<'a, Message> {
    if groups.is_empty() {
        return text("No live Claude sessions").size(11).color(t::text_muted()).into();
    }
    let mut col = column![].spacing(2);
    for (label, rows) in [
        ("This tab", groups.this_tab),
        ("Other tabs", groups.other_tabs),
        ("Outside the app", groups.outside),
    ] {
        if rows.is_empty() {
            continue;
        }
        col = col.push(text(label).size(10).color(t::text_muted()));
        for r in rows {
            col = col.push(picker_row(r));
        }
    }
    crate::views::scrollbar::scrollable(col).height(Length::Shrink).into()
}

fn picker_row<'a>(r: PickRow) -> Element<'a, Message> {
    let folder = r.folder.unwrap_or_default();
    let line = row![
        container(text(r.title).size(12).wrapping(iced::widget::text::Wrapping::None)).clip(true).width(Length::FillPortion(3)),
        container(text(folder).size(11).color(t::text_muted()).wrapping(iced::widget::text::Wrapping::None))
            .clip(true)
            .width(Length::FillPortion(3)),
        text(r.place).size(11).color(t::text_secondary()),
        text(r.status).size(11).color(t::text_secondary()),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    button(line)
        .padding([2, 6])
        .width(Length::Fill)
        .on_press(Message::Terminal(TerminalMessage::PinClaudePanel(r.session_id)))
        .style(chip_style)
        .into()
}

/// What a following panel with no session says.
pub const EMPTY_TEXT: &str = "No Claude session yet \u{2014} run `claude` in a Terminal, or pin one";

/// "Following · last from <Terminal>" when the session shown isn't in the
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

/// The Following/Pinned chip: "Following" with an accent dot, or "Pinned"
/// with a pin. Clicking a following panel's chip pins its session; clicking a
/// pinned panel's chip follows again. `session` is the session a following
/// panel would pin; without one the chip does nothing.
fn chip<'a>(pinned: bool, session: Option<&str>) -> Element<'a, Message> {
    let content: Element<'a, Message> = if pinned {
        row![
            crate::views::terminal_panel::strip_icon_sized(
                crate::views::terminal_panel::ICON_PIN,
                t::text_secondary(),
                11.0
            ),
            text("Pinned").size(11)
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![dot(), text("Following").size(11)].spacing(4).align_y(Alignment::Center).into()
    };
    let message = if pinned {
        Some(Message::Terminal(TerminalMessage::FollowClaudePanel))
    } else {
        session.map(|id| Message::Terminal(TerminalMessage::PinClaudePanel(id.to_string())))
    };
    button(content).padding([1, 6]).on_press_maybe(message).style(chip_style).into()
}

/// The header's panel icon (shaded, like the strip's toggle while open):
/// closes the panel only, never the Claude session.
fn close_button<'a>() -> Element<'a, Message> {
    let icon = crate::views::terminal_panel::strip_icon_sized(
        crate::views::terminal_panel::ICON_CLAUDE_PANEL_FILLED,
        t::text_secondary(),
        14.0,
    );
    button(icon)
        .padding([2, 6])
        .on_press(Message::Terminal(TerminalMessage::CloseClaudePanel))
        .style(chip_style)
        .into()
}

/// Opens the pin picker (a pinned panel can be re-pinned to another session).
fn pick_button<'a>() -> Element<'a, Message> {
    button(text("Pick\u{2026}").size(11))
        .padding([1, 6])
        .on_press(Message::Terminal(TerminalMessage::ToggleClaudePicker))
        .style(chip_style)
        .into()
}

fn dot<'a>() -> Element<'a, Message> {
    container(Space::new().width(6).height(6))
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::accent())),
            border: iced::Border { radius: 3.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn chip_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: hovered.then(|| iced::Background::Color(t::bg_card_focused())),
        text_color: t::text_secondary(),
        border: iced::Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    }
}

fn header<'a>(h: &SessionHeader, chip: Element<'a, Message>) -> Element<'a, Message> {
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
        text(h.status.clone()).size(11).color(status_color).wrapping(iced::widget::text::Wrapping::None),
        pick_button(),
        chip,
        close_button(),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// Under the header: the gauge strip (JRST-725), then the session's Transcript.
///
/// Built inside `responsive`, so the panel's own width reaches the layout
/// with no message and no timer: iced re-runs it only when the width changes.
pub fn transcript_slot<'a>(session: &SessionHeader) -> Element<'a, Message> {
    let session = session.clone();
    iced::widget::responsive(move |size| {
        let narrow = is_narrow(size.width);
        column![gauges::view(&session, narrow), transcript::view(&session.transcript, narrow)]
            .spacing(6)
            .height(Length::Fill)
            .into()
    })
    .into()
}

/// Below this panel width (px) the panel uses its narrow layout (a side Dock).
pub const NARROW_BELOW: f32 = 340.0;

/// The one layout decision: is a panel this wide narrow?
pub fn is_narrow(width: f32) -> bool {
    width < NARROW_BELOW
}

/// The items a list detail shows: all of them, or only the latest when narrow.
pub fn visible_events<T>(items: &[T], narrow: bool) -> &[T] {
    if narrow { &items[items.len().saturating_sub(1)..] } else { items }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_is_below_the_threshold_only() {
        assert!(is_narrow(NARROW_BELOW - 1.0));
        assert!(!is_narrow(NARROW_BELOW));
        assert!(!is_narrow(800.0));
    }

    #[test]
    fn narrow_details_keep_only_the_latest_event() {
        let items = [1, 2, 3];
        assert_eq!(visible_events(&items, false), &[1, 2, 3]);
        assert_eq!(visible_events(&items, true), &[3]);
        assert!(visible_events::<i32>(&[], true).is_empty());
    }
}
