//! The stacked bar chart (one bar per day, or per week for 90d / All).
//!
//! Drawn with plain widgets (a column of colored blocks per bar) rather than
//! a canvas: at most ~100 bars, no per-frame work, and bars are buttons so
//! picking one needs no hit-testing.

use iced::widget::{button, column, container, row, Column, Row, Space};
use iced::{Alignment, Color, Element, Length};

use crate::app::Message;
use crate::db::claude_archive_queries::{Period, Series, Split, Usage};
use crate::theme as t;
use crate::views::session_archive::{fmt, ui, ArchiveMsg, Metric};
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
pub fn view<'a>(series: &Series, metric: Metric, picked: Option<Period>) -> Element<'a, Message> {
    let value = |u: &Usage| metric.value(u);
    let max = series.buckets.iter().map(|b| value(&b.total)).fold(0.0, f64::max);
    let n = series.buckets.len();
    let gap = if n > 40 { 1.0 } else { 2.0 };
    let mut bars = Row::new().spacing(gap).height(CHART_HEIGHT).align_y(Alignment::End);
    let mut labels = Row::new().spacing(gap);
    let every = (n / 7).max(1);
    for (i, b) in series.buckets.iter().enumerate() {
        let mut col = Column::new().width(Length::FillPortion(1)).spacing(1);
        col = col.push(Space::new().height(Length::Fill));
        for (si, v) in segments(&b.parts, metric).into_iter().enumerate().rev() {
            let px = if max > 0.0 { (v / max) as f32 * (CHART_HEIGHT - 2.0) } else { 0.0 };
            if px >= 0.5 {
                col = col.push(ui::block(Length::Fill, px, series_color(si), 1.0));
            }
        }
        let period = if series.weekly { Period::Week(b.start) } else { Period::Day(b.start) };
        let on = picked == Some(period);
        bars = bars.push(
            button(col.height(CHART_HEIGHT))
                .padding(0)
                .width(Length::FillPortion(1))
                .on_press(Message::Archive(ArchiveMsg::PickPeriod(period)))
                .style(ui::pick_style(on)),
        );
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
pub fn legend<'a>(keys: &[String], split: Split) -> Element<'a, Message> {
    let mut r = Row::new().spacing(10);
    for (i, k) in display_keys(keys, split).into_iter().enumerate() {
        r = r.push(row![ui::swatch(series_color(i)), text(k).size(11).color(t::text_secondary())].spacing(4).align_y(Alignment::Center));
    }
    r.wrap().into()
}

/// Slots before the gray "Other" one.
const NAMED: usize = PALETTE.len();

/// A bar's segment values, one per color slot: parts past the palette fold
/// into one trailing "Other" segment.
pub fn segments(parts: &[Usage], metric: Metric) -> Vec<f64> {
    let mut out: Vec<f64> = parts.iter().take(NAMED).map(|p| metric.value(p)).collect();
    if parts.len() > NAMED {
        out.push(parts[NAMED..].iter().map(|p| metric.value(p)).sum());
    }
    out
}

/// Legend names: friendly model / folder names, with everything past the
/// palette folded into "Other".
pub fn display_keys(keys: &[String], split: Split) -> Vec<String> {
    let name = |k: &String| match split {
        Split::SessionVsSubagent => k.clone(),
        Split::Model => fmt::model(k),
        Split::Folder => fmt::folder(k),
    };
    let mut out: Vec<String> = keys.iter().take(NAMED).map(name).collect();
    if keys.len() > NAMED {
        out.push("Other".to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_segments_fold_into_other() {
        let keys: Vec<String> = (0..9).map(|i| format!("/p/f{i}")).collect();
        let names = display_keys(&keys, Split::Folder);
        assert_eq!(names.len(), 8);
        assert_eq!((names[0].as_str(), names[7].as_str()), ("f0", "Other"));
        let mut parts = vec![Usage::default(); 9];
        parts[7].input = 3;
        parts[8].input = 4;
        let seg = segments(&parts, Metric::Tokens);
        assert_eq!((seg.len(), seg[7]), (8, 7.0));
    }
}
