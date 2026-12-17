use iced::widget::{button, column, container, row, Space};
use crate::views::{checkbox, text};
use iced::{Alignment, Border, Element, Length, Theme};

use crate::app::Message;
use jait_core::models::{Issue, Label, Lane, Member, Priority, Team};
use crate::theme::{self as t, radius, space, type_scale};
use crate::views::dropdown::dropdown;
use crate::form_focus::{self, MenuId, Stop};
use crate::views::{date_picker, form_page, util};

pub struct IssueFormState {
    pub title: String,
    pub description: crate::undo_editor::UndoableContent,
    pub priority: Priority,
    pub lane_id: String,
    /// The team the issue is saved under (web `issue[team_id]`). On create it
    /// is the team the issue is made in; on edit, a team other than the
    /// issue's own is the one it moves to on save. Lanes, labels and members
    /// on the form are this team's.
    pub team_id: String,
    pub editing_issue_id: Option<String>,
    /// The local id the issue is saved with: minted up front for a create (as
    /// a comment draft's id is), the issue's own id on edit. It owns the
    /// images pasted into the description before the issue row exists.
    pub issue_id: String,
    /// Local UUIDs of labels attached to this issue, toggled via the chip grid.
    pub selected_label_ids: Vec<String>,
    /// Local UUID of the parent issue when creating a sub-issue. Ignored on
    /// edit (the existing issue's parent is preserved as-is).
    pub parent_issue_id: Option<String>,
    /// The issue's project; a new sub-issue inherits its parent's.
    pub project_id: Option<String>,
    /// Local member UUID; `None` = no assignee.
    pub assignee_id: Option<String>,
    /// Edit only: the issue's project on a team this install doesn't sync
    /// (`KEY · Name`), shown while `project_id` is `None`. Picking any
    /// project clears it, and Save then really clears it on the server.
    pub ext_project_label: Option<String>,
    /// Edit only: the assignee who isn't a local member, likewise.
    pub ext_assignee_name: Option<String>,
    /// Points; `None` = no estimate.
    pub estimate: Option<f64>,
    /// `YYYY-MM-DD`, or empty for none. Checked on Save.
    pub due_date: String,
    /// Files picked or dropped on the page. They are queued as Attachments
    /// on Save, once the issue row exists to own them.
    pub files: Vec<std::path::PathBuf>,
    /// "Create more" (new issue only): after a create, open a blank form for
    /// the next one instead of closing the page.
    pub create_more: bool,
    /// Inline validation message shown under the title (client-side on Save, or
    /// a server 422 routed back after a failed background push). `None` = valid.
    pub error: Option<String>,
    /// Open `@`/`#` autocomplete list under the description.
    pub suggest: Option<jait_core::mentions::SuggestState>,
    /// The property chip whose dropdown is open.
    pub open_menu: Option<FormMenu>,
    /// The project menu's level (home projects, other teams, one team's).
    pub project_level: ProjectLevel,
    /// The project menu's search text: filters the level as you type.
    pub project_query: String,
    /// The team menu's search text: filters teams by identifier or name.
    pub team_query: String,
    /// The keyboard's chip and menu cursor (Tab, arrows).
    pub keys: form_focus::Keys,
}

/// The issue form's property chips that open a dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormMenu {
    Team,
    Lane,
    Priority,
    Assignee,
    Project,
    Estimate,
    Labels,
}

impl IssueFormState {
    pub fn new(team_id: String, default_lane_id: String) -> Self {
        Self {
            title: String::new(),
            description: crate::undo_editor::UndoableContent::new(),
            priority: Priority::None,
            lane_id: default_lane_id,
            team_id,
            editing_issue_id: None,
            issue_id: uuid::Uuid::new_v4().to_string(),
            selected_label_ids: Vec::new(),
            parent_issue_id: None,
            project_id: None,
            assignee_id: None,
            ext_project_label: None,
            ext_assignee_name: None,
            estimate: None,
            due_date: String::new(),
            files: Vec::new(),
            create_more: false,
            error: None,
            suggest: None,
            open_menu: None,
            project_level: ProjectLevel::Root,
            project_query: String::new(),
            team_query: String::new(),
            keys: form_focus::Keys::default(),
        }
    }

    /// The blank form "Create more" opens after a create: same team, same
    /// parent (and its project, as web's redirect keeps `parent_issue_id`),
    /// box still ticked.
    pub fn next_after_create(&self, default_lane_id: String) -> Self {
        Self {
            parent_issue_id: self.parent_issue_id.clone(),
            project_id: self.parent_issue_id.as_ref().and(self.project_id.clone()),
            create_more: true,
            ..Self::new(self.team_id.clone(), default_lane_id)
        }
    }

