//! The Claude panel's gauge strip (JRST-725): Context %, Cache hit % and the
//! estimated cost, always visible under the header. A click toggles the
//! gauge's detail in place above the Transcript. An ended session's gauges
//! (`SessionHeader.frozen`) keep their last figures, drawn muted.

use iced::widget::{button, column, container, row, Space};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use super::SessionHeader;
use crate::app::Message;
use crate::claude::gauge_store::{GaugeKind, GaugePanel};
use crate::claude::watcher::Gauges;
use crate::fonts;
use crate::theme as t;
use crate::views::text;

/// The cost detail's link to the Session archive.
pub const ARCHIVE_LINK: &str = "See in Session archive";

/// The cost gauge's text when a model has no price.
pub const COST_UNAVAILABLE: &str = "cost unavailable";

/// The strip, and the open gauge's detail under it.
///
/// `narrow` (a side Dock, see `super::is_narrow`): Context and Cache share a
/// row with the cost tile below, and details list only their latest event.
pub fn view<'a>(h: &SessionHeader, narrow: bool) -> Element<'a, Message> {
    let panel = &h.gauges;
    let figures = panel.figures.as_ref();
    let context = tile(h, GaugeKind::Context, "Context", context_text(figures), context_bar(figures));
    let cache = tile(h, GaugeKind::Cache, "Cache hit", cache_text(figures), cache_bar(figures));
    let cost = tile(h, GaugeKind::Cost, "Cost (est.)", cost_text(figures), Vec::new());
    let strip: Element<'a, Message> = if narrow {
        column![row![context, cache].spacing(4), cost].spacing(4).into()
    } else {
        row![context, cache, cost].spacing(4).align_y(Alignment::Start).into()
    };
    let mut col = column![strip].spacing(6);
    if let Some(kind) = panel.open {
        col = col.push(detail_card(detail(kind, panel, narrow)));
    }
    col.into()
}

/// The open gauge's detail. Context is JRST-736; Cache (JRST-737) and Cost
/// (JRST-738) are empty until their tickets land.
fn detail<'a>(kind: GaugeKind, panel: &GaugePanel, narrow: bool) -> Element<'a, Message> {
    match (kind, panel.figures.as_ref()) {
        (GaugeKind::Context, Some(g)) => context_detail(g, narrow),
        (GaugeKind::Cache, Some(g)) => cache_detail(g, narrow),
        (GaugeKind::Cost, Some(g)) => cost_detail(g),
        (_, None) => text("No response yet").size(12).color(t::text_muted()).into(),
    }
}

fn kv<'a>(k: impl Into<String>, v: impl Into<String>, muted: bool) -> Element<'a, Message> {
    let color = if muted { t::text_muted() } else { t::text_primary() };
    row![
        container(text(k.into()).size(12).color(t::text_secondary())).width(Length::Fill),
        text(v.into()).size(12).font(fonts::code()).color(color),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

fn section_label<'a>(s: &'static str) -> Element<'a, Message> {
    container(text(s.to_uppercase()).size(10).color(t::text_faint())).padding([6, 0]).into()
}

/// Used / Buffer / Free (exact), the estimated categories, the compactions.
fn context_detail<'a>(g: &Gauges, narrow: bool) -> Element<'a, Message> {
    let mut col = column![].spacing(3);
    match g.context {
        Some(c) => {
            col = col
                .push(kv("Used", tokens_text(c.used), false))
                .push(kv("Autocompact buffer", tokens_text(c.buffer), false))
                .push(kv("Free", tokens_text(c.free), false))
                .push(kv("Window", tokens_text(c.window), false));
        }
        None => col = col.push(text("No response yet").size(12).color(t::text_muted())),
    }
    if let Some(est) = &g.detail.estimate {
        col = col.push(section_label("Breakdown (estimate)"));
        for c in &est.categories {
            col = col.push(kv(c.category.label(), format!("~{}", tokens_text(c.tokens)), true));
        }
    }
    col = col.push(section_label("Compactions"));
    if g.detail.compactions.is_empty() {
        col = col.push(text("None").size(12).color(t::text_muted()));
    }
    for c in super::visible_events(&g.detail.compactions, narrow) {
        col = col.push(kv(compaction_when(c.time), compaction_tokens(c.before, c.after), false));
    }
    col.into()
}

