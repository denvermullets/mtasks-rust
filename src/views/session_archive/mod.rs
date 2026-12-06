//! The Session archive Tab's body: totals, chart, breakdowns and the session
//! list over the local `claude_*` tables.
//!
//! The queries run off the UI thread (`Task::perform` + `spawn_blocking`) and
//! only when an input changes (opening the Tab, range, filters, period,
//! search); never per frame. A generation counter drops results of a query
//! that a newer one has superseded.

mod chart;
pub mod fmt;
mod ui;

use chrono::Utc;
use iced::widget::{column, container, row, text_input};
use iced::{Alignment, Element, Length, Task};

use crate::app::Message;
use crate::db::claude_archive_queries::{self as q, ArchiveQuery, Range, Series, Totals};
use crate::theme as t;
use crate::views::text;

/// Everything the page shows for one [`ArchiveQuery`].
#[derive(Debug, Clone)]
pub struct Overview {
    pub totals: Totals,
    pub series: Series,
}

/// What the Session archive Tab keeps while it is open.
#[derive(Debug, Clone, Default)]
pub struct SessionArchiveState {
    range: Range,
    overview: Option<Overview>,
    error: Option<String>,
    /// Bumped per request; a result for an older one is ignored.
    generation: u64,
}

#[derive(Debug, Clone)]
pub enum ArchiveMsg {
    /// A query finished: (generation it was started with, result).
    Loaded(u64, Result<Box<Overview>, String>),
    SetRange(Range),
}

/// Run every overview query for `query` (blocking; call off the UI thread).
pub fn load_overview(conn: &rusqlite::Connection, query: &ArchiveQuery) -> rusqlite::Result<Overview> {
    Ok(Overview { totals: q::totals(conn, query)?, series: q::series(conn, query)? })
}

impl SessionArchiveState {
    /// The query for the current inputs.
    pub fn query(&self) -> ArchiveQuery {
        let offset = chrono::Local::now().offset().local_minus_utc();
        let mut query = ArchiveQuery::new(Utc::now(), offset);
        query.range = self.range;
        query
    }

    /// Start a (re)load for the current inputs, off the UI thread.
    pub fn reload(&mut self) -> Task<Message> {
        self.generation += 1;
        let generation = self.generation;
        let query = self.query();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let conn = crate::db::connection::open().map_err(|e| e.to_string())?;
                    load_overview(&conn, &query).map(Box::new).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())?
            },
            move |r| Message::Archive(ArchiveMsg::Loaded(generation, r)),
        )
    }

    pub fn update(&mut self, msg: ArchiveMsg) -> Task<Message> {
        match msg {
            ArchiveMsg::Loaded(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                match result {
                    Ok(o) => {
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

fn chart_card<'a>(o: &'a Overview) -> Element<'a, Message> {
    column![chart::legend(&o.series.keys), chart::view(&o.series)].spacing(8).into()
}

/// The Session archive page.
pub fn view<'a>(state: &'a SessionArchiveState) -> Element<'a, Message> {
    let body: Element<'a, Message> = match (&state.overview, &state.error) {
        (_, Some(e)) => text(format!("Couldn't read the archive: {e}")).size(12).color(t::text_muted()).into(),
        (None, _) => text("Loading\u{2026}").size(12).color(t::text_muted()).into(),
        (Some(o), _) => column![totals_view(&o.totals), chart_card(o)].spacing(14).into(),
    };
    let content = column![row![text("Session archive").size(18).color(t::text_strong()), iced::widget::Space::new().width(Length::Fill), range_chips(state.range)].align_y(Alignment::Center), body].spacing(12);
    container(crate::views::scrollbar::scrollable(container(content).padding(16)).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Start)
        .into()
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
        let _ = s.update(ArchiveMsg::Loaded(1, Ok(Box::new(Overview { totals: Totals::default(), series: Series { weekly: false, keys: vec![], buckets: vec![] } }))));
        assert!(s.overview.is_none());
        let _ = s.update(ArchiveMsg::Loaded(2, Ok(Box::new(Overview { totals: Totals::default(), series: Series { weekly: false, keys: vec![], buckets: vec![] } }))));
        assert!(s.overview.is_some());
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
        let o = load_overview(&c, &query).unwrap();
        assert_eq!(o.totals.sessions, 1);
        assert!(o.totals.usage.has_unpriced());
    }
}
