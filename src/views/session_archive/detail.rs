//! One session's detail, shown in place of the archive page: its meta
//! fields, tokens by model and type with estimated cost.

use chrono::{DateTime, Local, TimeZone};
use iced::widget::{button, column, container, row, Column, Row, Space};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::claude::kept::{self, Kept};
use crate::db::claude_archive_queries::{HourPoint, SessionDetail, SubagentLine, Usage};
use crate::theme as t;
use crate::views::session_archive::chart::series_color;
use crate::views::session_archive::{fmt, list, ui, ArchiveMsg, COST_CAVEAT};
use crate::views::text;

fn kv<'a>(k: &'static str, v: impl Into<String>) -> Element<'a, Message> {
    row![container(text(k).size(12).color(t::text_secondary())).width(110), text(v.into()).size(12).color(t::text_primary())]
        .spacing(8)
        .into()
}

/// `Dec 6 14:05 → Dec 6 15:30 (1h 25m)`, or what is known of it.
pub fn span(started: Option<&str>, ended: Option<&str>) -> String {
    let duration = match (started.and_then(|s| DateTime::parse_from_rfc3339(s).ok()), ended.and_then(|s| DateTime::parse_from_rfc3339(s).ok())) {
        (Some(s), Some(e)) => Some((e - s).num_seconds().max(0)),
        _ => None,
    };
    let mut out = match (started, ended) {
        (None, None) => "unknown".to_string(),
        (s, None) => list::when(s),
        (s, Some(e)) => format!("{} \u{2192} {}", list::when(s), list::when(Some(e))),
    };
    if let Some(d) = duration {
        out.push_str(&format!(" ({})", fmt::duration(d)));
    }
    out
}

fn cost_cell(u: &Usage) -> String {
    if u.has_unpriced() && u.usd() == 0.0 {
        "n/a".to_string()
    } else if u.has_unpriced() {
        format!("{}+", fmt::cost(u.usd()))
    } else {
        fmt::cost(u.usd())
    }
}