/// The five per-type totals with their estimated cost, then cache misses.
fn cache_detail<'a>(g: &Gauges, narrow: bool) -> Element<'a, Message> {
    let c = &g.cache;
    let mut col = column![].spacing(3);
    for (label, total) in [
        ("Cache read", c.cache_read),
        ("Cache write 5m", c.write_5m),
        ("Cache write 1h", c.write_1h),
        ("Input", c.input),
        ("Output", c.output),
    ] {
        col = col.push(type_row(label, total.tokens, c.cost_of(total)));
    }
    col = col.push(section_label("Events"));
    if g.detail.cache_events.is_empty() {
        col = col.push(text("No cache misses").size(12).color(t::text_muted()));
    }
    for e in super::visible_events(&g.detail.cache_events, narrow).iter().rev() {
        col = col.push(
            row![
                container(text(cache_event_text(e)).size(12).color(t::text_primary())).width(Length::Fill),
                text(event_time(e.time)).size(10).color(t::text_faint()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    col.into()
}

/// One token-type row: tokens, then "~$0.05" or "unavailable".
fn type_row<'a>(label: &'static str, tokens: u64, usd: Option<f64>) -> Element<'a, Message> {
    row![
        container(text(label).size(12).color(t::text_secondary())).width(Length::Fill),
        text(tokens_text(tokens)).size(12).font(fonts::code()).color(t::text_primary()),
        container(text(usd_or_unavailable(usd)).size(11).color(t::text_muted())).width(Length::Fixed(96.0)).align_x(Alignment::End),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

pub fn usd_or_unavailable(usd: Option<f64>) -> String {
    usd.map_or_else(|| "unavailable".to_string(), usd_text)
}

/// "Rewritten after 6m idle \u{b7} 118k" / "Dropped by compaction \u{b7} 96k".
pub fn cache_event_text(e: &crate::claude::figures::cache::CacheEvent) -> String {
    use crate::claude::figures::cache::CacheEventKind;
    let tokens = tokens_text(e.tokens);
    match e.kind {
        CacheEventKind::RewriteAfterIdle { gap, .. } => {
            let mins = gap.num_minutes();
            let idle = if mins >= 60 { format!("{}h {}m", mins / 60, mins % 60) } else { format!("{mins}m") };
            format!("Rewritten after {idle} idle \u{b7} {tokens}")
        }
        CacheEventKind::DropAfterCompaction => format!("Dropped by compaction \u{b7} {tokens}"),
    }
}

fn event_time(time: Option<chrono::DateTime<chrono::Utc>>) -> String {
    time.map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

/// Hook for JRST-744: the message its "See in Session archive" link sends
/// (opens that session's detail in the Session archive Tab).
pub fn archive_link_message(session_id: &str) -> Message {
    Message::OpenSessionInArchive(session_id.to_string())
}

/// The estimated cost by model and token type, labelled as an estimate at
/// API rates; unknown models read "cost unavailable" with the unpriced-turn
/// count, then the "See in Session archive" link (JRST-744).
fn cost_detail<'a>(g: &Gauges) -> Element<'a, Message> {
    let mut col = column![
        kv("Estimated cost", cost_text(Some(g)), false),
        text("Estimate at API rates, main thread only").size(10).color(t::text_faint()),
    ]
    .spacing(3);
    if g.unpriced_turns > 0 {
        col = col.push(text(unpriced_text(g.unpriced_turns)).size(11).color(t::warning()));
    }
    for m in &g.detail.by_model {
        col = col.push(section_label_owned(m.model.clone()));
        if !m.priced {
            col = col.push(kv(format!("{} turns", m.turns), COST_UNAVAILABLE, true));
            continue;
        }
        for (label, usd) in [
            ("Input", m.input),
            ("Output", m.output),
            ("Cache read", m.cache_read),
            ("Cache write 5m", m.cache_write_5m),
            ("Cache write 1h", m.cache_write_1h),
            ("Web search", m.web_search),
        ] {
            if usd > 0.0 {
                col = col.push(kv(label, usd_text(usd), false));
            }
        }
        col = col.push(kv("Model total", usd_text(m.total()), false));
    }
    col = col.push(
        button(text(ARCHIVE_LINK).size(12).color(t::accent()))
            .padding([2, 0])
            .on_press(archive_link_message(&g.session_id))
            .style(|_theme: &Theme, _status| button::Style { background: None, text_color: t::accent(), ..Default::default() }),
    );
    col.into()
}

fn section_label_owned<'a>(s: String) -> Element<'a, Message> {
    container(text(s).size(10).color(t::text_faint())).padding([6, 0]).into()
}

/// "1 turn has no price" / "3 turns have no price".
pub fn unpriced_text(turns: u64) -> String {
    if turns == 1 { "1 turn has no price".into() } else { format!("{turns} turns have no price") }
}

fn compaction_when(time: Option<chrono::DateTime<chrono::Utc>>) -> String {
    match time {
        Some(t) => format!("Compacted {}", t.with_timezone(&chrono::Local).format("%H:%M")),
        None => "Compacted".into(),
    }
}

/// "171.2k \u{2192} 22.6k"; "?" for a missing side.
pub fn compaction_tokens(before: Option<u64>, after: Option<u64>) -> String {
    let side = |n: Option<u64>| n.map_or_else(|| "?".to_string(), tokens_text);
    format!("{} \u{2192} {}", side(before), side(after))
}

/// Token counts as the prototype shows them: "812", "128.4k", "4.10M".
pub fn tokens_text(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        format!("{:.2}M", n as f64 / 1e6)
    }
}

fn detail_card<'a>(body: Element<'a, Message>) -> Element<'a, Message> {
    container(body)
        .padding(8)
        .width(Length::Fill)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(t::bg_card())),
            border: Border { radius: 6.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn tile<'a>(
    h: &SessionHeader,
    kind: GaugeKind,
    label: &'static str,
    value: String,
    parts: Vec<(f32, Color)>,
) -> Element<'a, Message> {
    let open = h.gauges.open == Some(kind);
    let value_color = if h.frozen { t::text_muted() } else { t::text_primary() };
    let mut content = column![row![
        text(label).size(10).color(t::text_muted()),
        Space::new().width(Length::Fill),
        text(value).size(11).font(fonts::code()).color(value_color),
    ]
    .spacing(4)]
    .spacing(3);
    if !parts.is_empty() {
        content = content.push(bar(&parts, 4.0, h.frozen));
    }
    button(content)
        .padding([4, 6])
        .width(Length::Fill)
        .on_press(Message::ClaudeGaugeToggle(h.session_id.clone(), kind))
        .style(move |_theme: &Theme, status| tile_style(open, status))
        .into()
}

fn tile_style(open: bool, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: (open || hovered).then(|| Background::Color(t::bg_card_focused())),
        text_color: t::text_secondary(),
        border: Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    }
}