    /// Blank create form for a sub-issue of `parent`: made in the parent's
    /// team, links the parent and inherits its project so the child shows up
    /// alongside it.
    pub fn new_sub_issue(default_lane_id: String, parent: &Issue) -> Self {
        Self {
            parent_issue_id: Some(parent.id.clone()),
            project_id: parent.project_id.clone(),
            ..Self::new(parent.team_id.clone(), default_lane_id)
        }
    }

    /// Whether the form offers the team chip. A new sub-issue stays in its
    /// parent's team (a parent must share the child's team), so it doesn't.
    pub fn team_pickable(&self) -> bool {
        self.editing_issue_id.is_some() || self.parent_issue_id.is_none()
    }

    /// Point the form at `team_id`, whose `lanes` and `members` it now offers.
    /// As the web's switch and Rails' `IssueTeamMover`: the lane keeps its name
    /// when the team has one (else the first lane), the assignee stays when on
    /// that team, and labels (team-scoped) are cleared. The project stays: the
    /// menu offers other teams' projects too. An unresolved project or
    /// assignee shown on edit is dropped, as the move drops it.
    pub fn switch_team(&mut self, team_id: String, old_lanes: &[Lane], lanes: &[Lane], members: &[Member]) {
        if team_id == self.team_id {
            return;
        }
        let old_name = old_lanes
            .iter()
            .find(|l| l.id == self.lane_id)
            .map(|l| l.name.to_lowercase());
        self.lane_id = old_name
            .and_then(|n| lanes.iter().find(|l| l.name.to_lowercase() == n))
            .or_else(|| lanes.first())
            .map(|l| l.id.clone())
            .unwrap_or_default();
        if !self
            .assignee_id
            .as_ref()
            .is_some_and(|a| members.iter().any(|m| &m.id == a))
        {
            self.assignee_id = None;
        }
        self.selected_label_ids.clear();
        self.ext_project_label = None;
        self.ext_assignee_name = None;
        self.team_id = team_id;
    }

    /// Build an edit form pre-filled from an existing issue and its attached
    /// label UUIDs. Shared by the edit shortcut and the 422-reopen path.
    pub fn from_issue(issue: &Issue, label_ids: Vec<String>) -> Self {
        let body = issue.description.clone().unwrap_or_default();
        Self {
            title: issue.title.clone(),
            description: crate::undo_editor::UndoableContent::with_text(&body),
            priority: Priority::from_i32(issue.priority),
            lane_id: issue.lane_id.clone(),
            team_id: issue.team_id.clone(),
            editing_issue_id: Some(issue.id.clone()),
            issue_id: issue.id.clone(),
            selected_label_ids: label_ids,
            parent_issue_id: issue.parent_issue_id.clone(),
            project_id: issue.project_id.clone(),
            assignee_id: issue.assignee_id.clone(),
            ext_project_label: None,
            ext_assignee_name: None,
            estimate: issue.estimate,
            due_date: issue.due_date.clone().unwrap_or_default(),
            files: Vec::new(),
            create_more: false,
            error: None,
            suggest: None,
            open_menu: None,
            project_level: ProjectLevel::Root,
            project_query: String::new(),
            team_query: String::new(),
            keys: form_focus::Keys::default(),
        }
    }

    /// Toggle a label's presence in the selected set.
    pub fn toggle_label(&mut self, label_id: &str) {
        if let Some(pos) = self.selected_label_ids.iter().position(|id| id == label_id) {
            self.selected_label_ids.remove(pos);
        } else {
            self.selected_label_ids.push(label_id.to_string());
        }
    }

    pub fn description_text(&self) -> String {
        self.description.text()
    }

    /// The due date to save: `Ok(None)` when blank, else a real
    /// `YYYY-MM-DD` date or the inline error.
    pub fn parsed_due_date(&self) -> Result<Option<String>, String> {
        let due = self.due_date.trim();
        if due.is_empty() {
            return Ok(None);
        }
        chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d")
            .map(|d| Some(d.format("%Y-%m-%d").to_string()))
            .map_err(|_| "Due date must be a date like 2026-12-31".to_string())
    }

    /// Add picked files, skipping ones already on the form.
    pub fn add_files(&mut self, paths: Vec<std::path::PathBuf>) {
        for p in paths {
            if !self.files.contains(&p) {
                self.files.push(p);
            }
        }
    }
}

/// The web form's estimate choices, in points.
use jait_data::db::issue_edit::ESTIMATES;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EstimateOption(pub Option<f64>);

impl std::fmt::Display for EstimateOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => write!(f, "No estimate"),
            Some(1.0) => write!(f, "1 point"),
            Some(p) => write!(f, "{p} points"),
        }
    }
}

/// "No estimate", the web's points, and an issue's off-list value (say 4 from
/// the API) so editing doesn't lose it.
fn estimate_options(current: Option<f64>) -> Vec<EstimateOption> {
    let mut opts: Vec<EstimateOption> =
        std::iter::once(None).chain(ESTIMATES.iter().copied().map(Some)).map(EstimateOption).collect();
    if let Some(v) = current.filter(|v| !ESTIMATES.contains(v)) {
        opts.push(EstimateOption(Some(v)));
    }
    opts
}

