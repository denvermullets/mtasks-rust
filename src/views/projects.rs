use iced::widget::{button, column, container, responsive, row, text_editor};
use crate::views::text;
use iced::{Alignment, Border, Color, Element, Length, Theme};

use chrono::Datelike;

use crate::app::{Message, ProjectSort, SortDir};
use crate::scroll::{track, ScrollKey};
use jait_core::models::{Issue, Member, Priority, Project, ProjectStatus, RoadmapCommitment};
use crate::theme as t;
use crate::theme::{radius, space, type_scale};
use crate::form_focus::{MenuId, Stop};
use crate::views::{date_picker, form_page, progress_chart, util};

pub struct ProjectFormState {
    pub name: String,
    pub description: crate::undo_editor::UndoableContent,
    pub status: ProjectStatus,
    pub priority: Priority,
    pub lead_id: Option<String>,
    pub start_date: String,
    pub due_date: String,
    pub roadmap_commitment: Option<RoadmapCommitment>,
    /// Inline validation message shown under the name field. `None` = valid.
    pub error: Option<String>,
    /// The sidebar select whose menu is open.
    pub open_menu: Option<ProjectMenu>,
    /// The keyboard's select and menu cursor (Tab, arrows).
    pub keys: crate::form_focus::Keys,
}

/// The project form's sidebar selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectMenu {
    Status,
    Priority,
    Lead,
    Roadmap,
}

impl ProjectFormState {
    pub fn new() -> Self {
        Self {
            name: String::new(),
            description: crate::undo_editor::UndoableContent::new(),
            status: ProjectStatus::Backlog,
            priority: Priority::None,
            lead_id: None,
            start_date: String::new(),
            due_date: String::new(),
            roadmap_commitment: None,
            error: None,
            open_menu: None,
            keys: crate::form_focus::Keys::default(),
        }
    }

    pub fn description_text(&self) -> String {
        self.description.text()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberOption {
    pub id: Option<String>,
    pub name: String,
}

impl std::fmt::Display for MemberOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoadmapOption(pub Option<RoadmapCommitment>);

impl std::fmt::Display for RoadmapOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(c) => write!(f, "{}", c),
            None => write!(f, "—"),
        }
    }
}

const STATUSES: [ProjectStatus; 5] = [
    ProjectStatus::Backlog,
    ProjectStatus::Started,
    ProjectStatus::Paused,
    ProjectStatus::Completed,
    ProjectStatus::Cancelled,
];

const PRIORITIES: [Priority; 5] = [
    Priority::Urgent,
    Priority::High,
    Priority::Medium,
    Priority::Low,
    Priority::None,
];

const ROADMAPS: [RoadmapOption; 4] = [
    RoadmapOption(None),
    RoadmapOption(Some(RoadmapCommitment::Now)),
    RoadmapOption(Some(RoadmapCommitment::Next)),
    RoadmapOption(Some(RoadmapCommitment::Later)),
];

const NAME_PLACEHOLDER: &str = "Project name";
const DESCRIPTION_KEY: &str = "project-form-description";

/// The form's Tab order, as on screen: name, description, then the
/// Properties sidebar top to bottom.
pub fn tab_order() -> Vec<Stop> {
    let menu = |m| Stop::Menu(MenuId::Project(m));
    vec![
        Stop::field(form_page::title_input_key(NAME_PLACEHOLDER)),
        Stop::field(DESCRIPTION_KEY),
        menu(ProjectMenu::Status),
        menu(ProjectMenu::Priority),
        menu(ProjectMenu::Lead),
        Stop::field(date_picker::input_key(date_picker::DateField::ProjectStart)),
        Stop::field(date_picker::input_key(date_picker::DateField::ProjectDue)),
        menu(ProjectMenu::Roadmap),
    ]
}