fn token_row<'a>(label: String, u: &Usage, bold: bool) -> Element<'a, Message> {
    let c = if bold { t::text_primary() } else { t::text_secondary() };
    let num = |n: u64| container(ui::mono(fmt::tokens(n), c)).width(62).align_x(Alignment::End);
    row![
        container(ui::nowrap(label, 11, c)).width(Length::Fill),
        num(u.input),
        num(u.output),
        num(u.cache_write_5m + u.cache_write_1h),
        num(u.cache_read),
        container(ui::mono(cost_cell(u), t::text_primary())).width(72).align_x(Alignment::End),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn token_table<'a>(d: &SessionDetail) -> Element<'a, Message> {
    let h = |s: &'static str, w: f32| container(text(s).size(10).color(t::text_faint())).width(w).align_x(Alignment::End);
    let mut col = Column::new().spacing(3).push(
        row![container(text("Model").size(10).color(t::text_faint())).width(Length::Fill), h("Input", 62.0), h("Output", 62.0), h("Cache write", 62.0), h("Cache read", 62.0), h("~Cost", 72.0)]
            .spacing(8),
    );
    for m in &d.by_model {
        col = col.push(token_row(fmt::model(&m.model), &m.usage, false));
    }
    col = col.push(token_row("Total".to_string(), &d.total, true));
    col.into()
}

const HOURLY_HEIGHT: f32 = 90.0;

/// Tokens per hour across the session: main thread and Subagents stacked.
fn hourly_chart<'a>(points: &[HourPoint]) -> Element<'a, Message> {
    if points.is_empty() {
        return text("No token data for this session").size(11).color(t::text_muted()).into();
    }
    let max = points.iter().map(|p| p.session + p.subagent).max().unwrap_or(0).max(1) as f32;
    let n = points.len();
    let mut bars = Row::new().spacing(if n > 60 { 1.0 } else { 2.0 }).height(HOURLY_HEIGHT).align_y(Alignment::End);
    let mut labels = Row::new().spacing(if n > 60 { 1.0 } else { 2.0 });
    let every = (n / 6).max(1);
    for (i, p) in points.iter().enumerate() {
        let mut col = Column::new().width(Length::FillPortion(1)).spacing(1);
        col = col.push(Space::new().height(Length::Fill));
        for (si, v) in [p.subagent, p.session].into_iter().enumerate() {
            let px = v as f32 / max * (HOURLY_HEIGHT - 2.0);
            if px >= 0.5 {
                col = col.push(ui::block(Length::Fill, px, series_color(1 - si), 1.0));
            }
        }
        bars = bars.push(col.height(HOURLY_HEIGHT));
        let label = if i % every == 0 {
            Local.from_utc_datetime(&p.hour).format(if n > 24 { "%b %-d %H:00" } else { "%H:00" }).to_string()
        } else {
            String::new()
        };
        labels = labels.push(
            container(text(label).size(9).color(t::text_faint()).wrapping(iced::widget::text::Wrapping::None)).width(Length::FillPortion(1)).clip(false),
        );
    }
    let axis = |v: u64| text(fmt::tokens(v)).size(9).color(t::text_faint());
    let yaxis = column![axis(max as u64), Space::new().height(Length::Fill), axis(0)].height(HOURLY_HEIGHT).width(40).align_x(Alignment::End);
    let legend = row![
        ui::swatch(series_color(0)),
        text("Session").size(11).color(t::text_secondary()),
        ui::swatch(series_color(1)),
        text("Subagents").size(11).color(t::text_secondary()),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    column![legend, row![yaxis, bars].spacing(6), row![Space::new().width(46), labels]].spacing(4).into()
}

fn subagent_line<'a>(l: &SubagentLine) -> Element<'a, Message> {
    let what = match (&l.agent_type, &l.description) {
        (Some(t), Some(d)) => format!("{t}: {d}"),
        (Some(t), None) => t.clone(),
        (None, Some(d)) => d.clone(),
        (None, None) => format!("Subagent {}", l.agent_id),
    };
    row![
        container(ui::nowrap(what, 11, t::text_primary())).width(Length::Fill),
        container(ui::nowrap(l.model.as_deref().map_or(String::new(), fmt::model), 11, t::text_muted())).width(110),
        container(ui::nowrap(l.duration_secs.map_or(String::new(), fmt::duration), 11, t::text_secondary())).width(52),
        container(ui::mono(fmt::tokens(l.usage.total_tokens()), t::text_secondary())).width(56).align_x(Alignment::End),
        container(ui::mono(cost_cell(&l.usage), t::text_primary())).width(72).align_x(Alignment::End),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// Shown when the archive has no rows for the session: a live one is
/// archived about every five minutes, and when it ends.
pub fn not_archived_text() -> &'static str {
    "This session isn't in the archive yet. A running session is added about every 5 minutes, and when it ends."
}

/// Open Transcript with the days Claude Code keeps the file, or the note that
/// it is gone. Nothing until the file check answers.
fn transcript_line<'a>(kept: Option<Kept>) -> Option<Element<'a, Message>> {
    Some(match kept? {
        Kept::Until { days_left } => row![
            button(text("Open Transcript").size(12).color(t::accent()))
                .padding([3, 8])
                .on_press(Message::Archive(ArchiveMsg::OpenTranscript))
                .style(ui::chip_style(true)),
            text(kept::days_text(days_left)).size(11).color(t::text_muted()),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
        Kept::Gone => text(kept::GONE_TEXT).size(12).color(t::text_muted()).into(),
    })
}

/// The detail page body (without the scroll wrapper).
pub fn view<'a>(session_id: &'a str, data: Option<&'a SessionDetail>, error: Option<&'a str>, loaded: bool, kept: Option<Kept>) -> Element<'a, Message> {
    let back = button(text("\u{2190} Session archive").size(12).color(t::text_secondary()))
        .padding([2, 6])
        .on_press(Message::Archive(ArchiveMsg::CloseDetail))
        .style(ui::plain);
    let body: Element<'a, Message> = match (data, error) {
        (_, Some(e)) => text(format!("Couldn't read this session: {e}")).size(12).color(t::text_muted()).into(),
        (None, None) if loaded => text(not_archived_text()).size(12).color(t::text_muted()).into(),
        (None, None) => text("Loading\u{2026}").size(12).color(t::text_muted()).into(),
        (Some(d), None) => {
            let s = &d.session;
            let title = s.title.clone().or_else(|| s.first_prompt.as_ref().map(|p| p.lines().next().unwrap_or("").to_string())).filter(|t| !t.is_empty());
            let mut col = column![text(title.unwrap_or_else(|| "Untitled session".to_string())).size(16).color(t::text_strong())].spacing(8);
            if let Some(p) = s.first_prompt.as_deref().filter(|p| !p.is_empty()) {
                col = col.push(ui::section_label("First prompt")).push(text(p.to_string()).size(12).color(t::text_primary()));
            }
            if let Some(line) = transcript_line(kept) {
                col = col.push(line);
            }
            col = col
                .push(ui::section_label("Session"))
                .push(kv("Folder", s.cwd.clone().unwrap_or_else(|| "unknown".to_string())))
                .push(kv("Git branch", s.git_branch.clone().unwrap_or_else(|| "unknown".to_string())))
                .push(kv("When", span(s.started_at.as_deref(), s.ended_at.as_deref())))
                .push(kv("Claude Code", s.version.clone().unwrap_or_else(|| "unknown".to_string())))
                .push(kv("Compactions", s.compaction_count.to_string()))
                .push(ui::section_label("Tokens by model and type"))
                .push(token_table(d))
                .push(text(COST_CAVEAT).size(10).color(t::text_faint()))
                .push(ui::section_label("Tokens per hour"))
                .push(hourly_chart(&d.hourly));
            if !d.subagents.is_empty() {
                col = col.push(ui::section_label("Subagents by model"));
                let mut t2 = Column::new().spacing(3);
                for m in &d.subagent_by_model {
                    t2 = t2.push(token_row(fmt::model(&m.model), &m.usage, false));
                }
                col = col.push(t2).push(ui::section_label("Subagents"));
                let mut lines = Column::new().spacing(3);
                for l in &d.subagents {
                    lines = lines.push(subagent_line(l));
                }
                col = col.push(lines);
            }
            if d.total.has_unpriced() {
                col = col.push(
                    text(format!("{} tokens have no known price and are left out of the cost", fmt::tokens(d.total.unpriced_tokens))).size(10).color(t::text_muted()),
                );
            }
            col.into()
        }
    };
    let _ = session_id;
    column![back, body].spacing(12).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_not_archived_state_says_so() {
        assert!(not_archived_text().contains("isn't in the archive yet"));
    }

    #[test]
    fn span_shows_what_is_known() {
        assert_eq!(span(None, None), "unknown");
        let s = span(Some("2026-12-06T14:00:00Z"), Some("2026-12-06T15:25:00Z"));
        assert!(s.contains('\u{2192}') && s.ends_with("(1h 25m)"), "{s}");
    }

    #[test]
    fn a_cost_with_unpriced_tokens_is_never_a_bare_zero() {
        let mut u = Usage::default();
        u.unpriced_tokens = 5;
        assert_eq!(cost_cell(&u), "n/a");
        u.cost.usd = 1.5;
        assert_eq!(cost_cell(&u), "~$1.50+");
    }
}
