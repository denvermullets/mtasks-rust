//! The Claude pane's gauge strip (JRST-725): Context %, Cache hit % and the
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

/// The cost gauge's text when a model has no price.
pub const COST_UNAVAILABLE: &str = "cost unavailable";

/// The strip, and the open gauge's detail under it.
pub fn view<'a>(h: &SessionHeader) -> Element<'a, Message> {
    let panel = &h.gauges;
    let figures = panel.figures.as_ref();
    let strip = row![
        tile(h, GaugeKind::Context, "Context", context_text(figures), context_bar(figures)),
        tile(h, GaugeKind::Cache, "Cache hit", cache_text(figures), cache_bar(figures)),
        tile(h, GaugeKind::Cost, "Cost (est.)", cost_text(figures), Vec::new()),
    ]
    .spacing(4)
    .align_y(Alignment::Start);
    let mut col = column![strip].spacing(6);
    if let Some(kind) = panel.open {
        col = col.push(detail_card(detail(kind, panel)));
    }
    col.into()
}

/// The open gauge's detail. Filled in by JRST-736 (Context), JRST-737 (Cache)
/// and JRST-738 (Cost); empty until then.
fn detail<'a>(_kind: GaugeKind, _panel: &GaugePanel) -> Element<'a, Message> {
    Space::new().width(Length::Fill).height(0).into()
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
    fn an_unpriced_model_reads_cost_unavailable() {
        assert_eq!(cost_text(Some(&gauges(None))), COST_UNAVAILABLE);
    }

    #[test]
    fn no_figures_yet_reads_a_dash() {
        assert_eq!(context_text(None), "\u{2014}");
        assert_eq!(cost_text(None), "\u{2014}");
    }
}
