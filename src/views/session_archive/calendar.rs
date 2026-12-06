//! The calendar heatmap: one row per week (newest first), Monday to Sunday
//! cells shaded by the y-axis metric, and each week's total at the right.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate};
use iced::widget::{button, column, container, row, Column, Space};
use iced::{Alignment, Background, Border, Color, Element, Theme};

use crate::app::Message;
use crate::db::claude_archive_queries::{monday_of, Period, Series};
use crate::theme as t;
use crate::views::session_archive::{ui, ArchiveMsg, Metric};
use crate::views::text;

const CELL: f32 = 22.0;
const GAP: f32 = 3.0;

/// One calendar week: its Monday, the seven day values (None before the
/// range starts or after today) and the week total.
#[derive(Debug, Clone, PartialEq)]
pub struct Week {
    pub monday: NaiveDate,
    pub days: [Option<f64>; 7],
    pub total: f64,
}

/// Weeks covering `daily` (a daily series), newest first.
pub fn weeks(daily: &Series, metric: Metric) -> Vec<Week> {
    let (Some(first), Some(last)) = (daily.buckets.first(), daily.buckets.last()) else {
        return Vec::new();
    };
    let values: HashMap<NaiveDate, f64> = daily.buckets.iter().map(|b| (b.start, metric.value(&b.total))).collect();
    let mut out = Vec::new();
    let mut monday = monday_of(first.start);
    let end = monday_of(last.start);
    while monday <= end {
        let mut days = [None; 7];
        let mut total = 0.0;
        for (i, slot) in days.iter_mut().enumerate() {
            if let Some(v) = values.get(&(monday + Duration::days(i as i64))) {
                *slot = Some(*v);
                total += v;
            }
        }
        out.push(Week { monday, days, total });
        monday += Duration::days(7);
    }
    out.reverse();
    out
}

fn heat(frac: f64) -> Color {
    if frac <= 0.0 {
        return t::bg_card();
    }
    Color { a: 0.18 + 0.82 * frac.clamp(0.0, 1.0) as f32, ..t::accent() }
}

pub fn view<'a>(daily: &Series, metric: Metric, picked: Option<Period>) -> Element<'a, Message> {
    let weeks = weeks(daily, metric);
    let max = weeks.iter().flat_map(|w| w.days.iter().flatten()).cloned().fold(0.0, f64::max);
    let mut header = row![Space::new().width(52)].spacing(GAP);
    for d in ["M", "T", "W", "T", "F", "S", "S"] {
        header = header.push(container(text(d).size(9).color(t::text_faint())).width(CELL).align_x(Alignment::Center));
    }
    let mut grid = Column::new().spacing(GAP).push(header);
    for w in &weeks {
        let week_on = picked == Some(Period::Week(w.monday));
        let mut r = row![button(text(w.monday.format("%b %-d").to_string()).size(9).color(if week_on { t::text_primary() } else { t::text_faint() }))
            .width(52)
            .padding([1, 3])
            .on_press(Message::Archive(ArchiveMsg::PickPeriod(Period::Week(w.monday))))
            .style(ui::chip_style(week_on))]
        .spacing(GAP)
        .align_y(Alignment::Center);
        for (i, v) in w.days.into_iter().enumerate() {
            let day = w.monday + Duration::days(i as i64);
            r = r.push(match v {
                None => Space::new().width(CELL).height(CELL).into(),
                Some(v) => cell(heat(if max > 0.0 { v / max } else { 0.0 }), day, picked == Some(Period::Day(day)) || week_on),
            });
        }
        r = r.push(container(ui::mono(metric.format(w.total), t::text_muted())).width(64).align_x(Alignment::End));
        grid = grid.push(r);
    }
    let scale = row![
        text("less").size(9).color(t::text_faint()),
        ui::swatch(heat(0.0)),
        ui::swatch(heat(0.25)),
        ui::swatch(heat(0.5)),
        ui::swatch(heat(0.75)),
        ui::swatch(heat(1.0)),
        text("more").size(9).color(t::text_faint()),
    ]
    .spacing(3)
    .align_y(Alignment::Center);
    column![grid, scale].spacing(8).into()
}

fn cell<'a>(c: Color, day: NaiveDate, on: bool) -> Element<'a, Message> {
    button(Space::new().width(CELL).height(CELL))
        .padding(0)
        .on_press(Message::Archive(ArchiveMsg::PickPeriod(Period::Day(day))))
        .style(move |_th: &Theme, st: button::Status| button::Style {
            background: Some(Background::Color(c)),
            border: Border {
                radius: 3.0.into(),
                width: if on || matches!(st, button::Status::Hovered) { 1.5 } else { 0.0 },
                color: t::text_primary(),
            },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;
    use crate::db::claude_archive_queries::{ChartBucket, Usage};

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn bucket(d: &str, input: u64) -> ChartBucket {
        let total = Usage { input, ..Default::default() };
        ChartBucket { start: day(d), total, parts: vec![] }
    }

    #[test]
    fn weeks_run_monday_to_sunday_newest_first_with_totals() {
        // Wed 2026-12-02 .. Tue 2026-12-08 spans two weeks.
        let daily = Series {
            weekly: false,
            keys: vec![],
            buckets: ["2026-12-02", "2026-12-03", "2026-12-04", "2026-12-05", "2026-12-06", "2026-12-07", "2026-12-08"]
                .iter()
                .enumerate()
                .map(|(i, d)| bucket(d, i as u64 + 1))
                .collect(),
        };
        let w = weeks(&daily, Metric::Tokens);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].monday, day("2026-12-07"));
        assert_eq!(w[0].days, [Some(6.0), Some(7.0), None, None, None, None, None]);
        assert_eq!(w[0].total, 13.0);
        assert_eq!(w[1].days[0], None);
        assert_eq!(w[1].total, 15.0);
        assert_eq!(w[1].monday.weekday(), chrono::Weekday::Mon);
    }
}
