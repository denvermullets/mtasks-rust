//! The Session archive Tab's body: totals, chart, breakdowns and the session
//! list over the local `claude_*` tables.
//!
//! The queries run off the UI thread (`Task::perform` + `spawn_blocking`) and
//! only when an input changes (opening the Tab, range, filters, period,
//! search); never per frame. A generation counter drops results of a query
//! that a newer one has superseded.

mod breakdown;
mod calendar;
mod chart;
mod detail;
mod list;
pub mod fmt;
mod ui;

use chrono::Utc;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Task};

use crate::app::Message;
use crate::claude::kept::{self, Kept};
use crate::db::claude_archive_queries::{self as q, ArchiveQuery, BreakdownBy, BreakdownRow, Period, Range, Series, SessionDetail, SessionRow, Split, Totals};
use crate::claude::held::{Key, Transcripts};
use crate::theme as t;
use crate::views::claude_panel::transcript;
use crate::views::text;

/// What the chart's y-axis (and the calendar, breakdowns) measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Metric {
    #[default]
    Tokens,
    /// Estimated dollars; tokens with no price are left out, never $0.
    Cost,
}

impl Metric {
    pub fn value(self, u: &q::Usage) -> f64 {
        match self {
            Metric::Tokens => u.total_tokens() as f64,
            Metric::Cost => u.usd(),
        }
    }

    pub fn format(self, v: f64) -> String {
        match self {
            Metric::Tokens => fmt::tokens(v as u64),
            Metric::Cost => fmt::cost(v),
        }
    }
}

/// Chart (stacked bars) or Calendar (heatmap of days).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Chart,
    Calendar,
}

/// Which filter menu is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMenu {
    Folder,
    Model,
}

/// Everything the page shows for one [`ArchiveQuery`].
#[derive(Debug, Clone)]
pub struct Overview {
    pub totals: Totals,
    pub series: Series,
    /// One bucket per day; only loaded while the Calendar is showing.
    pub daily: Option<Series>,
    /// Folders and models with tokens in the range, for the filter menus.
    pub folders: Vec<String>,
    pub models: Vec<String>,
    pub by_model: Vec<BreakdownRow>,
    pub by_folder: Vec<BreakdownRow>,
    /// Sessions in the window, newest first, narrowed by `search`.
    pub list: Vec<SessionRow>,
    /// The search text `list` was queried with.
    pub search: Option<String>,
}

#[derive(Debug, Clone)]
struct DetailState {
    session_id: String,
    data: Option<SessionDetail>,
    error: Option<String>,
    /// The query has answered (`data` stays `None` when the archive has no
    /// such session yet, e.g. a live one not flushed).
    loaded: bool,
    /// Whether Claude Code still keeps the transcript file; `None` until the
    /// off-thread check answers.
    kept: Option<Kept>,
    /// The session's Transcript replaces the detail.
    transcript: bool,
}

/// How long the search box must be quiet before the list is queried.
const SEARCH_QUIET: std::time::Duration = std::time::Duration::from_millis(250);

fn scroll_id() -> iced::widget::Id {
    iced::widget::Id::new("session-archive")
}

/// What the Session archive Tab keeps while it is open.
#[derive(Debug, Clone, Default)]
pub struct SessionArchiveState {
    range: Range,
    metric: Metric,
    split: Split,
    mode: Mode,
    folder: Option<String>,
    model: Option<String>,
    menu: Option<FilterMenu>,
    /// The picked bar / day / week; narrows everything but the chart itself.
    period: Option<Period>,
    /// The session whose detail replaces the page, with its data once loaded.
    detail: Option<DetailState>,
    /// The page's scroll offset while the list shows, to restore on "back".
    scroll_y: f32,
    /// The page's live offset, written by the view on each scroll event
    /// without a message; read when a session opens.
    scroll_track: crate::claude::held::ScrollTrack,
    search: String,
    /// How many list rows are drawn; "Show more" raises it.
    shown: usize,
    /// Bumped per list-only query (search typing).
    list_generation: u64,
    overview: Option<Overview>,
    error: Option<String>,
    /// Bumped per request; a result for an older one is ignored.
    generation: u64,
    /// Claude's home folder, injected by the app (`ClaudePaths`).
    claude_home: std::path::PathBuf,
}

