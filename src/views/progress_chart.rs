//! Project progress / burndown chart (JAIT-217). Mirrors Rails
//! `Project#progress_chart_data` / `#expected_progress_line` /
//! `#behind_schedule?`: scope / started / completed counts per sampled day plus
//! an expected-progress line. Series math is pure; drawing uses iced `canvas`.

use iced::mouse;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use chrono::NaiveDate;

use crate::app::Message;
use crate::theme as t;

// The series math is pure and lives in jait-core; this module draws it.
pub use jait_core::progress_chart::*;

/// Add a smooth (monotone cubic) curve through `pts` to the path builder.
fn smooth_to(b: &mut canvas::path::Builder, pts: &[(f32, f32)]) {
    if pts.is_empty() {
        return;
    }
    b.move_to(Point::new(pts[0].0, pts[0].1));
    if pts.len() < 3 {
        for p in &pts[1..] {
            b.line_to(Point::new(p.0, p.1));
        }
        return;
    }
    for (i, (c1, c2)) in monotone_controls(pts).into_iter().enumerate() {
        let e = pts[i + 1];
        b.bezier_curve_to(
            Point::new(c1.0, c1.1),
            Point::new(c2.0, c2.1),
            Point::new(e.0, e.1),
        );
    }
}
/// Hover card (date + one row per series), placed right of the guide line,
/// flipping left when it would run off the chart -- Rails' chart tooltip.
fn draw_tooltip(
    frame: &mut Frame,
    bounds: Rectangle,
    hx: f32,
    top: f32,
    date: NaiveDate,
    rows: &[(Color, &str, String)],
) {
    let (pad, row_h, tw) = (10.0, 18.0, 150.0);
    let th = pad * 2.0 + row_h * (rows.len() as f32 + 1.0);
    let tx = if hx + 12.0 + tw <= bounds.width {
        hx + 12.0
    } else {
        (hx - 12.0 - tw).max(0.0)
    };
    let ty = top;
    let card = Path::rounded_rectangle(Point::new(tx, ty), Size::new(tw, th), 6.0.into());
    frame.fill(&card, t::bg_menu());
    frame.stroke(
        &card,
        Stroke::default().with_color(t::border()).with_width(1.0),
    );
    frame.fill_text(canvas::Text {
        content: date.format("%b %-d").to_string(),
        position: Point::new(tx + pad, ty + pad),
        color: t::text_muted(),
        size: 11.0.into(),
        ..Default::default()
    });
    for (k, (color, label, value)) in rows.iter().enumerate() {
        let ry = ty + pad + row_h * (k as f32 + 1.0);
        frame.fill(
            &Path::circle(Point::new(tx + pad + 4.0, ry + 7.0), 4.0),
            *color,
        );
        frame.fill_text(canvas::Text {
            content: label.to_string(),
            position: Point::new(tx + pad + 14.0, ry),
            color: t::text_secondary(),
            size: 12.0.into(),
            ..Default::default()
        });
        frame.fill_text(canvas::Text {
            content: value.clone(),
            position: Point::new(tx + tw - pad, ry),
            color: t::text_strong(),
            size: 12.0.into(),
            align_x: iced::alignment::Horizontal::Right.into(),
            ..Default::default()
        });
    }
}

struct ProgressChart {
    data: ChartData,
    mini: bool,
}

type Getter = fn(&Snapshot) -> u32;

impl canvas::Program<Message> for ProgressChart {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let snaps = &self.data.snapshots;
        if snaps.is_empty() {
            return vec![frame.into_geometry()];
        }
        // Full padding = Rails renderFull `padding` {top 16, right 52, bottom 30, left 32}.
        let (pl, pr, pt, pb) = if self.mini {
            (3.0, 3.0, 3.0, 3.0)
        } else {
            (32.0, 52.0, 16.0, 30.0)
        };
        let w = (bounds.width - pl - pr).max(1.0);
        let h = (bounds.height - pt - pb).max(1.0);
        let raw_max = snaps
            .iter()
            .map(|s| s.scope as f32)
            .chain(self.data.expected.iter().flatten().copied())
            .fold(1.0_f32, f32::max);
        let (max_val, ticks) = if self.mini {
            (raw_max, [0.0; 4])
        } else {
            nice_scale(raw_max)
        };
        let n = snaps.len();
        let xf = |f: f32| pl + (f / n.saturating_sub(1).max(1) as f32) * w;
        let x = |i: usize| xf(i as f32);
        let y = |v: f32| pt + h - (v / max_val) * h;
        let base = y(0.0);