pub use crate::views::project_menu::ProjectLevel;

/// The project menu's rows (`project_menu`), then "+ New Project" on the
/// first level when the team can make one.
fn project_rows(form: &IssueFormState, choices: &Choices<'_>) -> Vec<(String, bool, Message)> {
    use crate::views::project_menu::Row;
    let current = form.project_id.as_deref();
    let mut rows: Vec<(String, bool, Message)> = choices
        .projects
        .rows(&form.project_level, &form.project_query, current)
        .into_iter()
        .map(|row| match row {
            Row::NoProject => ("No project".to_string(), current.is_none(), Message::IssueProjectChanged(None)),
            Row::Project { id, label } => {
                (label, current == Some(id.as_str()), Message::IssueProjectChanged(Some(id)))
            }
            Row::Level { to, label } => (label, false, Message::IssueProjectLevel(to)),
        })
        .collect();
    if choices.can_create_project
        && form.project_level == ProjectLevel::Root
        && form.project_query.trim().is_empty()
    {
        rows.push(("+ New Project".to_string(), false, Message::IssueFormNewProject));
    }
    rows
}

/// The rows of `which`'s dropdown, in order: label, whether it is the
/// current value, and the message picking it sends. The view and the
/// keyboard both read this, so Enter picks the row that is drawn.
pub fn menu_options(
    form: &IssueFormState,
    which: FormMenu,
    lanes: &[Lane],
    labels: &[Label],
    choices: &Choices<'_>,
) -> Vec<(String, bool, Message)> {
    match which {
        FormMenu::Team => choices
            .teams
            .iter()
            .filter(|t| team_matches(t, &form.team_query))
            .map(|t| {
                (
                    format!("{} \u{b7} {}", t.identifier, t.name),
                    t.id == form.team_id,
                    Message::IssueTeamChanged(t.id.clone()),
                )
            })
            .collect(),
        FormMenu::Lane => lanes
            .iter()
            .map(|l| (l.name.clone(), l.id == form.lane_id, Message::IssueLaneChanged(l.id.clone())))
            .collect(),
        FormMenu::Priority => PRIORITIES
            .iter()
            .map(|p| (p.label().to_string(), *p == form.priority, Message::IssuePriorityChanged(*p)))
            .collect(),
        FormMenu::Assignee => std::iter::once((
            "No assignee".to_string(),
            form.assignee_id.is_none(),
            Message::IssueAssigneeChanged(None),
        ))
        .chain(choices.members.iter().map(|m| {
            (
                m.name.clone(),
                form.assignee_id.as_ref() == Some(&m.id),
                Message::IssueAssigneeChanged(Some(m.id.clone())),
            )
        }))
        .collect(),
        FormMenu::Project => project_rows(form, choices),
        FormMenu::Estimate => estimate_options(form.estimate)
            .into_iter()
            .map(|o| (o.to_string(), o.0 == form.estimate, Message::IssueEstimateChanged(o.0)))
            .collect(),
        FormMenu::Labels => labels
            .iter()
            .map(|l| {
                (
                    l.name.clone(),
                    form.selected_label_ids.contains(&l.id),
                    Message::IssueLabelToggled(l.id.clone()),
                )
            })
            .collect(),
    }
}

/// Whether `team` matches the team menu's search: its identifier or name
/// contains the text, case ignored. Blank matches every team.
fn team_matches(team: &Team, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty() || team.identifier.to_lowercase().contains(&q) || team.name.to_lowercase().contains(&q)
}

/// The teams, members and projects the form offers, and whether "New
/// Project" can make one for this issue's team.
pub struct Choices<'a> {
    /// The teams the team chip offers: the form's own, then the others the
    /// issue can be made in or moved to.
    pub teams: Vec<&'a Team>,
    pub members: Vec<&'a Member>,
    pub projects: crate::views::project_menu::Scope,
    pub can_create_project: bool,
}

/// The project menu's search field.
const PROJECT_SEARCH_KEY: &str = "issue-form-project-search";

/// The project menu's search field `Id`: it takes focus when the menu opens.
pub fn project_search_id() -> iced::widget::Id {
    crate::undo_input::id(PROJECT_SEARCH_KEY)
}

/// The team menu's search field.
const TEAM_SEARCH_KEY: &str = "issue-form-team-search";

/// The team menu's search field `Id`: it takes focus when the menu opens.
pub fn team_search_id() -> iced::widget::Id {
    crate::undo_input::id(TEAM_SEARCH_KEY)
}

/// Web order: "No priority" first.
const PRIORITIES: [Priority; 5] = [
    Priority::None,
    Priority::Urgent,
    Priority::High,
    Priority::Medium,
    Priority::Low,
];