#[derive(Debug, Clone)]
pub enum ArchiveMsg {
    /// A query finished: (generation it was started with, result).
    Loaded(u64, Result<Box<Overview>, String>),
    SetRange(Range),
    SetMetric(Metric),
    SetSplit(Split),
    SetMode(Mode),
    /// Open this filter menu, or close the open one with `None`.
    Menu(Option<FilterMenu>),
    /// Pick a bar, day or week; picking the picked one clears it.
    PickPeriod(Period),
    ClearPeriod,
    /// Open a session's detail in place.
    OpenSession(String),
    CloseDetail,
    DetailLoaded(String, Result<Option<Box<SessionDetail>>, String>),
    /// Whether the transcript file is still kept, for a session's detail.
    KeptChecked(String, Kept),
    /// Show the session's Transcript in place of its detail.
    OpenTranscript,
    CloseTranscript,
    Search(String),
    /// The search box has been quiet for `SEARCH_QUIET`: run the query
    /// (generation it was typed under).
    SearchDue(u64),
    ShowMore,
    ListLoaded(u64, Result<Vec<SessionRow>, String>),
    SetFolder(Option<String>),
    SetModel(Option<String>),
}

/// Run every overview query for `query` (blocking; call off the UI thread).
pub fn load_overview(conn: &rusqlite::Connection, query: &ArchiveQuery, with_daily: bool) -> rusqlite::Result<Overview> {
    let daily = if with_daily { Some(q::daily_series(conn, query)?) } else { None };
    let (folders, models) = q::filter_options(conn, query)?;
    Ok(Overview {
        totals: q::totals(conn, query)?,
        series: q::series(conn, query)?,
        daily,
        folders,
        models,
        by_model: q::breakdown(conn, query, BreakdownBy::Model)?,
        by_folder: q::breakdown(conn, query, BreakdownBy::Folder)?,
        list: q::session_list(conn, query)?,
        search: query.search.clone(),
    })
}

impl SessionArchiveState {
    pub fn with_claude_home(claude_home: std::path::PathBuf) -> Self {
        SessionArchiveState { claude_home, ..Self::default() }
    }

    /// The query for the current inputs.
    pub fn query(&self) -> ArchiveQuery {
        let offset = chrono::Local::now().offset().local_minus_utc();
        let mut query = ArchiveQuery::new(Utc::now(), offset);
        query.range = self.range;
        query.split = self.split;
        query.period = self.period;
        query.folder = self.folder.clone();
        query.model = self.model.clone();
        query.search = Some(self.search.trim().to_string()).filter(|s| !s.is_empty());
        query
    }

    /// Whether a quiet-period timer for `generation` is the latest one.
    fn search_pending_for(&self, generation: u64) -> bool {
        generation == self.list_generation
    }

