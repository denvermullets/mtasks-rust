//! The stacked bar chart (one bar per day, or per week for 90d / All).
//!
//! Drawn with plain widgets (a column of colored blocks per bar) rather than
//! a canvas: at most ~100 bars, no per-frame work, and bars are buttons so
//! picking one needs no hit-testing.

use iced::widget::{column, container, row, Column, Row, Space};
use iced::{Alignment, Color, Element, Length};

use crate::app::Message;
use crate::db::claude_archive_queries::Series;
use crate::theme as t;
use crate::views::session_archive::{ui, Metric};
use crate::views::text;

pub const CHART_HEIGHT: f32 = 150.0;

/// Categorical series colors in fixed slot order (dataviz default palette,
/// dark-surface steps): blue, orange, aqua, yellow, magenta, green, violet.
const PALETTE: [(u8, u8, u8); 7] =
    [(0x33, 0x8c, 0xed), (0xe7, 0x66, 0x24), (0x00, 0xa8, 0x88), (0xd2, 0x8e, 0x05), (0xe2, 0x4d, 0x8b), (0x0a, 0xac, 0x23), (0x98, 0x87, 0xef)];

/// The color of the `i`th series; everything past the palette is the gray
/// "Other" slot.
pub fn series_color(i: usize) -> Color {
    match PALETTE.get(i) {
        Some(&(r, g, b)) => Color::from_rgb8(r, g, b),
        None => t::text_faint(),
    }
}

/// The stacked bar chart for `series`, with `metric` on the y-axis.
pub fn view<'a>(series: &Series, metric: Metric) -> Element<'a, Message> {
    let value = |u: &crate::db::claude_archive_queries::Usage| metric.value(u);
    let max = series.buckets.iter().map(|b| value(&b.total)).fold(0.0, f64::max);
    let n = series.buckets.len();
    let gap = if n > 40 { 1.0 } else { 2.0 };
    let mut bars = Row::new().spacing(gap).height(CHART_HEIGHT).align_y(Alignment::End);
    let mut labels = Row::new().spacing(gap);
    let every = (n / 7).max(1);
    for (i, b) in series.buckets.iter().enumerate() {
        let mut col = Column::new().width(Length::FillPortion(1)).spacing(1);
        col = col.push(Space::new().height(Length::Fill));
        for (si, part) in b.parts.iter().enumerate().rev() {
            let px = if max > 0.0 { (value(part) / max) as f32 * (CHART_HEIGHT - 2.0) } else { 0.0 };
            if px >= 0.5 {
                col = col.push(ui::block(Length::Fill, px, series_color(si), 1.0));
            }
        }
        bars = bars.push(col.height(CHART_HEIGHT));
        let label = if (n - 1 - i) % every == 0 { b.start.format(if series.weekly { "%b %-d" } else { "%-d" }).to_string() } else { String::new() };
        labels = labels.push(
            container(text(label).size(9).color(t::text_faint()).wrapping(iced::widget::text::Wrapping::None))
                .width(Length::FillPortion(1))
                .align_x(Alignment::Center),
        );
    }
    let axis = |v: f64| text(metric.format(v)).size(9).color(t::text_faint());
    let yaxis = column![axis(max), Space::new().height(Length::Fill), axis(max / 2.0), Space::new().height(Length::Fill), text(metric.format(0.0)).size(9).color(t::text_faint())]
        .height(CHART_HEIGHT)
        .width(40)
        .align_x(Alignment::End);
    column![row![yaxis, bars].spacing(6), row![Space::new().width(46), labels]].spacing(2).into()
}

/// Legend: a swatch and the name of each stack segment.
pub fn legend<'a>(keys: &[String]) -> Element<'a, Message> {
    let mut r = Row::new().spacing(10);
    for (i, k) in keys.iter().enumerate() {
        r = r.push(row![ui::swatch(series_color(i)), text(k.clone()).size(11).color(t::text_secondary())].spacing(4).align_y(Alignment::Center));
    }
    r.wrap().into()
}