/// A segmented bar. Portions are scaled to 1000 (iced adds them as u16).
fn bar<'a>(parts: &[(f32, Color)], h: f32, muted: bool) -> Element<'a, Message> {
    let total: f32 = parts.iter().map(|(w, _)| *w).sum::<f32>().max(f32::EPSILON);
    let mut r = row![].spacing(1).height(h);
    for (w, c) in parts {
        let c = if muted { Color { a: c.a * 0.5, ..*c } } else { *c };
        r = r.push(
            container(Space::new().height(h))
                .width(Length::FillPortion((w / total * 1000.0).max(1.0) as u16))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(c)),
                    border: Border { radius: 2.0.into(), ..Default::default() },
                    ..Default::default()
                }),
        );
    }
    r.into()
}

fn context_bar(g: Option<&Gauges>) -> Vec<(f32, Color)> {
    match g.and_then(|g| g.context) {
        Some(c) => vec![
            (c.used as f32, t::accent()),
            (c.buffer as f32, t::warning()),
            (c.free as f32, t::bg_card_focused()),
        ],
        None => Vec::new(),
    }
}

fn cache_bar(g: Option<&Gauges>) -> Vec<(f32, Color)> {
    match g.and_then(|g| g.cache.hit_percent()) {
        Some(p) => vec![(p as f32, t::priority_low()), ((100.0 - p) as f32, t::bg_card_focused())],
        None => Vec::new(),
    }
}