    /// Start a (re)load for the current inputs, off the UI thread.
    pub fn reload(&mut self) -> Task<Message> {
        self.generation += 1;
        self.list_generation += 1;
        if self.shown == 0 {
            self.shown = list::PAGE;
        }
        let generation = self.generation;
        let query = self.query();
        let with_daily = self.mode == Mode::Calendar;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let conn = crate::db::connection::open().map_err(|e| e.to_string())?;
                    load_overview(&conn, &query, with_daily).map(Box::new).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())?
            },
            move |r| Message::Archive(ArchiveMsg::Loaded(generation, r)),
        )
    }

    /// Show `session_id`'s detail in place of the page, loading it off the
    /// UI thread. The entry point for "open this session" (the list rows, and
    /// `Message::OpenSessionInArchive` from elsewhere in the app).
    pub fn open_session(&mut self, session_id: String) -> Task<Message> {
        if self.detail.is_none() {
            self.scroll_y = self.scroll_track.get();
        }
        self.detail = Some(DetailState { session_id: session_id.clone(), data: None, error: None, loaded: false, kept: None, transcript: false });
        let id = session_id.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let conn = crate::db::connection::open().map_err(|e| e.to_string())?;
                    q::session_detail(&conn, &session_id).map(|d| d.map(Box::new)).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())?
            },
            move |r| Message::Archive(ArchiveMsg::DetailLoaded(id.clone(), r)),
        )
    }

    /// Looks for the transcript file off the UI thread: one `stat`/directory
    /// scan per opened detail, never per frame.
    fn check_kept(&self, session_id: String, cwd: Option<String>) -> Task<Message> {
        let home = self.claude_home.clone();
        Task::perform(
            async move {
                let id = session_id.clone();
                let found = tokio::task::spawn_blocking(move || {
                    kept::check(&home, cwd.as_deref(), &id, chrono::Utc::now().timestamp_millis())
                })
                .await
                .unwrap_or(Kept::Gone);
                (session_id, found)
            },
            |(id, found)| Message::Archive(ArchiveMsg::KeptChecked(id, found)),
        )
    }

    /// The session whose Transcript the Tab is showing, if any: the app holds
    /// its rows and tells the watcher to read it.
    pub fn transcript_open(&self) -> Option<&str> {
        self.detail.as_ref().filter(|d| d.transcript).map(|d| d.session_id.as_str())
    }

    pub fn update(&mut self, msg: ArchiveMsg) -> Task<Message> {
        match msg {
            ArchiveMsg::Loaded(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                match result {
                    Ok(mut o) => {
                        // A search typed after this query started has its own
                        // list query in flight; keep the list it will replace.
                        let want = self.query().search;
                        if o.search != want {
                            if let Some(old) = self.overview.take() {
                                o.list = old.list;
                                o.search = old.search;
                            }
                        }
                        self.overview = Some(*o);
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
                Task::none()
            }
            ArchiveMsg::SetRange(r) if r != self.range => {
                self.range = r;
                self.reload()
            }
            ArchiveMsg::SetRange(_) => Task::none(),
            ArchiveMsg::SetSplit(sp) if sp != self.split => {
                self.split = sp;
                self.reload()
            }
            ArchiveMsg::SetSplit(_) => Task::none(),
            ArchiveMsg::SetMode(m) if m != self.mode => {
                self.mode = m;
                // The calendar needs the daily series; the chart already has its own.
                if m == Mode::Calendar {
                    self.reload()
                } else {
                    Task::none()
                }
            }
            ArchiveMsg::SetMode(_) => Task::none(),
            ArchiveMsg::PickPeriod(p) => {
                self.period = if self.period == Some(p) { None } else { Some(p) };
                self.shown = list::PAGE;
                self.reload()
            }
            ArchiveMsg::ClearPeriod => {
                self.period = None;
                self.shown = list::PAGE;
                self.reload()
            }
            ArchiveMsg::OpenSession(id) => self.open_session(id),
            ArchiveMsg::CloseDetail => {
                self.detail = None;
                iced::widget::operation::scroll_to(scroll_id(), iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: self.scroll_y })
            }
            ArchiveMsg::DetailLoaded(id, result) => {
                let mut cwd_to_check = None;
                if let Some(d) = self.detail.as_mut().filter(|d| d.session_id == id) {
                    d.loaded = true;
                    match result {
                        Ok(data) => d.data = data.map(|b| *b),
                        Err(e) => d.error = Some(e),
                    }
                    if let Some(data) = &d.data {
                        cwd_to_check = Some(data.session.cwd.clone());
                    }
                }
                match cwd_to_check {
                    Some(cwd) => self.check_kept(id, cwd),
                    None => Task::none(),
                }
            }
            ArchiveMsg::KeptChecked(id, kept) => {
                if let Some(d) = self.detail.as_mut().filter(|d| d.session_id == id) {
                    d.kept = Some(kept);
                }
                Task::none()
            }
            ArchiveMsg::OpenTranscript => {
                if let Some(d) = self.detail.as_mut().filter(|d| matches!(d.kept, Some(Kept::Until { .. }))) {
                    d.transcript = true;
                }
                Task::none()
            }
            ArchiveMsg::CloseTranscript => {
                if let Some(d) = self.detail.as_mut() {
                    d.transcript = false;
                }
                Task::none()
            }
            ArchiveMsg::Search(text) => {
                self.search = text;
                self.shown = list::PAGE;
                self.list_generation += 1;
                // One query per burst of keystrokes: wait until typing pauses.
                let generation = self.list_generation;
                Task::perform(async { tokio::time::sleep(SEARCH_QUIET).await }, move |()| {
                    Message::Archive(ArchiveMsg::SearchDue(generation))
                })
            }
            ArchiveMsg::SearchDue(generation) => {
                if !self.search_pending_for(generation) {
                    return Task::none();
                }
                let query = self.query();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let conn = crate::db::connection::open().map_err(|e| e.to_string())?;
                            q::session_list(&conn, &query).map_err(|e| e.to_string())
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    move |r| Message::Archive(ArchiveMsg::ListLoaded(generation, r)),
                )
            }
            ArchiveMsg::ListLoaded(generation, result) => {
                if generation == self.list_generation {
                    let want = self.query().search;
                    match (result, self.overview.as_mut()) {
                        (Ok(rows), Some(o)) => {
                            o.list = rows;
                            o.search = want;
                        }
                        (Err(e), _) => self.error = Some(e),
                        _ => {}
                    }
                }
                Task::none()
            }
            ArchiveMsg::ShowMore => {
                self.shown += list::PAGE;
                Task::none()
            }
            ArchiveMsg::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                Task::none()
            }
            ArchiveMsg::SetFolder(f) => {
                self.menu = None;
                self.folder = f;
                self.reload()
            }
            ArchiveMsg::SetModel(m) => {
                self.menu = None;
                self.model = m;
                self.reload()
            }
            // Both figures are already loaded; only the drawing changes.
            ArchiveMsg::SetMetric(m) => {
                self.metric = m;
                Task::none()
            }
        }
    }
}

