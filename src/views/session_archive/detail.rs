//! One session's detail, shown in place of the archive page: its meta
//! fields, tokens by model and type with estimated cost.

use chrono::DateTime;
use iced::widget::{button, column, container, row, Column};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::db::claude_archive_queries::{SessionDetail, Usage};
use crate::theme as t;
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

/// The detail page body (without the scroll wrapper).
pub fn view<'a>(session_id: &'a str, data: Option<&'a SessionDetail>, error: Option<&'a str>) -> Element<'a, Message> {
    let back = button(text("\u{2190} Session archive").size(12).color(t::text_secondary()))
        .padding([2, 6])
        .on_press(Message::Archive(ArchiveMsg::CloseDetail))
        .style(ui::plain);
    let body: Element<'a, Message> = match (data, error) {
        (_, Some(e)) => text(format!("Couldn't read this session: {e}")).size(12).color(t::text_muted()).into(),
        (None, None) => text("Loading\u{2026}").size(12).color(t::text_muted()).into(),
        (Some(d), None) => {
            let s = &d.session;
            let title = s.title.clone().or_else(|| s.first_prompt.as_ref().map(|p| p.lines().next().unwrap_or("").to_string())).filter(|t| !t.is_empty());
            let mut col = column![text(title.unwrap_or_else(|| "Untitled session".to_string())).size(16).color(t::text_strong())].spacing(8);
            if let Some(p) = s.first_prompt.as_deref().filter(|p| !p.is_empty()) {
                col = col.push(ui::section_label("First prompt")).push(text(p.to_string()).size(12).color(t::text_primary()));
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
                .push(text(COST_CAVEAT).size(10).color(t::text_faint()));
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