/// The rows of `which`'s menu: label, whether it is the current value, and
/// the message picking it. The view and the keyboard both read this.
pub fn menu_options(form: &ProjectFormState, which: ProjectMenu, members: &[Member]) -> Vec<(String, bool, Message)> {
    match which {
        ProjectMenu::Status => STATUSES
            .iter()
            .map(|s| (s.to_string(), *s == form.status, Message::ProjectStatusChanged(*s)))
            .collect(),
        ProjectMenu::Priority => PRIORITIES
            .iter()
            .map(|p| (p.to_string(), *p == form.priority, Message::ProjectPriorityChanged(*p)))
            .collect(),
        ProjectMenu::Lead => std::iter::once(("\u{2014}".to_string(), form.lead_id.is_none(), Message::ProjectLeadChanged(None)))
            .chain(members.iter().map(|m| {
                (m.name.clone(), form.lead_id.as_ref() == Some(&m.id), Message::ProjectLeadChanged(Some(m.id.clone())))
            }))
            .collect(),
        ProjectMenu::Roadmap => ROADMAPS
            .iter()
            .map(|r| (r.to_string(), r.0 == form.roadmap_commitment, Message::ProjectRoadmapCommitmentChanged(r.0)))
            .collect(),
    }
}

/// The full-page "New project" form (web `projects/new`): name and
/// description on the left, the Properties sidebar on the right.
pub fn page<'a>(
    form: &'a ProjectFormState,
    members: &'a [Member],
    date_picker_state: Option<&date_picker::DatePickerState>,
) -> Element<'a, Message> {
    // Left: icon + big name, then the description (web `projects/new`).
    let icon = container(text("\u{25a3}").size(type_scale::LG).color(t::accent()))
        .center_x(Length::Fixed(40.0))
        .center_y(Length::Fixed(40.0))
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(Color { a: 0.2, ..t::accent() })),
            border: Border { radius: radius::SM.into(), ..Default::default() },
            ..Default::default()
        });
    let name = column![]
        .spacing(space::S2)
        .width(Length::Fill)
        .push(form_page::title_input(NAME_PLACEHOLDER, &form.name, Message::ProjectNameChanged))
        .push(form.error.as_deref().map(form_page::error_text));
    let left = column![]
        .spacing(space::S8)
        .push(row![].spacing(space::S4).align_y(Alignment::Center).push(icon).push(name))
        .push(
            column![]
                .spacing(space::S3)
                .push(form_page::caption("Description"))
                .push(
                    crate::undo_editor::view(
                        &form.description,
                        Message::ProjectDescriptionChanged,
                        text_editor::Binding::from_key_press,
                    )
                    .id(crate::undo_input::id(DESCRIPTION_KEY))
                    .placeholder("Add description\u{2026}")
                    .padding(0)
                    .size(type_scale::SM)
                    .style(form_page::borderless_editor)
                    .height(Length::Fixed(160.0)),
                ),
        );

    // Right: the Properties sidebar, actions at its foot.
    let field = |label: &str, control: Element<'a, Message>| -> Element<'a, Message> {
        column![].spacing(space::S2).push(form_page::small_caption(label)).push(control).into()
    };
    let today = chrono::Local::now().date_naive();
    let date = |field: date_picker::DateField, value: &'a str, on_change: fn(String) -> Message| {
        date_picker::view(
            date_picker::DateInput {
                field,
                value,
                placeholder: "yyyy-mm-dd",
                on_change,
                on_commit: None,
                look: date_picker::Look::Field,
            },
            date_picker_state,
            today,
        )
    };
    // A sidebar select showing its current value, its menu while open.
    let select = |which: ProjectMenu| -> Element<'a, Message> {
        let rows = menu_options(form, which, members);
        let value = rows.iter().find(|(_, current, _)| *current).map(|(l, _, _)| l.clone()).unwrap_or_default();
        let open = form.open_menu == Some(which);
        form_page::select(
            value,
            open,
            form.keys.focused == Some(MenuId::Project(which)),
            Message::ProjectFormMenuToggled(which),
            Message::ProjectFormMenuClosed,
            move || form_page::option_menu(rows, Some(form.keys.cursor.row)),
        )
    };
    let actions = column![]
        .spacing(space::S3)
        .push(
            form_page::submit_button("Create Project", Message::SaveProject)
                .width(Length::Fill),
        )
        .push(form_page::cancel_button().width(Length::Fill));
    let sidebar = column![]
        .spacing(space::S6)
        .push(field("Status", select(ProjectMenu::Status)))
        .push(field("Priority", select(ProjectMenu::Priority)))
        .push(field("Lead", select(ProjectMenu::Lead)))
        .push(field("Start Date", date(date_picker::DateField::ProjectStart, &form.start_date, Message::ProjectStartDateChanged)))
        .push(field("Due Date", date(date_picker::DateField::ProjectDue, &form.due_date, Message::ProjectDueDateChanged)))
        .push(field("Roadmap commitment", select(ProjectMenu::Roadmap)))
        .push(column![form_page::rule(), actions].spacing(space::S6));
    let sidebar = container(crate::views::scrollbar::scrollable(sidebar.padding(space::S6)).height(Length::Fill))
        .width(Length::Fixed(util::SIDEBAR_WIDTH))
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_menu())),
            border: Border { color: t::border(), width: 1.0, radius: 0.0.into() },
            ..Default::default()
        });

    row![form_page::left(left, form_page::WIDTH_3XL), sidebar]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ── Projects table (JAIT-181) ──