/// The "Costs are estimates" caveat shown beside every cost figure.
pub const COST_CAVEAT: &str = "Costs are estimates at API rates";

/// The totals block: sessions, Subagents, tokens, estimated cost, the caveat,
/// and a note for tokens that could not be priced.
fn totals_view<'a>(tot: &Totals) -> Element<'a, Message> {
    let u = &tot.usage;
    let stat = |label: &'static str, value: String| {
        column![text(label).size(10).color(t::text_faint()), text(value).size(17).font(crate::fonts::code()).color(t::text_strong())].spacing(2)
    };
    let mut out = column![
        row![
            stat("SESSIONS", tot.sessions.to_string()),
            stat("SUBAGENTS", tot.subagents.to_string()),
            stat("TOKENS", fmt::tokens(u.total_tokens())),
            stat("ESTIMATED COST", fmt::cost(u.usd())),
        ]
        .spacing(28),
        text(COST_CAVEAT).size(10).color(t::text_faint()),
    ]
    .spacing(4);
    if u.has_unpriced() {
        let models: Vec<String> = u.unpriced_models.iter().map(|m| fmt::model(m)).collect();
        out = out.push(
            text(format!("{} tokens have no known price ({}) and are left out of the cost", fmt::tokens(u.unpriced_tokens), models.join(", ")))
                .size(10)
                .color(t::text_muted()),
        );
    }
    out.into()
}

fn range_chips<'a>(current: Range) -> Element<'a, Message> {
    let mut r = row![].spacing(2);
    for (range, label) in [(Range::Days7, "7d"), (Range::Days30, "30d"), (Range::Days90, "90d"), (Range::All, "All")] {
        r = r.push(ui::chip(label, current == range, Message::Archive(ArchiveMsg::SetRange(range))));
    }
    r.into()
}

/// A filter chip that opens a menu of `options` ("All" clears it).
fn filter_menu<'a>(
    kind: FilterMenu,
    all_label: &'static str,
    current: Option<&'a String>,
    options: &'a [String],
    show: fn(&str) -> String,
    pick: fn(Option<String>) -> ArchiveMsg,
    open: bool,
) -> Element<'a, Message> {
    let label = current.map_or(all_label.to_string(), |c| show(c));
    let anchor = ui::chip(format!("{label} \u{25BE}"), current.is_some(), Message::Archive(ArchiveMsg::Menu(Some(kind))));
    let menu = open.then(|| {
        let mut items = column![ui::chip(all_label, current.is_none(), Message::Archive(pick(None)))].spacing(1);
        for o in options {
            items = items.push(ui::chip(show(o), current == Some(o), Message::Archive(pick(Some(o.clone())))));
        }
        let list = crate::views::scrollbar::scrollable(container(items).padding(4)).height(Length::Shrink);
        container(container(list).max_height(260).width(220))
            .style(|_t: &iced::Theme| container::Style {
                background: Some(iced::Background::Color(t::bg_secondary())),
                border: iced::Border { color: t::border(), width: 1.0, radius: 6.0.into() },
                ..Default::default()
            })
            .into()
    });
    crate::views::dropdown::dropdown(anchor, menu, 220.0, Message::Archive(ArchiveMsg::Menu(None))).align_left().into()
}

