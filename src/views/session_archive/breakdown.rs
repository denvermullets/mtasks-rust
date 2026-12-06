//! Breakdown bars: the window's tokens (or estimated cost) by model and by
//! folder. Each list sums to the totals.

use iced::widget::{column, container, row, Column};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::db::claude_archive_queries::BreakdownRow;
use crate::theme as t;
use crate::views::session_archive::chart::series_color;
use crate::views::session_archive::{fmt, ui, Metric};
use crate::views::text;

/// Rows ordered biggest first by `metric`, each with its fraction of the
/// biggest. Rows with nothing to show for the metric are dropped.
pub fn bars(rows: &[BreakdownRow], metric: Metric) -> Vec<(&BreakdownRow, f64)> {
    let mut v: Vec<(&BreakdownRow, f64)> = rows.iter().map(|r| (r, metric.value(&r.usage))).filter(|(_, x)| *x > 0.0).collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.key.cmp(&b.0.key)));
    let max = v.first().map_or(0.0, |x| x.1);
    v.into_iter().map(|(r, x)| (r, if max > 0.0 { x / max } else { 0.0 })).collect()
}

fn list<'a>(title: &'static str, rows: &'a [BreakdownRow], metric: Metric, name: fn(&str) -> String) -> Element<'a, Message> {
    let mut col = Column::new().spacing(3).push(ui::section_label(title));
    let bars = bars(rows, metric);
    if bars.is_empty() {
        col = col.push(text("Nothing here").size(11).color(t::text_muted()));
    }
    for (r, frac) in bars {
        col = col.push(
            row![
                container(ui::nowrap(name(&r.key), 11, t::text_secondary())).width(130),
                container(ui::hbar(frac as f32, series_color(0), 8.0)).width(Length::Fill),
                container(ui::mono(metric.format(metric.value(&r.usage)), t::text_primary())).width(64).align_x(Alignment::End),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    col.into()
}

pub fn view<'a>(by_model: &'a [BreakdownRow], by_folder: &'a [BreakdownRow], metric: Metric) -> Element<'a, Message> {
    column![list("By model", by_model, metric, fmt::model), list("By folder", by_folder, metric, fmt::folder)].spacing(6).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::claude_archive_queries::Usage;

    fn row(key: &str, input: u64) -> BreakdownRow {
        BreakdownRow { key: key.into(), sessions: 1, usage: Usage { input, ..Default::default() } }
    }

    #[test]
    fn bars_are_biggest_first_and_scaled_to_the_biggest() {
        let rows = [row("a", 10), row("b", 40), row("c", 0)];
        let b = bars(&rows, Metric::Tokens);
        assert_eq!(b.iter().map(|(r, _)| r.key.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(b[0].1, 1.0);
        assert_eq!(b[1].1, 0.25);
    }
}