/// Row dividers draw at half strength (web `divide-stroke/50`).
const ROW_SEPARATOR_ALPHA: f32 = 0.5;
/// Initials in the 20px lead avatar stay at 10px: XS (12) is too wide for two
/// letters in a 20px circle.
const AVATAR_INITIALS_SIZE: f32 = 10.0;
const COL_HEALTH: f32 = 150.0;
const COL_PRIORITY: f32 = 100.0;
const COL_LEAD: f32 = 56.0;
const COL_TARGET: f32 = 120.0;
const COL_STATUS: f32 = 130.0;
const COL_TREND: f32 = 90.0;
/// The Name column never gets narrower than this; optional columns drop first.
const NAME_MIN_WIDTH: f32 = 160.0;
/// Pane width below which the controls row splits into two lines.
const CONTROLS_ONE_LINE_MIN_WIDTH: f32 = 720.0;
/// Pane width below which the "N projects" count is hidden.
const CONTROLS_COUNT_MIN_WIDTH: f32 = 460.0;
/// Pane width below which the "Sort by" caption is hidden.
const CONTROLS_SORT_CAPTION_MIN_WIDTH: f32 = 420.0;

/// Which optional table columns fit. Name and Status always show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    health: bool,
    priority: bool,
    lead: bool,
    trend: bool,
    target: bool,
}

impl Columns {
    /// Drops columns least-important first (Burndown, Lead, Priority, Health,
    /// Target) until Name keeps `NAME_MIN_WIDTH` in a table `width` wide. Pure.
    fn fitting(width: f32) -> Self {
        let mut cols = Columns { health: true, priority: true, lead: true, trend: true, target: true };
        let needed = |c: &Columns| {
            let fixed = [
                (c.health, COL_HEALTH),
                (c.priority, COL_PRIORITY),
                (c.lead, COL_LEAD),
                (c.trend, COL_TREND),
                (c.target, COL_TARGET),
                (true, COL_STATUS),
            ];
            2.0 * space::S4
                + NAME_MIN_WIDTH
                + fixed.iter().filter(|(on, _)| *on).map(|(_, w)| w + space::S3).sum::<f32>()
        };
        let drops: [fn(&mut Columns); 5] = [
            |c| c.trend = false,
            |c| c.lead = false,
            |c| c.priority = false,
            |c| c.health = false,
            |c| c.target = false,
        ];
        for drop in drops {
            if needed(&cols) <= width {
                break;
            }
            drop(&mut cols);
        }
        cols
    }
}

