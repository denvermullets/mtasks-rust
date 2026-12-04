use iced::widget::text::LineHeight;
use iced::widget::{button, container, row, text_input};
use crate::views::text;
use iced::{Alignment, Border, Element, Length, Theme};

use crate::app::Message;
use crate::db::models::Project;
use crate::fonts;
use crate::theme as t;
use crate::views::display_panel::PANEL_WIDTH as POPOVER_WIDTH;
use crate::views::dropdown::dropdown;

/// The open Display or Filter panel, drawn under its header button.
pub enum HeaderPopover<'a> {
    Display(Element<'a, Message>),
    Filter(Element<'a, Message>),
}

/// The search box's undo key (the dashboard's search box shares it).
pub const SEARCH_KEY: &str = "header-search";

/// Id of the header search box, so a shortcut can focus it.
pub fn search_input_id() -> iced::widget::Id {
    crate::undo_input::id(SEARCH_KEY)
}

/// One breadcrumb segment. `on_press` navigates to that level; the last
/// crumb (the current page) is never clickable.
#[derive(Debug, Clone)]
pub struct Crumb {
    pub label: String,
    pub on_press: Option<Message>,
}

impl Crumb {
    pub fn new(label: impl Into<String>, on_press: Option<Message>) -> Self {
        Self { label: label.into(), on_press }
    }

    pub fn plain(label: impl Into<String>) -> Self {
        Self::new(label, None)
    }
}

/// The crumb trail: `›`-separated segments, the last in `current`, the rest
/// in `parent`. Parents with a target are text buttons that brighten on hover.
fn crumb_trail<'a>(
    mut trail: iced::widget::Row<'a, Message>,
    crumbs: Vec<Crumb>,
    size: f32,
    parent: iced::Color,
    current: iced::Color,
) -> iced::widget::Row<'a, Message> {
    let last = crumbs.len().saturating_sub(1);
    for (i, crumb) in crumbs.into_iter().enumerate() {
        if i > 0 {
            trail = trail.push(text("\u{203A}").size(size).color(t::text_muted())); // ›
        }
        trail = match crumb.on_press.filter(|_| i != last) {
            Some(msg) => trail.push(
                button(text(crumb.label).size(size))
                    .on_press(msg)
                    .padding(0)
                    .style(move |theme: &Theme, status| {
                        let mut style = button::text(theme, status);
                        style.text_color = match status {
                            button::Status::Hovered | button::Status::Pressed => current,
                            _ => parent,
                        };
                        style
                    }),
            ),
            None => trail.push(
                text(crumb.label)
                    .size(size)
                    .color(if i == last { current } else { parent }),
            ),
        };
    }
    trail
}

/// Whether `project` matches `needle` by name.
pub fn project_matches(project: &Project, needle: &str) -> bool {
    needle.is_empty() || project.name.to_lowercase().contains(needle)
}

/// "Update view" for a Modified Saved view: saves the working copy as the
/// view's definition. Disabled (no press) with a read-only token.
pub fn update_view_button<'a>(read_only: bool) -> Element<'a, Message> {
    button(text("Update view").size(13))
        .on_press_maybe((!read_only).then_some(Message::UpdateSavedView))
        .padding([5, 12])
        .style(button::secondary)
        .into()
}

/// "Save as new view" for a Modified Saved view: asks for a name and saves the
/// working copy as a new view. Disabled (no press) with a read-only token.
pub fn save_as_new_view_button<'a>(read_only: bool) -> Element<'a, Message> {
    button(text("Save as new view").size(13))
        .on_press_maybe((!read_only).then_some(Message::OpenSaveAsNewView))
        .padding([5, 12])
        .style(button::secondary)
        .into()
}

/// The header's Revert action for a Modified view.
pub fn revert_button<'a>() -> Element<'a, Message> {
    button(text("Revert").size(13))
        .on_press(Message::RevertSavedView)
        .padding([5, 12])
        .style(button::secondary)
        .into()
}