        if !self.mini {
            for v in ticks {
                let line = Path::line(Point::new(pl, y(v)), Point::new(pl + w, y(v)));
                let width = if v == 0.0 { 1.0 } else { 0.75 };
                frame.stroke(
                    &line,
                    Stroke::default().with_color(t::border()).with_width(width),
                );
                frame.fill_text(canvas::Text {
                    content: format!("{}", v.round() as i64),
                    position: Point::new(pl - 10.0, y(v) - 6.0),
                    color: t::text_muted(),
                    size: 11.0.into(),
                    align_x: iced::alignment::Horizontal::Right.into(),
                    ..Default::default()
                });
            }
            // ~1 date label per 80px of plot width, always incl. start/end.
            let max_labels = ((w / 80.0).floor() as usize).max(2);
            for i in axis_label_indices(n, max_labels) {
                let date = snaps[i].date;
                let content = if Some(date) == self.data.today {
                    "Today".to_string()
                } else {
                    date.format("%b %-d").to_string()
                };
                frame.fill_text(canvas::Text {
                    content,
                    position: Point::new(x(i), bounds.height - 17.0),
                    color: t::text_muted(),
                    size: 11.0.into(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    ..Default::default()
                });
            }
        }

        // "Today" marker inside the range (an endpoint is labelled on the axis).
        if !self.mini {
            if let Some(f) = self
                .data
                .today
                .and_then(|today| date_position(snaps, today))
                .filter(|f| *f > 0.0 && *f < (n - 1) as f32)
            {
                let tx = xf(f);
                frame.stroke(
                    &Path::line(Point::new(tx, pt), Point::new(tx, base)),
                    Stroke {
                        line_dash: canvas::LineDash {
                            segments: &[2.0, 3.0],
                            offset: 0,
                        },
                        ..Stroke::default()
                            .with_color(t::text_secondary())
                            .with_width(1.0)
                    },
                );
                frame.fill_text(canvas::Text {
                    content: "Today".to_string(),
                    position: Point::new(tx, 1.0),
                    color: t::text_secondary(),
                    size: 10.0.into(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    ..Default::default()
                });
            }
        }

        // Top-of-gradient fill opacities = Rails SERIES fillOpacity (0.22/0.22/0.3).
        let series: [(Color, Getter, f32); 3] = [
            (t::chart_scope(), |s| s.scope, 0.22),
            (t::chart_started(), |s| s.started, 0.22),
            (t::chart_completed(), |s| s.completed, 0.3),
        ];
        let width = if self.mini { 1.2 } else { 2.0 };
        let mut ends: Vec<(Color, u32, f32)> = Vec::new();
        for (color, get, alpha) in series {
            let pts: Vec<(f32, f32)> = snaps
                .iter()
                .enumerate()
                .map(|(i, s)| (x(i), y(get(s) as f32)))
                .collect();
            if !self.mini {
                let area = Path::new(|b| {
                    smooth_to(b, &pts);
                    b.line_to(Point::new(x(n - 1), base));
                    b.line_to(Point::new(x(0), base));
                    b.close();
                });
                // Vertical gradient alpha -> 0.02, as the Rails linearGradient.
                let grad =
                    canvas::gradient::Linear::new(Point::new(0.0, pt), Point::new(0.0, base))
                        .add_stop(0.0, Color { a: alpha, ..color })
                        .add_stop(1.0, Color { a: 0.02, ..color });
                frame.fill(&area, canvas::Fill::from(canvas::Gradient::Linear(grad)));
            }
            let line = Path::new(|b| smooth_to(b, &pts));
            frame.stroke(&line, Stroke::default().with_color(color).with_width(width));
            ends.push((color, get(&snaps[n - 1]), pts[n - 1].1));
        }

        if let Some(exp) = &self.data.expected {
            // Rails draws the expected line piecewise (straight) in #f87171.
            let color = if self.data.behind {
                t::danger()
            } else {
                Color {
                    a: 0.7,
                    ..t::danger()
                }
            };
            let line = Path::new(|b| {
                for (i, v) in exp.iter().enumerate() {
                    let p = Point::new(x(i), y(*v));
                    if i == 0 {
                        b.move_to(p);
                    } else {
                        b.line_to(p);
                    }
                }
            });
            let dash: &[f32] = &[7.0, 5.0];
            frame.stroke(
                &line,
                Stroke {
                    line_dash: canvas::LineDash {
                        segments: dash,
                        offset: 0,
                    },
                    ..Stroke::default().with_color(color).with_width(width)
                },
            );
        }

        if !self.mini {
            // End dots (r 4.5 + background ring) and tinted value badges, spread
            // so close values (17 / 16) don't overlap -- Rails endDots/endLabels.
            let ex = x(n - 1);
            let ys: Vec<f32> = ends.iter().map(|e| e.2).collect();
            let label_ys = spread_labels(&ys, 20.0, pt + 8.0, base);
            for ((color, last, ey), ly) in ends.iter().zip(label_ys) {
                frame.fill(&Path::circle(Point::new(ex, *ey), 6.5), t::bg_primary());
                frame.fill(&Path::circle(Point::new(ex, *ey), 4.5), *color);
                let bw = 14.0 + last.to_string().len() as f32 * 7.0;
                frame.fill_rectangle(
                    Point::new(ex + 10.0, ly - 10.0),
                    Size::new(bw, 20.0),
                    Color { a: 0.14, ..*color },
                );
                frame.fill_text(canvas::Text {
                    content: last.to_string(),
                    position: Point::new(ex + 10.0 + bw / 2.0, ly - 6.0),
                    color: t::text_primary(),
                    size: 11.0.into(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    ..Default::default()
                });
            }
        }

        if !self.mini {
            if let Some(p) = cursor.position_in(bounds) {
                if let Some(i) = hover_index(p.x, pl, w, n) {
                    let snap = &snaps[i];
                    let expected = self.data.expected.as_ref().map(|e| e[i]);
                    let hx = x(i);
                    // Dashed guide at the hovered sample.
                    frame.stroke(
                        &Path::line(Point::new(hx, pt), Point::new(hx, base)),
                        Stroke {
                            line_dash: canvas::LineDash {
                                segments: &[3.0, 3.0],
                                offset: 0,
                            },
                            ..Stroke::default()
                                .with_color(t::text_muted())
                                .with_width(1.0)
                        },
                    );
                    let mut rows: Vec<(Color, &str, String)> = Vec::new();
                    for (color, get, _) in series {
                        frame.fill(
                            &Path::circle(Point::new(hx, y(get(snap) as f32)), 5.5),
                            t::bg_primary(),
                        );
                        frame.fill(
                            &Path::circle(Point::new(hx, y(get(snap) as f32)), 3.5),
                            color,
                        );
                    }
                    rows.push((t::chart_scope(), "Scope", snap.scope.to_string()));
                    rows.push((t::chart_started(), "Started", snap.started.to_string()));
                    rows.push((
                        t::chart_completed(),
                        "Completed",
                        snap.completed.to_string(),
                    ));
                    if let Some(v) = expected {
                        rows.push((t::danger(), "Expected", format!("{}", v.round() as i64)));
                    }
                    draw_tooltip(&mut frame, bounds, hx, pt, snap.date, &rows);
                }
            }
        }

        // Behind schedule on a mini chart: red marker bar on the left edge
        // (desktop-only affordance; Rails' sparkline has no behind indicator).
        if self.mini && self.data.behind {
            frame.fill_rectangle(Point::ORIGIN, Size::new(2.0, bounds.height), t::danger());
        }
        vec![frame.into_geometry()]
    }
}

/// Full-size chart, fixed height.
pub fn view<'a>(data: ChartData) -> Element<'a, Message> {
    Canvas::new(ProgressChart { data, mini: false })
        .width(Length::Fill)
        .height(Length::Fixed(220.0))
        .into()
}

/// Mini sparkline for table rows.
pub fn sparkline<'a>(data: ChartData, width: f32) -> Element<'a, Message> {
    Canvas::new(ProgressChart { data, mini: true })
        .width(Length::Fixed(width))
        .height(Length::Fixed(24.0))
        .into()
}