/// Full-pane Projects table: a controls row (sort + hide-completed + new), a
/// column header, then one clickable row per project. `projects` arrives already
/// filtered + sorted by the caller (`App::view`) so "Hide completed" and sorting
/// never re-query.
pub fn list_view<'a>(
    projects: &[&'a Project],
    members: &'a [Member],
    sort: ProjectSort,
    dir: SortDir,
    hide_completed: bool,
    issues: &'a [Issue],
) -> Element<'a, Message> {
    // Everything is built inside `responsive`: which controls and columns fit
    // depends on the pane width (the terminal panel can take much of it), and
    // that is only known at layout.
    let projects: Vec<&'a Project> = projects.to_vec();
    let body = responsive(move |size| {
        let controls = controls_row(&projects, sort, dir, hide_completed, size.width);
        let table = table(&projects, members, issues, Columns::fitting(size.width));
        column![]
            .spacing(0)
            .width(Length::Fill)
            .push(container(controls).padding([10, 16]))
            .push(
                container(iced::widget::rule::horizontal(1)).style(|_theme: &Theme| container::Style {
                    background: Some(iced::Background::Color(t::border())),
                    ..Default::default()
                }),
            )
            .push(table)
            .into()
    });

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: t::repaint(t::bg_primary()),
            ..Default::default()
        })
        .into()
}

/// Sort by … | Hide completed | N projects | + New Project. Below
/// `CONTROLS_ONE_LINE_MIN_WIDTH` the sort buttons take their own line, and the
/// count and "Sort by" caption drop on very narrow panes.
fn controls_row<'a>(
    projects: &[&'a Project],
    sort: ProjectSort,
    dir: SortDir,
    hide_completed: bool,
    width: f32,
) -> Element<'a, Message> {
    let mut sort_row = row![]
        .spacing(6)
        .align_y(Alignment::Center)
        .push(
            (width >= CONTROLS_SORT_CAPTION_MIN_WIDTH)
                .then(|| text("Sort by").size(type_scale::XS).color(t::text_muted())),
        );
    for option in ProjectSort::ALL {
        let active = option == sort;
        let mut label = row![].spacing(space::S1).align_y(Alignment::Center).push(
            text(option.label())
                .size(type_scale::XS)
                .color(if active {
                    t::text_strong()
                } else {
                    t::text_secondary()
                }),
        );
        if active {
            label = label.push(
                text(dir.arrow())
                    .size(type_scale::XS)
                    .color(t::text_secondary()),
            );
        }
        sort_row = sort_row.push(
            button(label)
                .on_press(Message::ProjectSortChanged(option))
                .padding([space::S0_5, space::S2])
                .style(move |_theme: &Theme, _status| button::Style {
                    background: active.then_some(iced::Background::Color(t::bg_card_focused())),
                    text_color: t::text_primary(),
                    border: Border {
                        color: if active {
                            t::border()
                        } else {
                            Color::TRANSPARENT
                        },
                        width: 1.0,
                        radius: radius::SM.into(),
                    },
                    ..Default::default()
                }),
        );
    }

    let hide_label = if hide_completed {
        "Show completed"
    } else {
        "Hide completed"
    };
    let hide_button = button(
        text(hide_label)
            .size(type_scale::XS)
            .color(t::text_secondary())
            .wrapping(text::Wrapping::None),
    )
    .on_press(Message::ToggleHideCompletedProjects)
    .padding([space::S1_5, space::S2_5])
    .style(button::text);
    let count = (width >= CONTROLS_COUNT_MIN_WIDTH).then(|| {
        text(format!(
            "{} project{}",
            projects.len(),
            if projects.len() == 1 { "" } else { "s" }
        ))
        .size(type_scale::XS)
        .color(t::text_muted())
        .wrapping(text::Wrapping::None)
    });
    let new_button = button(text("+ New Project").size(type_scale::XS).wrapping(text::Wrapping::None))
        .on_press(Message::CreateProject)
        .padding([space::S1_5, space::S3])
        .style(accent_button);

    if width >= CONTROLS_ONE_LINE_MIN_WIDTH {
        row![]
            .spacing(12)
            .align_y(Alignment::Center)
            .push(sort_row)
            .push(iced::widget::space::horizontal())
            .push(hide_button)
            .push(count)
            .push(new_button)
            .into()
    } else {
        column![]
            .spacing(space::S2)
            .push(sort_row)
            .push(
                row![]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .push(hide_button)
                    .push(count)
                    .push(iced::widget::space::horizontal())
                    .push(new_button),
            )
            .into()
    }
}