/// Rename for the open Saved view. Disabled (no press) with a read-only token.
pub fn rename_view_button<'a>(view_id: &str, read_only: bool) -> Element<'a, Message> {
    button(text("Rename").size(13))
        .on_press_maybe((!read_only).then(|| Message::OpenRenameSavedView(view_id.to_string())))
        .padding([5, 12])
        .style(button::secondary)
        .into()
}

/// Delete for the open Saved view (asks to confirm). Disabled (no press) with
/// a read-only token.
pub fn delete_view_button<'a>(view_id: &str, read_only: bool) -> Element<'a, Message> {
    button(text("Delete").size(13))
        .on_press_maybe((!read_only).then(|| Message::ConfirmDeleteSavedView(view_id.to_string())))
        .padding([5, 12])
        .style(button::secondary)
        .into()
}

/// Themed strip behind the transparent macOS title bar (see `main.rs`). macOS
/// still drags the window from here, but the app's view covers the title bar,
/// so the strip catches double-clicks itself (see `titlebar.rs`).
/// `height` is the macOS title bar's, which the window draws its traffic
/// lights in.
pub fn titlebar<'a>(title: String, height: f32) -> Element<'a, Message> {
    let bar = container(text(title).size(t::type_scale::XS).color(t::text_muted()))
        .center_x(Length::Fill)
        .center_y(Length::Fixed(height));
    // No fill or rule: the strip is part of the window background, as on
    // native macOS windows.
    iced::widget::mouse_area(bar).on_double_click(Message::TitlebarDoubleClick).into()
}

/// The dashboard's top bar (web `h-14 bg-menu border-b`): breadcrumb on the
/// left, the dashboard's menu on the right.
pub fn dashboard_bar<'a>(
    crumbs: Vec<Crumb>,
    menu: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let trail = crumb_trail(
        row![].spacing(t::space::S4).align_y(Alignment::Center),
        crumbs,
        t::type_scale::SM,
        t::text_muted(),
        t::text_primary(),
    );
    let bar = container(
        row![]
            .align_y(Alignment::Center)
            .push(trail)
            .push(iced::widget::space::horizontal())
            .push(menu),
    )
    .padding([0.0, t::space::S4])
    .center_y(Length::Fixed(t::space::S12 + t::space::S2))
    .width(Length::Fill)
    .style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::base(t::bg_primary()))),
        ..Default::default()
    });
    iced::widget::column![bar, hairline()].into()
}