// Heroicons, as in the web's `issues/new` and `issues/edit`.
const ICON_LANE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M4 6h16M4 10h16M4 14h16M4 18h16"/></svg>"##;
const ICON_PRIORITY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M3 6h18M3 12h18M3 18h18"/></svg>"##;
const ICON_USER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M16 7a4 4 0 11-8 0 4 4 0 018 0zM12 14a7 7 0 00-7 7h14a7 7 0 00-7-7z"/></svg>"##;
const ICON_PROJECT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M20 7l-8-4-8 4m16 0l-8 4m8-4v10l-8 4m0-10L4 7m8 4v10M4 7v10l8 4"/></svg>"##;
const ICON_ESTIMATE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M13 10V3L4 14h7v7l9-11h-7z"/></svg>"##;
const ICON_TAG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M7 7h.01M7 3h5c.512 0 1.024.195 1.414.586l7 7a2 2 0 010 2.828l-7 7a2 2 0 01-2.828 0l-7-7A1.994 1.994 0 013 12V7a4 4 0 014-4z"/></svg>"##;
const ICON_CHAT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M7 8h10M7 12h4m1 8l-4-4H5a2 2 0 01-2-2V6a2 2 0 012-2h14a2 2 0 012 2v8a2 2 0 01-2 2h-3l-4 4z"/></svg>"##;
const ICON_LOCK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="#000" viewBox="0 0 20 20"><path fill-rule="evenodd" d="M5 9V7a5 5 0 0110 0v2a2 2 0 012 2v5a2 2 0 01-2 2H5a2 2 0 01-2-2v-5a2 2 0 012-2zm8-2v2H7V7a3 3 0 016 0z" clip-rule="evenodd"/></svg>"##;
const ICON_PAPERCLIP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M15.172 7l-6.586 6.586a2 2 0 102.828 2.828l6.414-6.586a4 4 0 00-5.656-5.656l-6.415 6.585a6 6 0 108.486 8.486L20.5 13"/></svg>"##;

/// Web `min-w-[200px]` option menus.
const MENU_WIDTH: f32 = 200.0;
/// The label picker's width.
const LABEL_MENU_WIDTH: f32 = 320.0;
/// The project menu's width: room for `KEY · Name` and the search field.
const PROJECT_MENU_WIDTH: f32 = 280.0;

/// The description's height until it outgrows it.
const DESCRIPTION_MIN_HEIGHT: f32 = 110.0;

const TITLE_PLACEHOLDER: &str = "Issue title";
const DESCRIPTION_KEY: &str = "issue-form-description";

/// The form's Tab order, as on screen: title, description, then the
/// property chips left to right (the due date chip is a text field). The
/// team pill above the title leads when the form offers it.
pub fn tab_order(form: &IssueFormState) -> Vec<Stop> {
    let menu = |m| Stop::Menu(MenuId::Issue(m));
    let team = form.team_pickable().then(|| menu(FormMenu::Team));
    team.into_iter()
    .chain([
        Stop::field(form_page::title_input_key(TITLE_PLACEHOLDER)),
        Stop::field(DESCRIPTION_KEY),
        menu(FormMenu::Lane),
        menu(FormMenu::Priority),
        menu(FormMenu::Assignee),
        menu(FormMenu::Project),
        menu(FormMenu::Estimate),
        Stop::field(date_picker::input_key(date_picker::DateField::IssueDue)),
        menu(FormMenu::Labels),
    ])
    .collect()
}

/// The title field's `Id`: a new issue's form opens with it focused.
pub fn title_input_id() -> iced::widget::Id {
    form_page::title_input_id(TITLE_PLACEHOLDER)
}

/// What the page's context row (above the title) names: the team or issue
/// chip, then "New issue" / "New sub-issue of …" / "Edit issue".
pub struct PageContext {
    /// Team identifier on create, the issue's identifier on edit.
    pub chip: String,
    /// Parent's identifier and title when creating a sub-issue.
    pub parent: Option<(String, String)>,
    /// Edit only, when the team chip names another team: the note under the
    /// chips (web "Moves to X on save (new identifier)").
    pub move_note: Option<String>,
}