/// Column header + one row per project, showing only the `cols` that fit.
fn table<'a>(
    projects: &[&'a Project],
    members: &'a [Member],
    issues: &'a [Issue],
    cols: Columns,
) -> Element<'a, Message> {
    let header = row![]
        .spacing(space::S3)
        .padding([space::S2, space::S4])
        .align_y(Alignment::Center)
        .push(header_cell("Name", Length::Fill))
        .push(cols.health.then(|| header_cell("Health", Length::Fixed(COL_HEALTH))))
        .push(cols.priority.then(|| header_cell("Priority", Length::Fixed(COL_PRIORITY))))
        .push(cols.lead.then(|| header_cell("Lead", Length::Fixed(COL_LEAD))))
        .push(cols.trend.then(|| header_cell("Burndown", Length::Fixed(COL_TREND))))
        .push(cols.target.then(|| header_cell("Target", Length::Fixed(COL_TARGET))))
        .push(header_cell("Status", Length::Fixed(COL_STATUS)));

    let mut rows = column![].width(Length::Fill);
    if projects.is_empty() {
        rows = rows.push(
            container(
                column![]
                    .spacing(10)
                    .align_x(Alignment::Center)
                    .push(
                        text("No projects yet")
                            .size(type_scale::SM)
                            .color(t::text_muted()),
                    )
                    .push(
                        button(
                            text("Create your first project")
                                .size(type_scale::SM)
                                .color(t::accent()),
                        )
                        .on_press(Message::CreateProject)
                        .padding(0)
                        .style(button::text),
                    ),
            )
            .center_x(Length::Fill)
            .padding(space::S10),
        );
    } else {
        for &project in projects {
            rows = rows.push(project_row(project, members, issues, cols));
            rows = rows.push(container(iced::widget::rule::horizontal(1)).style(|_theme: &Theme| {
                container::Style {
                    background: Some(iced::Background::Color(
                        t::border().scale_alpha(ROW_SEPARATOR_ALPHA),
                    )),
                    ..Default::default()
                }
            }));
        }
    }

    column![]
        .spacing(0)
        .width(Length::Fill)
        .push(header)
        .push(
            container(iced::widget::rule::horizontal(1)).style(|_theme: &Theme| container::Style {
                background: Some(iced::Background::Color(t::border())),
                ..Default::default()
            }),
        )
        .push(track(crate::views::scrollbar::scrollable(rows), ScrollKey::Projects).height(Length::Fill))
        .into()
}

fn header_cell<'a>(label: &'a str, width: Length) -> Element<'a, Message> {
    container(text(label).size(type_scale::XS).color(t::text_muted()))
        .width(width)
        .into()
}