fn filters_view<'a>(state: &'a SessionArchiveState, o: &'a Overview) -> Element<'a, Message> {
    row![
        filter_menu(FilterMenu::Folder, "All folders", state.folder.as_ref(), &o.folders, fmt::folder, ArchiveMsg::SetFolder, state.menu == Some(FilterMenu::Folder)),
        filter_menu(FilterMenu::Model, "All models", state.model.as_ref(), &o.models, fmt::model, ArchiveMsg::SetModel, state.menu == Some(FilterMenu::Model)),
    ]
    .spacing(6)
    .into()
}

fn sessions_view<'a>(state: &'a SessionArchiveState, o: &'a Overview) -> Element<'a, Message> {
    column![ui::section_label("Sessions"), list::search_box(&state.search), list::view(&o.list, state.shown.max(list::PAGE))].spacing(6).into()
}

/// The picked period as a chip with × to clear it.
fn period_label(p: Period) -> String {
    match p {
        Period::Day(d) => d.format("%a %b %-d").to_string(),
        Period::Week(d) => format!("Week of {}", q::monday_of(d).format("%b %-d")),
    }
}

fn period_chip<'a>(period: Option<Period>) -> Element<'a, Message> {
    let Some(p) = period else {
        return column![].into();
    };
    row![
        text("Showing").size(11).color(t::text_faint()),
        ui::chip(format!("{}  \u{00D7}", period_label(p)), true, Message::Archive(ArchiveMsg::ClearPeriod)),
        text("in totals, breakdowns and the list").size(11).color(t::text_faint()),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

fn split_chips<'a>(current: Split) -> Element<'a, Message> {
    let mut r = row![text("by").size(11).color(t::text_faint())].spacing(2).align_y(Alignment::Center);
    for (sp, label) in [(Split::SessionVsSubagent, "Session vs Subagent"), (Split::Model, "Model"), (Split::Folder, "Folder")] {
        r = r.push(ui::chip(label, current == sp, Message::Archive(ArchiveMsg::SetSplit(sp))));
    }
    r.into()
}

fn metric_chips<'a>(current: Metric) -> Element<'a, Message> {
    row![
        ui::chip("Tokens", current == Metric::Tokens, Message::Archive(ArchiveMsg::SetMetric(Metric::Tokens))),
        ui::chip("Cost", current == Metric::Cost, Message::Archive(ArchiveMsg::SetMetric(Metric::Cost))),
    ]
    .spacing(2)
    .into()
}

fn chart_card<'a>(o: &'a Overview, metric: Metric, split: Split, mode: Mode, period: Option<Period>) -> Element<'a, Message> {
    let mode_chips = row![
        ui::chip("Chart", mode == Mode::Chart, Message::Archive(ArchiveMsg::SetMode(Mode::Chart))),
        ui::chip("Calendar", mode == Mode::Calendar, Message::Archive(ArchiveMsg::SetMode(Mode::Calendar))),
    ]
    .spacing(2);
    let body: Element<'a, Message> = match (mode, &o.daily) {
        (Mode::Calendar, Some(daily)) => calendar::view(daily, metric, period),
        (Mode::Calendar, None) => text("Loading\u{2026}").size(12).color(t::text_muted()).into(),
        (Mode::Chart, _) => column![chart::legend(&o.series.keys, split), chart::view(&o.series, metric, period)].spacing(8).into(),
    };
    let mut controls = row![mode_chips].spacing(12).align_y(Alignment::Center);
    if mode == Mode::Chart {
        controls = controls.push(split_chips(split));
    }
    let mut col = column![
        row![controls, iced::widget::Space::new().width(Length::Fill), metric_chips(metric)].align_y(Alignment::Center),
        body
    ]
    .spacing(8);
    let unpriced: u64 = o.series.buckets.iter().map(|b| b.total.unpriced_tokens).sum();
    if metric == Metric::Cost && unpriced > 0 {
        col = col.push(
            text(format!("{} tokens have no known price and are not in the cost bars. {COST_CAVEAT}", fmt::tokens(unpriced)))
                .size(10)
                .color(t::text_muted()),
        );
    }
    col.into()
}