/// The full-page issue form (web `issues/new` and `issues/edit`): context
/// row, big title, description, a row of property chips, then the actions.
pub fn page<'a>(
    form: &'a IssueFormState,
    lanes: &'a [Lane],
    labels: &'a [Label],
    choices: Choices<'a>,
    context: PageContext,
    date_picker_state: Option<&date_picker::DatePickerState>,
) -> Element<'a, Message> {
    let keys = form.keys;
    let editing = form.editing_issue_id.is_some();

    let open = form.open_menu;
    // A chip and, while it is the open one, its dropdown. The keyboard's
    // focused chip draws a ring; its open menu highlights the cursor row.
    let chip = |which: FormMenu, face: Element<'a, Message>| {
        let is_open = open == Some(which);
        let width = match which {
            FormMenu::Labels => LABEL_MENU_WIDTH,
            FormMenu::Project | FormMenu::Team => PROJECT_MENU_WIDTH,
            _ => MENU_WIDTH,
        };
        let cursor = is_open.then_some(keys.cursor.row);
        let menu = is_open.then(|| match which {
            FormMenu::Labels => form_page::label_menu(
                labels,
                |l| form.selected_label_ids.contains(&l.id),
                |l| Message::IssueLabelToggled(l.id.clone()),
                cursor,
            ),
            // A typeahead: a search field over the level's rows.
            FormMenu::Project => form_page::search_option_menu(
                crate::undo_input::text_input(
                    PROJECT_SEARCH_KEY,
                    "Search projects...",
                    &form.project_query,
                    Message::IssueProjectQuery,
                )
                // Up/Down and Enter are left to the menu's keyboard.
                .list_keys()
                .size(type_scale::SM)
                .padding([space::S1, space::S2]),
                menu_options(form, which, lanes, labels, &choices),
                cursor,
                "No projects found.",
            ),
            FormMenu::Team => form_page::search_option_menu(
                crate::undo_input::text_input(
                    TEAM_SEARCH_KEY,
                    "Search teams...",
                    &form.team_query,
                    Message::IssueTeamQuery,
                )
                .list_keys()
                .size(type_scale::SM)
                .padding([space::S1, space::S2]),
                menu_options(form, which, lanes, labels, &choices),
                cursor,
                "No teams found.",
            ),
            _ => form_page::option_menu(menu_options(form, which, lanes, labels, &choices), cursor),
        });
        let focused = keys.focused == Some(MenuId::Issue(which));
        Element::from(
            dropdown(
                form_page::chip_button(face, Message::IssueFormMenuToggled(which), is_open, focused),
                menu,
                width,
                Message::IssueFormMenuClosed,
            )
            .align_left()
            .keyboard_escape(),
        )
    };

    let lane_name = lanes
        .iter()
        .find(|l| l.id == form.lane_id)
        .map(|l| l.name.clone())
        .unwrap_or_else(|| "Backlog".to_string());
    let lane = chip(FormMenu::Lane, form_page::chip_face(ICON_LANE, lane_name));
    let priority = chip(FormMenu::Priority, form_page::chip_face(ICON_PRIORITY, form.priority.label()));

    let assignee_name = choices
        .members
        .iter()
        .find(|m| Some(&m.id) == form.assignee_id.as_ref())
        .map(|m| m.name.clone())
        .unwrap_or_else(|| "No assignee".to_string());
    let assignee = chip(FormMenu::Assignee, form_page::chip_face(ICON_USER, assignee_name));

    let project_name = form
        .project_id
        .as_deref()
        .and_then(|id| choices.projects.label(id))
        .map(str::to_string)
        .or_else(|| form.project_id.is_none().then(|| form.ext_project_label.clone()).flatten())
        .unwrap_or_else(|| "No project".to_string());
    let project = chip(FormMenu::Project, form_page::chip_face(ICON_PROJECT, project_name));

    let estimate = chip(
        FormMenu::Estimate,
        form_page::chip_face(ICON_ESTIMATE, EstimateOption(form.estimate).to_string()),
    );

    // Web: a `<label>` chip around a native date field.
    let due_date = date_picker::view(
        date_picker::DateInput {
            field: date_picker::DateField::IssueDue,
            value: &form.due_date,
            placeholder: "yyyy-mm-dd",
            on_change: Message::IssueDueDateChanged,
            on_commit: None,
            look: date_picker::Look::Chip,
        },
        date_picker_state,
        chrono::Local::now().date_naive(),
    );

    let labels_chip = chip(
        FormMenu::Labels,
        form_page::chip_face(ICON_TAG, form_page::labels_summary(labels, &form.selected_label_ids)),
    );

    // The context pill is the team picker (web `issue[team_id]`): the team
    // on create, the issue's identifier on edit. A new sub-issue stays in its
    // parent's team, so its pill is locked.
    let team_pill = if form.team_pickable() {
        chip(FormMenu::Team, form_page::chip_face(ICON_CHAT, context.chip))
    } else {
        context_chip(context.chip, true)
    };
    let context_row = row![]
        .spacing(space::S2)
        .align_y(Alignment::Center)
        .push(team_pill)
        .push(text("\u{203a}").size(type_scale::SM).color(t::text_muted()))
        .push(match (&context.parent, editing) {
            (_, true) => Element::from(text("Edit issue").size(type_scale::SM).color(t::text_secondary())),
            (Some((id, title)), false) => row![]
                .spacing(space::S2)
                .align_y(Alignment::Center)
                .push(text("New sub-issue of").size(type_scale::SM).color(t::text_secondary()))
                .push(parent_chip(id, title))
                .into(),
            (None, false) => text("New issue").size(type_scale::SM).color(t::text_secondary()).into(),
        });
    let context_row = column![].push(context_row).push(context.move_note.map(|note| {
        column![
            Space::new().height(space::S1),
            text(note).size(type_scale::XS).color(t::text_muted()),
        ]
    }));

    // Web order: lane, priority, assignee, project, estimate, due date, labels.
    // Wraps to a second line on a narrow window.
    let properties = row![]
        .spacing(space::S2)
        .align_y(Alignment::Center)
        .push(lane)
        .push(priority)
        .push(assignee)
        .push(project)
        .push(estimate)
        .push(due_date)
        .push(labels_chip)
        .wrap();

    let file_list = (!form.files.is_empty()).then(|| {
        form.files
            .iter()
            .enumerate()
            .fold(column![].spacing(space::S2), |col, (i, path)| col.push(file_row(i, path)))
    });

    let description = crate::undo_editor::view(
        &form.description,
        Message::IssueDescriptionChanged,
        crate::views::issue_detail::paste_image_binding(
            crate::views::issue_detail::editor_binding(None, form.suggest.is_some()),
            Message::PasteImageIntoIssueForm,
        ),
    )
    .id(crate::undo_input::id(DESCRIPTION_KEY))
    .placeholder("Add description (drop files or paste images here)...")
    .padding(0)
    .size(type_scale::SM)
    .style(form_page::borderless_editor)
    // Grows with the text like the web's auto-resize textarea, from a
    // ~5-line floor (iced 0.13's editor has no min height).
    .height(if form.description.line_count() > 5 {
        Length::Shrink
    } else {
        Length::Fixed(DESCRIPTION_MIN_HEIGHT)
    });

    let create_more = (!editing).then(|| {
        checkbox(form.create_more).label("Create more")
            .on_toggle(Message::IssueCreateMoreToggled)
            .size(14)
            .text_size(type_scale::SM)
    });
    let actions = row![]
        .spacing(space::S4)
        .align_y(Alignment::Center)
        .push(create_more)
        // Web: Cancel on the edit page only.
        .push(editing.then(form_page::cancel_button))
        .push(form_page::submit_button(
            if editing { "Update issue" } else { "Create issue" },
            Message::SaveIssue,
        ));

    let content = column![]
        .push(context_row)
        .push(Space::new().height(space::S6))
        .push(form_page::title_input(TITLE_PLACEHOLDER, &form.title, Message::IssueTitleChanged))
        .push(form.error.as_deref().map(|e| {
            column![Space::new().height(space::S2), form_page::error_text(e)]
        }))
        .push(Space::new().height(space::S6))
        .push(description)
        .push(
            form.suggest
                .as_ref()
                .map(crate::views::issue_detail::suggestion_rows),
        )
        .push(Space::new().height(space::S6))
        .push(properties)
        .push(file_list.map(|l| column![Space::new().height(space::S6), l]))
        .push(Space::new().height(space::S8))
        .push(form_page::actions_bar(Some(attach_button()), actions));

    form_page::centered(content, form_page::WIDTH_4XL)
}