fn project_row<'a>(
    project: &'a Project,
    members: &'a [Member],
    issues: &'a [Issue],
    cols: Columns,
) -> Element<'a, Message> {
    let behind = jait_core::progress_chart::behind_schedule(project, issues, jait_core::progress_chart::today());
    let (health_color, health_label) = project_health(project, behind);
    let priority = project.priority_enum();

    let name_cell = container(crate::views::truncated::truncated(
        project.name.as_str(),
        type_scale::SM,
        t::text_primary(),
    ))
    .width(Length::Fill);

    let health_cell = container(
        row![]
            .spacing(space::S1_5)
            .align_y(Alignment::Center)
            .push(text("\u{25CF}").size(type_scale::XS).color(health_color))
            .push(
                text(health_label)
                    .size(type_scale::XS)
                    .color(t::text_secondary()),
            ),
    )
    .width(Length::Fixed(COL_HEALTH));

    let priority_cell = container(
        row![]
            .spacing(space::S1)
            .align_y(Alignment::Center)
            .push(
                text("\u{25B3}")
                    .size(type_scale::XS)
                    .color(t::priority_color(priority)),
            )
            .push(
                text(format!("{priority}"))
                    .size(type_scale::XS)
                    .color(t::text_secondary()),
            ),
    )
    .width(Length::Fixed(COL_PRIORITY));

    let lead_cell =
        container(lead_avatar(project.lead_id.as_deref(), members)).width(Length::Fixed(COL_LEAD));

    let trend_cell = cols.trend.then(|| {
        let trend_data = jait_core::progress_chart::compute(project, issues, jait_core::progress_chart::today());
        container(if trend_data.snapshots.is_empty() {
            text("\u{2014}")
                .size(type_scale::XS)
                .color(t::text_muted())
                .into()
        } else {
            progress_chart::sparkline(trend_data, COL_TREND - 12.0)
        })
        .width(Length::Fixed(COL_TREND))
    });

    let target_color = if behind {
        t::danger()
    } else {
        t::text_secondary()
    };
    let target_cell = container(match project.due_date.as_deref() {
        Some(d) if !d.is_empty() => text(format_target_date(d))
            .size(type_scale::SM)
            .color(target_color),
        _ => text("\u{2014}")
            .size(type_scale::SM)
            .color(t::text_muted()),
    })
    .width(Length::Fixed(COL_TARGET));

    let status_cell =
        container(progress_status(project.progress_percentage)).width(Length::Fixed(COL_STATUS));

    let row_content = row![]
        .spacing(space::S3)
        .padding([space::S3, space::S4])
        .align_y(Alignment::Center)
        .push(name_cell)
        .push(cols.health.then_some(health_cell))
        .push(cols.priority.then_some(priority_cell))
        .push(cols.lead.then_some(lead_cell))
        .push(trend_cell)
        .push(cols.target.then_some(target_cell))
        .push(status_cell);

    // A flat button rather than a `mouse_area`, so the row can take the hover
    // fill from the button status without sending a message per pointer move.
    let row = button(row_content)
        .on_press(Message::OpenProjectDetail(project.id.clone()))
        .padding(0)
        .width(Length::Fill)
        .style(|_theme: &Theme, status| button::Style {
            background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                .then(|| iced::Background::Color(t::bg_card_focused())),
            text_color: t::text_primary(),
            ..Default::default()
        });
    crate::views::new_tab_menu::with_new_tab_menu(row, crate::app::NewTabTarget::Project(project.id.clone()))
}

/// Accent-filled button: the label color comes from `theme::on_accent`, which
/// keeps 4.5:1 on light accents such as Warm Paper's orange.
fn accent_button(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: Some(iced::Background::Color(t::accent_fill(status))),
        text_color: t::on_accent(status),
        border: Border {
            radius: radius::SM.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Health dot color + label, mirroring Rails `project_health_state`.
fn project_health(project: &Project, behind: bool) -> (Color, String) {
    match project.status {
        Some(ProjectStatus::Completed) => (t::priority_low(), "Complete".to_string()),
        Some(ProjectStatus::Cancelled) => (t::text_muted(), "Cancelled".to_string()),
        Some(ProjectStatus::Paused) => (t::priority_high(), "Paused".to_string()),
        Some(ProjectStatus::Started) => {
            if project.progress_percentage >= 100 {
                (t::priority_low(), "Complete".to_string())
            } else if behind {
                (t::danger(), "At risk".to_string())
            } else {
                (t::priority_low(), "On track".to_string())
            }
        }
        Some(ProjectStatus::Backlog) | None => {
            if project
                .due_date
                .as_deref()
                .map(is_past_date)
                .unwrap_or(false)
            {
                (t::danger(), "Overdue".to_string())
            } else {
                (t::text_muted(), "No updates".to_string())
            }
        }
    }
}

/// A small circular avatar showing the lead's initials, or an empty ring.
fn lead_avatar<'a>(lead_id: Option<&str>, members: &'a [Member]) -> Element<'a, Message> {
    let name = lead_id.and_then(|id| members.iter().find(|m| m.id == id).map(|m| m.name.as_str()));
    let (initials, border, txt) = match name {
        Some(n) => (lead_initials(n), t::accent(), t::text_primary()),
        None => (String::new(), t::border(), t::text_muted()),
    };
    container(text(initials).size(AVATAR_INITIALS_SIZE).color(txt))
        .center_x(Length::Fixed(space::S5))
        .center_y(Length::Fixed(space::S5))
        .style(move |_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_card())),
            border: Border {
                color: border,
                width: 1.0,
                radius: radius::FULL.into(),
            },
            ..Default::default()
        })
        .into()
}