/// The Session archive page.
pub fn view<'a>(state: &'a SessionArchiveState, transcripts: &Transcripts) -> Element<'a, Message> {
    if let Some(d) = &state.detail {
        if d.transcript {
            return transcript_view(d, transcripts);
        }
        let page = detail::view(&d.session_id, d.data.as_ref(), d.error.as_deref(), d.loaded, d.kept);
        return page_scroll(page, None);
    }
    let body: Element<'a, Message> = match (&state.overview, &state.error) {
        (_, Some(e)) => text(format!("Couldn't read the archive: {e}")).size(12).color(t::text_muted()).into(),
        (None, _) => text("Loading\u{2026}").size(12).color(t::text_muted()).into(),
        (Some(o), _) => column![filters_view(state, o), period_chip(state.period), totals_view(&o.totals), chart_card(o, state.metric, state.split, state.mode, state.period), breakdown::view(&o.by_model, &o.by_folder, state.metric), sessions_view(state, o)].spacing(14).into(),
    };
    let content = column![row![text("Session archive").size(18).color(t::text_strong()), iced::widget::Space::new().width(Length::Fill), range_chips(state.range)].align_y(Alignment::Center), body].spacing(12);
    page_scroll(content.into(), Some(state.scroll_track.clone()))
}

/// A session's Transcript in place of its detail, under a Back button. The
/// Transcript has its own scroll area, so this is not inside the page's.
fn transcript_view<'a>(d: &'a DetailState, transcripts: &Transcripts) -> Element<'a, Message> {
    let back = iced::widget::button(text("\u{2190} Back to session").size(12).color(t::text_secondary()))
        .padding([2, 6])
        .on_press(Message::Archive(ArchiveMsg::CloseTranscript))
        .style(ui::plain);
    let title = d.data.as_ref().map(|x| x.session.title.clone().or_else(|| x.session.first_prompt.as_ref().map(|p| p.lines().next().unwrap_or("").to_string())).unwrap_or_default());
    let rows = transcripts.rows(&Key::main(&d.session_id));
    let ui_state = transcripts.ui_of(&d.session_id);
    let body: Element<'a, Message> = match rows.get() {
        Some(r) if !r.is_empty() => transcript::transcript(&d.session_id, r, ui_state.current()),
        _ => text("No messages yet").size(12).color(t::text_muted()).into(),
    };
    let mut head = row![back].spacing(12).align_y(Alignment::Center);
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        head = head.push(text(title).size(13).color(t::text_strong()));
    }
    container(column![head, body].spacing(10).height(Length::Fill)).padding(16).width(Length::Fill).height(Length::Fill).into()
}