/// "Attach files" at the left of the actions bar (web paperclip link).
fn attach_button<'a>() -> Element<'a, Message> {
    button(
        row![]
            .spacing(space::S2)
            .align_y(Alignment::Center)
            .push(form_page::icon(ICON_PAPERCLIP, space::S5, t::text_muted()))
            .push(text("Attach files").size(type_scale::SM)),
    )
        .on_press(Message::PickIssueFormFiles)
        .padding([space::S2, 0.0])
        .style(|_theme: &Theme, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered) {
                t::text_secondary()
            } else {
                t::text_muted()
            },
            ..Default::default()
        })
        .into()
}

/// One staged file: its name and a Remove link.
fn file_row<'a>(index: usize, path: &'a std::path::Path) -> Element<'a, Message> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let remove = button(text("Remove").size(type_scale::XS))
        .on_press(Message::RemoveIssueFormFile(index))
        .padding(0)
        .style(|_theme: &Theme, status| button::Style {
            background: None,
            text_color: if matches!(status, button::Status::Hovered) {
                t::danger()
            } else {
                t::text_muted()
            },
            ..Default::default()
        });
    container(
        row![]
            .spacing(space::S3)
            .align_y(Alignment::Center)
            .push(text(name).size(type_scale::SM).color(t::text_body()).width(Length::Fill))
            .push(remove),
    )
    .padding(util::SIDEBAR_CONTROL_PADDING)
    .width(Length::Fill)
    .style(|_theme: &Theme| container::Style {
        background: Some(iced::Background::Color(t::bg_secondary())),
        border: Border { color: t::border(), width: 1.0, radius: radius::MD.into() },
        ..Default::default()
    })
    .into()
}

/// The read-only team/issue chip (web `px-3 py-1.5 rounded-md bg-foreground
/// border`): chat icon, identifier, and a lock on create (team is fixed).
fn context_chip<'a>(label: String, locked: bool) -> Element<'a, Message> {
    form_page::chip_frame(
        row![]
            .spacing(space::S2)
            .align_y(Alignment::Center)
            .push(form_page::icon(ICON_CHAT, space::S4, t::text_body()))
            .push(text(label).size(type_scale::SM).color(t::text_body()))
            .push(locked.then(|| form_page::icon(ICON_LOCK, space::S3, t::text_body()))),
    )
}