/// Status column: "NN%" over a thin progress bar filled to that percentage.
fn progress_status<'a>(pct: i64) -> Element<'a, Message> {
    let pct = pct.clamp(0, 100);
    let filled = pct as u16;
    let empty = (100 - pct) as u16;
    let bar_color = if pct >= 100 {
        t::priority_low()
    } else if pct > 0 {
        t::priority_medium()
    } else {
        t::text_muted()
    };

    let bar = row![]
        .height(Length::Fixed(4.0))
        .push(
            container(text(""))
                .width(Length::FillPortion(filled.max(1)))
                .height(Length::Fixed(4.0))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(iced::Background::Color(bar_color)),
                    border: Border {
                        radius: radius::XS.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        )
        .push(
            container(text(""))
                .width(Length::FillPortion(empty.max(1)))
                .height(Length::Fixed(4.0))
                .style(|_theme: &Theme| container::Style {
                    background: Some(iced::Background::Color(t::bg_card_focused())),
                    border: Border {
                        radius: radius::XS.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );

    column![]
        .spacing(4)
        .push(
            text(format!("{pct}%"))
                .size(type_scale::XS)
                .color(t::text_secondary()),
        )
        .push(bar)
        .into()
}

/// First letter of up to the first two words, uppercased (e.g. "Ryan Vaznis" → "RV").
pub fn lead_initials(name: &str) -> String {
    name.split_whitespace()
        .take(2)
        .filter_map(|w| w.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// "YYYY-MM-DD" → "Jul 6" (or "Jul 6, 2027" if not the current year). Falls back
/// to the raw string when it can't be parsed.
pub fn format_target_date(date: &str) -> String {
    match chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(d) => {
            let now_year = chrono::Utc::now().format("%Y").to_string();
            let base = format!("{} {}", d.format("%b"), d.day());
            if d.format("%Y").to_string() != now_year {
                format!("{}, {}", base, d.format("%Y"))
            } else {
                base
            }
        }
        Err(_) => date.to_string(),
    }
}

/// True when `date` ("YYYY-MM-DD") is strictly before today (UTC).
fn is_past_date(date: &str) -> bool {
    match chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(d) => d < chrono::Utc::now().date_naive(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Columns = Columns { health: true, priority: true, lead: true, trend: true, target: true };

    #[test]
    fn a_wide_table_shows_every_column() {
        assert_eq!(Columns::fitting(2000.0), ALL);
    }

    #[test]
    fn columns_drop_least_important_first() {
        let no_trend = Columns { trend: false, ..ALL };
        // Just short of fitting everything: only Burndown goes.
        let full = 2.0 * space::S4 + NAME_MIN_WIDTH
            + [COL_HEALTH, COL_PRIORITY, COL_LEAD, COL_TREND, COL_TARGET, COL_STATUS]
                .iter()
                .map(|w| w + space::S3)
                .sum::<f32>();
        assert_eq!(Columns::fitting(full), ALL);
        assert_eq!(Columns::fitting(full - 1.0), no_trend);
        assert_eq!(Columns::fitting(full - COL_TREND - space::S3 - 1.0), Columns { lead: false, ..no_trend });
    }

    #[test]
    fn a_tiny_table_keeps_only_name_and_status() {
        assert_eq!(
            Columns::fitting(100.0),
            Columns { health: false, priority: false, lead: false, trend: false, target: false }
        );
    }
}