/// Top strip above the main pane: breadcrumb on the left; Search, Display and
/// "+ New" on the right. `search_enabled` is false on views with nothing to
/// filter; `new_action` is `None` where "+ New" has no target. `board_controls`
/// is `Some(active_filter_count)` on the board, where Display and Filter apply,
/// and `None` elsewhere (the buttons are disabled). `show_controls` false drops
/// Search, Filter, Display and "+ New" entirely (project and issue detail).
/// `trail_action` sits right after the last crumb (the open issue's Claude
/// prompt button). There is no Back button: parent crumbs navigate.
#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    popover: Option<HeaderPopover<'a>>,
    crumbs: Vec<Crumb>,
    show_controls: bool,
    query: &'a str,
    search_enabled: bool,
    board_controls: Option<usize>,
    new_action: Option<Message>,
    trail_action: Option<Element<'a, Message>>,
    view_actions: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let trail = crumb_trail(
        row![].spacing(8).align_y(Alignment::Center),
        crumbs,
        14.0,
        t::text_secondary(),
        t::text_primary(),
    )
    .push(trail_action);

    let search = if search_enabled {
        crate::undo_input::text_input(SEARCH_KEY, "Search…", query, Message::HeaderSearchChanged)
    } else {
        crate::undo_input::UndoInput::from(text_input("", query).id(search_input_id()))
    }
    .list_keys()
    .padding([5, 10])
    .size(13)
    .width(Length::Fixed(220.0))
    .style(|theme: &Theme, status| {
        let mut style = text_input::default(theme, status);
        style.border.radius = t::radius::SM.into();
        style
    });

    let display = button(text("Display").size(13))
        .on_press_maybe(board_controls.map(|_| Message::OpenDisplayOptions))
        .padding([5, 12])
        .style(|theme: &Theme, status| button::Style {
            border: Border { radius: t::radius::SM.into(), ..Default::default() },
            ..button::secondary(theme, status)
        });

    // Filter button with an active-filter count badge.
    let filter_count = board_controls.unwrap_or(0);
    let filter_label = if filter_count > 0 {
        format!("Filter \u{b7} {}", filter_count)
    } else {
        "Filter".to_string()
    };
    let filter = button(text(filter_label).size(13))
        .on_press_maybe(board_controls.map(|_| Message::OpenFilterPanel))
        .padding([5, 12])
        .style(move |theme: &Theme, status| {
            let mut style = button::secondary(theme, status);
            // Active filters: a filled accent button, with the theme's
            // contrast-checked text on it. Accent text on the grey secondary
            // fill was unreadable in several themes.
            if filter_count > 0 {
                style.background = Some(iced::Background::Color(t::accent_fill(status)));
                style.text_color = t::on_accent(status);
            }
            style.border.radius = t::radius::SM.into();
            style
        });

    // The web's New button: `gap-1.5 px-3 py-1.5 text-xs rounded bg-accent`. Both
    // texts take their color from the style, so they follow hover.
    let enabled = new_action.is_some();
    let new_label = row![]
        .spacing(t::space::S1_5)
        .align_y(Alignment::Center)
        .push(
            text("+")
                .size(t::type_scale::SM)
                .line_height(LineHeight::Relative(t::type_scale::LH_XS * t::type_scale::XS / t::type_scale::SM))
                .font(fonts::bold_active()),
        )
        .push(
            text("New")
                .size(t::type_scale::XS)
                .line_height(LineHeight::Relative(t::type_scale::LH_XS)),
        );
    let mut new_button = button(new_label)
        .padding([t::space::S1_5, t::space::S3])
        .style(move |_theme: &Theme, status| button::Style {
            background: Some(iced::Background::Color(if enabled {
                t::accent_fill(status)
            } else {
                t::bg_card()
            })),
            text_color: if enabled {
                t::on_accent(status)
            } else {
                t::text_muted()
            },
            border: Border {
                radius: t::radius::SM.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    if let Some(msg) = new_action {
        new_button = new_button.on_press(msg);
    }

    // Each button's popover opens right under it (JRST-617). Escape is left to
    // the app's key handler, which closes any open modal.
    let (display_menu, filter_menu) = match popover {
        Some(HeaderPopover::Display(panel)) => (Some(panel), None),
        Some(HeaderPopover::Filter(panel)) => (None, Some(panel)),
        None => (None, None),
    };
    let display = dropdown(display, display_menu, POPOVER_WIDTH, Message::CloseModal).keyboard_escape();
    let filter = dropdown(filter, filter_menu, POPOVER_WIDTH, Message::CloseModal).keyboard_escape();

    // Always as tall as the "+ New" button, the tallest control, so the bar
    // keeps its height on pages that hide the controls (issue/project detail).
    let control_height = 2.0 * t::space::S1_5 + t::type_scale::XS * t::type_scale::LH_XS;
    let mut content = row![]
        .spacing(8)
        .height(Length::Fixed(control_height))
        .align_y(Alignment::Center)
        .push(trail)
        .push(iced::widget::space::horizontal())
        .push(view_actions);
    if show_controls {
        content = content
            .push(search)
            // Filter only shows where it applies (board and My Issues).
            .push(board_controls.is_some().then_some(filter))
            .push(display)
            .push(new_button);
    }

    // The panel's own color with a hairline under it, so the top of the
    // page's panel reads as one surface (macOS toolbar style).
    let bar = container(content)
        .padding([8, 16])
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::base(t::bg_primary()))),
            ..Default::default()
        });
    iced::widget::column![bar, hairline()].into()
}

/// A 1px rule in the theme's stroke, softened like the panels' outline.
fn hairline<'a>() -> Element<'a, Message> {
    container(iced::widget::Space::new().height(1.0))
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color({
                let c = t::border();
                iced::Color { a: c.a * 0.6, ..c }
            })),
            ..Default::default()
        })
        .into()
}