/// The page's single scrollable. `track` reports the offset so "back" from a
/// detail can restore it.
fn page_scroll<'a>(content: Element<'a, Message>, track: Option<crate::claude::held::ScrollTrack>) -> Element<'a, Message> {
    let page: Element<'a, Option<Message>> = Element::from(container(content).padding(16)).map(Some);
    let mut sc = crate::views::scrollbar::scrollable(page).id(scroll_id()).height(Length::Fill);
    if let Some(track) = track {
        // Never a message: the offset is read when a session opens.
        sc = sc.on_scroll(move |v| {
            track.set(v.absolute_offset().y);
            None
        });
    }
    let sc: Element<'a, Message> = crate::views::publish_some::publish_some(sc).into();
    container(sc).width(Length::Fill).height(Length::Fill).align_x(Alignment::Start).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::claude_archive::{write_batch, TokenBucket};
    use rusqlite::Connection;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&c).unwrap();
        c
    }

    #[test]
    fn a_stale_generation_is_ignored() {
        let mut s = SessionArchiveState::default();
        s.generation = 2;
        let _ = s.update(ArchiveMsg::Loaded(1, Ok(Box::new(Overview { totals: Totals::default(), series: Series { weekly: false, keys: vec![], buckets: vec![] }, daily: None, folders: vec![], models: vec![], by_model: vec![], by_folder: vec![], list: vec![], search: None }))));
        assert!(s.overview.is_none());
        let _ = s.update(ArchiveMsg::Loaded(2, Ok(Box::new(Overview { totals: Totals::default(), series: Series { weekly: false, keys: vec![], buckets: vec![] }, daily: None, folders: vec![], models: vec![], by_model: vec![], by_folder: vec![], list: vec![], search: None }))));
        assert!(s.overview.is_some());
    }

    #[test]
    fn the_metric_switch_needs_no_reload() {
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::SetMetric(Metric::Cost));
        assert_eq!((s.metric, s.generation), (Metric::Cost, 0));
        let mut u = q::Usage::default();
        u.input = 5;
        assert_eq!(Metric::Tokens.value(&u), 5.0);
        assert_eq!(Metric::Cost.value(&u), 0.0);
    }

    #[test]
    fn the_split_switch_reloads_with_the_split() {
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::SetSplit(Split::Model));
        assert_eq!((s.query().split, s.generation), (Split::Model, 1));
    }

    #[test]
    fn the_calendar_toggle_reloads_for_daily_data_only_when_entering() {
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::SetMode(Mode::Calendar));
        assert_eq!((s.mode, s.generation), (Mode::Calendar, 1));
        let _ = s.update(ArchiveMsg::SetMode(Mode::Chart));
        assert_eq!((s.mode, s.generation), (Mode::Chart, 1));
    }

    #[test]
    fn filters_reload_with_the_filter_and_clear_back() {
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::Menu(Some(FilterMenu::Folder)));
        assert_eq!(s.menu, Some(FilterMenu::Folder));
        let _ = s.update(ArchiveMsg::SetFolder(Some("/a".into())));
        let _ = s.update(ArchiveMsg::SetModel(Some("m".into())));
        let query = s.query();
        assert_eq!((query.folder.as_deref(), query.model.as_deref(), s.menu), (Some("/a"), Some("m"), None));
        let _ = s.update(ArchiveMsg::SetFolder(None));
        let _ = s.update(ArchiveMsg::SetModel(None));
        let query = s.query();
        assert_eq!((query.folder, query.model, s.generation), (None, None, 4));
    }

    #[test]
    fn typing_a_search_only_queries_the_list_and_ignores_stale_results() {
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::Loaded(0, Ok(Box::new(Overview { totals: Totals::default(), series: Series { weekly: false, keys: vec![], buckets: vec![] }, daily: None, folders: vec![], models: vec![], by_model: vec![], by_folder: vec![], list: vec![], search: None }))));
        let _ = s.update(ArchiveMsg::Search("a".into()));
        let _ = s.update(ArchiveMsg::Search("ab".into()));
        assert_eq!((s.generation, s.list_generation, s.query().search.as_deref()), (0, 2, Some("ab")));
        // Only the last keystroke's quiet period runs the query.
        let _ = s.update(ArchiveMsg::SearchDue(1));
        assert!(s.search_pending_for(2) && !s.search_pending_for(1));
        let row = SessionRow { session_id: "x".into(), title: None, first_prompt: None, folder: String::new(), started_at: None, duration_secs: None, main_model: None, subagent_count: 0, usage: q::Usage::default() };
        let _ = s.update(ArchiveMsg::ListLoaded(1, Ok(vec![row.clone()])));
        assert!(s.overview.as_ref().unwrap().list.is_empty());
        let _ = s.update(ArchiveMsg::ListLoaded(2, Ok(vec![row])));
        assert_eq!(s.overview.as_ref().unwrap().list.len(), 1);
    }

    #[test]
    fn picking_a_period_narrows_the_query_and_picking_it_again_clears_it() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::PickPeriod(Period::Day(day)));
        assert_eq!(s.query().period, Some(Period::Day(day)));
        let _ = s.update(ArchiveMsg::PickPeriod(Period::Week(day)));
        assert_eq!(s.query().period, Some(Period::Week(day)));
        let _ = s.update(ArchiveMsg::ClearPeriod);
        assert_eq!((s.query().period, s.generation), (None, 3));
        assert_eq!(period_label(Period::Week(day)), "Week of Nov 30");
    }

    #[test]
    fn opening_a_session_shows_its_detail_and_back_keeps_the_inputs() {
        let mut s = SessionArchiveState::default();
        let _ = s.update(ArchiveMsg::SetRange(Range::Days7));
        let _ = s.update(ArchiveMsg::Search("x".into()));
        s.scroll_track.set(120.0);
        let _ = s.open_session("abc".into());
        assert_eq!(s.detail.as_ref().map(|d| d.session_id.as_str()), Some("abc"));
        s.scroll_track.set(0.0); // the detail's page does not track
        let _ = s.update(ArchiveMsg::CloseDetail);
        assert!(s.detail.is_none());
        assert_eq!((s.range, s.search.as_str(), s.scroll_y), (Range::Days7, "x", 120.0));
    }

    #[test]
    fn a_detail_for_another_session_is_ignored() {
        let mut s = SessionArchiveState::default();
        let _ = s.open_session("abc".into());
        let _ = s.update(ArchiveMsg::DetailLoaded("old".into(), Err("boom".into())));
        assert!(s.detail.as_ref().unwrap().error.is_none());
        let _ = s.update(ArchiveMsg::DetailLoaded("abc".into(), Ok(None)));
        assert!(s.detail.as_ref().unwrap().data.is_none());
        assert!(s.detail.as_ref().unwrap().loaded, "a session the archive lacks is answered, not still loading");
    }

    #[test]
    fn open_transcript_needs_a_kept_file_and_back_returns_to_the_detail() {
        let mut s = SessionArchiveState::default();
        let _ = s.open_session("abc".into());
        let _ = s.update(ArchiveMsg::OpenTranscript);
        assert_eq!(s.transcript_open(), None, "not before the file check says it is kept");
        let _ = s.update(ArchiveMsg::KeptChecked("old".into(), Kept::Gone));
        assert!(s.detail.as_ref().unwrap().kept.is_none(), "another session's answer is ignored");
        let _ = s.update(ArchiveMsg::KeptChecked("abc".into(), Kept::Gone));
        let _ = s.update(ArchiveMsg::OpenTranscript);
        assert_eq!(s.transcript_open(), None, "a swept session has no Transcript");
        let _ = s.update(ArchiveMsg::KeptChecked("abc".into(), Kept::Until { days_left: 3 }));
        let _ = s.update(ArchiveMsg::OpenTranscript);
        assert_eq!(s.transcript_open(), Some("abc"));
        let _ = s.update(ArchiveMsg::CloseTranscript);
        assert_eq!((s.transcript_open(), s.detail.is_some()), (None, true));
        let _ = s.update(ArchiveMsg::OpenTranscript);
        let _ = s.update(ArchiveMsg::CloseDetail);
        assert_eq!(s.transcript_open(), None);
    }

    #[test]
    fn the_range_picker_changes_the_query_and_reloads_once() {
        let mut s = SessionArchiveState::default();
        assert_eq!(s.query().range, Range::Days30);
        let _ = s.update(ArchiveMsg::SetRange(Range::Days7));
        assert_eq!((s.query().range, s.generation), (Range::Days7, 1));
        let _ = s.update(ArchiveMsg::SetRange(Range::Days7));
        assert_eq!(s.generation, 1);
    }

    #[test]
    fn load_overview_counts_unpriced_models() {
        let mut c = conn();
        let now = Utc::now();
        let hour = now.format("%Y-%m-%dT%H:00:00Z").to_string();
        let b = TokenBucket { session_id: "s".into(), model: "mystery-model".into(), hour, input_tokens: 10, ..Default::default() };
        write_batch(&mut c, &[b], &[]).unwrap();
        let query = ArchiveQuery::new(now, 0);
        let o = load_overview(&c, &query, false).unwrap();
        assert_eq!(o.totals.sessions, 1);
        assert!(o.totals.usage.has_unpriced());
        let sum: u64 = o.by_model.iter().map(|r| r.usage.total_tokens()).sum();
        assert_eq!(sum, o.totals.usage.total_tokens());
    }
}