/// The parent issue chip on "New sub-issue of" (web `px-2 py-1`, mono
/// identifier then the title).
fn parent_chip<'a>(id: &str, title: &str) -> Element<'a, Message> {
    container(
        row![]
            .spacing(space::S1_5)
            .align_y(Alignment::Center)
            .push(text(id.to_string()).size(type_scale::XS).color(t::text_muted()))
            .push(text(title.to_string()).size(type_scale::SM).color(t::text_body())),
    )
    .padding([space::S1, space::S2])
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_secondary())),
            border: Border {
                color: t::border(),
                width: 1.0,
                radius: radius::MD.into(),
            },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_order_is_title_description_then_the_chips_in_web_order() {
        let order = tab_order(&IssueFormState::new("h".into(), "l".into()));
        assert_eq!(order[0], Stop::Menu(MenuId::Issue(FormMenu::Team)));
        assert_eq!(order[1], Stop::field("title-Issue title"));
        assert_eq!(order[2], Stop::field(DESCRIPTION_KEY));
        let due = order.iter().position(|s| *s == Stop::field("date-IssueDue")).unwrap();
        let estimate = order.iter().position(|s| *s == Stop::Menu(MenuId::Issue(FormMenu::Estimate))).unwrap();
        assert_eq!(due, estimate + 1);
        assert_eq!(order.last(), Some(&Stop::Menu(MenuId::Issue(FormMenu::Labels))));
    }

    #[test]
    fn a_new_sub_issue_has_no_team_chip() {
        let team = Stop::Menu(MenuId::Issue(FormMenu::Team));
        let mut f = IssueFormState::new("h".into(), "l".into());
        assert_eq!(tab_order(&f)[0], team);
        f.parent_issue_id = Some("p".into());
        assert!(!tab_order(&f).contains(&team));
        f.editing_issue_id = Some("i".into());
        assert!(tab_order(&f).contains(&team), "an edit can still move the issue");
    }

    fn lane(id: &str, name: &str, team: &str) -> Lane {
        Lane {
            id: id.into(),
            name: name.into(),
            color: None,
            position: 0,
            team_id: team.into(),
            remote_id: None,
            category: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn member(id: &str, team: &str) -> Member {
        Member {
            id: id.into(),
            remote_id: None,
            team_id: team.into(),
            name: id.into(),
            email: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn switching_team_keeps_the_lane_by_name_and_members_on_the_new_team() {
        let old = [lane("h-todo", "Todo", "h"), lane("h-doing", "In Progress", "h")];
        let new = [lane("o-back", "Backlog", "o"), lane("o-doing", "in progress", "o")];
        let mut f = IssueFormState::new("h".into(), "h-doing".into());
        f.assignee_id = Some("both".into());
        f.selected_label_ids = vec!["lbl".into()];
        f.project_id = Some("p".into());
        f.ext_assignee_name = Some("ext".into());
        f.switch_team("o".into(), &old, &new, &[member("both", "o")]);
        assert_eq!(f.team_id, "o");
        assert_eq!(f.lane_id, "o-doing");
        assert_eq!(f.assignee_id.as_deref(), Some("both"));
        assert!(f.selected_label_ids.is_empty() && f.ext_assignee_name.is_none());
        assert_eq!(f.project_id.as_deref(), Some("p"));

        // No lane of that name: the first; an assignee not on the team: cleared.
        f.lane_id = "o-back".into();
        f.switch_team("h".into(), &new, &old, &[]);
        assert_eq!((f.lane_id.as_str(), f.assignee_id.as_deref()), ("h-todo", None));
    }

    #[test]
    fn the_team_menu_searches_identifier_and_name() {
        let (_, ts) = crate::views::project_menu::tests::fixture();
        let mut c = choices(&[], &ts, false);
        c.teams = ts.iter().collect();
        let mut f = IssueFormState::new(ts[0].id.clone(), "l".into());
        let all = menu_options(&f, FormMenu::Team, &[], &[], &c);
        assert_eq!(all.len(), ts.len());
        assert!(all[0].1, "the form's team is current");
        let probe = &ts[ts.len() - 1];
        f.team_query = probe.identifier.to_lowercase();
        let found = menu_options(&f, FormMenu::Team, &[], &[], &c);
        assert!(found.iter().any(|(_, _, m)| matches!(m, Message::IssueTeamChanged(id) if *id == probe.id)));
        f.team_query = "no such team".into();
        assert!(menu_options(&f, FormMenu::Team, &[], &[], &c).is_empty());
    }

    #[test]
    fn single_choice_menus_mark_the_current_value() {
        let f = IssueFormState::new("h".into(), "l".into());
        let choices = choices(&[], &[], true);
        let current = |which| {
            menu_options(&f, which, &[], &[], &choices).iter().position(|(_, c, _)| *c)
        };
        assert_eq!(current(FormMenu::Priority), Some(0));
        assert_eq!(current(FormMenu::Assignee), Some(0));
        assert_eq!(current(FormMenu::Project), Some(0));
        assert_eq!(current(FormMenu::Estimate), Some(0));
        // "+ New Project" is offered last when the team can make one.
        let rows = menu_options(&f, FormMenu::Project, &[], &[], &choices);
        assert!(matches!(rows.last(), Some((_, false, Message::IssueFormNewProject))));
    }

    fn choices(ps: &[jait_core::models::Project], ts: &[jait_core::models::Team], create: bool) -> Choices<'static> {
        Choices { teams: vec![], members: vec![], projects: crate::views::project_menu::Scope::new(ps, ts, "h", None), can_create_project: create }
    }

    fn labels(rows: &[(String, bool, Message)]) -> Vec<&str> {
        rows.iter().map(|(l, _, _)| l.as_str()).collect()
    }

    #[test]
    fn the_project_menu_drills_into_other_teams_and_offers_new_project_only_on_top() {
        let (ps, ts) = crate::views::project_menu::tests::fixture();
        let choices = choices(&ps, &ts, true);
        let mut f = IssueFormState::new("h".into(), "l".into());
        let rows = menu_options(&f, FormMenu::Project, &[], &[], &choices);
        assert_eq!(labels(&rows), ["No project", "alpha", "beta", "Other teams \u{203a}", "+ New Project"]);
        assert!(rows[0].1, "No project is current");
        assert!(matches!(&rows[3].2, Message::IssueProjectLevel(ProjectLevel::Teams)));
        f.project_level = ProjectLevel::Team("z".into());
        let rows = menu_options(&f, FormMenu::Project, &[], &[], &choices);
        assert_eq!(labels(&rows), ["\u{2039} Back", "ZED \u{b7} zeta"]);
        assert!(matches!(&rows[1].2, Message::IssueProjectChanged(Some(id)) if id == "zeta"));
        // A search shows only matches, without "+ New Project".
        f.project_level = ProjectLevel::Root;
        f.project_query = "a".into();
        assert_eq!(labels(&menu_options(&f, FormMenu::Project, &[], &[], &choices)), ["alpha", "beta", "OPS \u{b7} ops-board", "ZED \u{b7} zeta"]);
    }

    #[test]
    fn estimate_labels_match_the_web() {
        let labels: Vec<String> = estimate_options(None).iter().map(|o| o.to_string()).collect();
        assert_eq!(
            labels,
            ["No estimate", "1 point", "2 points", "3 points", "5 points", "8 points", "13 points"]
        );
    }

    #[test]
    fn an_off_list_estimate_stays_pickable() {
        let opts = estimate_options(Some(4.0));
        assert_eq!(opts.last(), Some(&EstimateOption(Some(4.0))));
        assert_eq!(estimate_options(Some(5.0)).len(), 7);
    }

    #[test]
    fn due_date_blank_is_none_and_garbage_is_an_error() {
        let mut f = IssueFormState::new("h".into(), "l".into());
        assert_eq!(f.parsed_due_date(), Ok(None));
        f.due_date = " 2026-12-31 ".into();
        assert_eq!(f.parsed_due_date(), Ok(Some("2026-12-31".into())));
        f.due_date = "2026-02-30".into();
        assert!(f.parsed_due_date().is_err());
        f.due_date = "next week".into();
        assert!(f.parsed_due_date().is_err());
    }

    #[test]
    fn create_more_keeps_the_parent_and_its_project_but_clears_the_rest() {
        let mut f = IssueFormState::new("h".into(), "l".into());
        f.title = "one".into();
        f.assignee_id = Some("m".into());
        f.estimate = Some(3.0);
        f.files.push("a.txt".into());
        f.create_more = true;
        f.project_id = Some("p".into());
        let next = f.next_after_create("l0".into());
        assert!(next.title.is_empty() && next.assignee_id.is_none() && next.estimate.is_none());
        assert!(next.files.is_empty() && next.create_more);
        assert_eq!((next.lane_id.as_str(), next.project_id), ("l0", None));

        f.parent_issue_id = Some("parent".into());
        let sub = f.next_after_create("l0".into());
        assert_eq!(sub.parent_issue_id.as_deref(), Some("parent"));
        assert_eq!(sub.project_id.as_deref(), Some("p"));
    }

    #[test]
    fn adding_the_same_file_twice_keeps_one() {
        let mut f = IssueFormState::new("h".into(), "l".into());
        f.add_files(vec!["a.txt".into(), "b.txt".into()]);
        f.add_files(vec!["a.txt".into()]);
        assert_eq!(f.files.len(), 2);
    }
}