/// "64%", or a dash before the first response.
pub fn context_text(g: Option<&Gauges>) -> String {
    match g.and_then(|g| g.context) {
        Some(c) => format!("{:.0}%", c.percent_used),
        None => "\u{2014}".into(),
    }
}

pub fn cache_text(g: Option<&Gauges>) -> String {
    match g.and_then(|g| g.cache.hit_percent()) {
        Some(p) => format!("{p:.0}%"),
        None => "\u{2014}".into(),
    }
}

/// "~$3.42" (always an estimate at API rates), "cost unavailable" when a
/// model has no price, a dash before any usage.
pub fn cost_text(g: Option<&Gauges>) -> String {
    match g {
        None => "\u{2014}".into(),
        Some(g) => match g.cost_usd {
            Some(usd) => usd_text(usd),
            None => COST_UNAVAILABLE.into(),
        },
    }
}

/// "~$3.42".
pub fn usd_text(usd: f64) -> String {
    format!("~${usd:.2}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::figures::cache::CacheFigures;
    use crate::claude::figures::context::{figures_for, ContextWindow};

    #[test]
    fn the_archive_link_opens_that_session() {
        assert!(matches!(archive_link_message("abc"), Message::OpenSessionInArchive(id) if id == "abc"));
        let _ = cost_detail(&gauges(Some(1.0)));
    }

    fn gauges(cost: Option<f64>) -> Gauges {
        let mut cache = CacheFigures::default();
        cache.cache_read.tokens = 94;
        cache.input.tokens = 6;
        Gauges {
            session_id: "s".into(),
            context: Some(figures_for(100_000, ContextWindow::from_size(200_000))),
            cache,
            cost_usd: cost,
            cost_estimate: true,
            unpriced_turns: u64::from(cost.is_none()),
            detail: Default::default(),
        }
    }

    #[test]
    fn gauge_text_from_figures() {
        let g = gauges(Some(3.416));
        assert_eq!(cache_text(Some(&g)), "94%");
        assert_eq!(cost_text(Some(&g)), "~$3.42");
        assert!(context_text(Some(&g)).ends_with('%'));
    }

    #[test]
    fn token_counts_read_compactly() {
        assert_eq!(tokens_text(812), "812");
        assert_eq!(tokens_text(128_400), "128.4k");
        assert_eq!(tokens_text(4_100_000), "4.10M");
        assert_eq!(compaction_tokens(Some(171_200), None), "171.2k \u{2192} ?");
    }

    #[test]
    fn cache_events_read_in_words() {
        use crate::claude::figures::cache::{CacheEvent, CacheEventKind, TTL_5M};
        let idle = CacheEvent {
            kind: CacheEventKind::RewriteAfterIdle { gap: chrono::Duration::minutes(6), ttl: TTL_5M },
            time: None,
            tokens: 118_000,
        };
        assert_eq!(cache_event_text(&idle), "Rewritten after 6m idle \u{b7} 118.0k");
        let drop = CacheEvent { kind: CacheEventKind::DropAfterCompaction, time: None, tokens: 96_000 };
        assert_eq!(cache_event_text(&drop), "Dropped by compaction \u{b7} 96.0k");
        assert_eq!(usd_or_unavailable(None), "unavailable");
        assert_eq!(usd_or_unavailable(Some(0.054)), "~$0.05");
    }

    #[test]
    fn unpriced_turns_are_counted_in_words() {
        assert_eq!(unpriced_text(1), "1 turn has no price");
        assert_eq!(unpriced_text(3), "3 turns have no price");
    }

    #[test]
    fn an_unpriced_model_reads_cost_unavailable() {
        assert_eq!(cost_text(Some(&gauges(None))), COST_UNAVAILABLE);
    }

    #[test]
    fn no_figures_yet_reads_a_dash() {
        assert_eq!(context_text(None), "\u{2014}");
        assert_eq!(cost_text(None), "\u{2014}");
    }
}
