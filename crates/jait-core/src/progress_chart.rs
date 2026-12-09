//! Project progress / burndown series math (JAIT-217). Mirrors Rails
//! `Project#progress_chart_data` / `#expected_progress_line` /
//! `#behind_schedule?`: scope / started / completed counts per sampled day plus
//! an expected-progress line. Drawing lives in the desktop's `views::progress_chart`.

use chrono::NaiveDate;

use crate::models::{Issue, Project};

const MAX_SAMPLES: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub date: NaiveDate,
    pub scope: u32,
    pub started: u32,
    pub completed: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartData {
    pub snapshots: Vec<Snapshot>,
    /// Same length as `snapshots` when present.
    pub expected: Option<Vec<f32>>,
    pub behind: bool,
    /// The day the chart was computed for; drawn as a "Today" marker.
    pub today: Option<NaiveDate>,
}

/// "YYYY-MM-DD" or an RFC3339 timestamp -> date (first 10 chars).
fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

fn opt_date(s: &Option<String>) -> Option<NaiveDate> {
    s.as_deref().and_then(parse_date)
}

struct IssueDates {
    created: Option<NaiveDate>,
    started: Option<NaiveDate>,
    /// Earliest of completed/canceled (cancelled work is resolved).
    completed: Option<NaiveDate>,
}

fn sample_days(days: Vec<NaiveDate>, target: usize) -> Vec<NaiveDate> {
    if days.len() <= target || target < 2 {
        return days;
    }
    let step = (days.len() - 1) as f64 / (target - 1) as f64;
    let mut out: Vec<NaiveDate> = (0..target)
        .map(|i| days[((i as f64) * step).round() as usize])
        .collect();
    out.dedup();
    out
}

/// The chart's day range: effective start (else the earliest issue, else the
/// project's creation) to the later of the target date and today.
fn day_range(project: &Project, dates: &[IssueDates], today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let chart_start = effective_start(project, dates)
        .or_else(|| dates.iter().filter_map(|d| d.created).min())
        .or_else(|| parse_date(&project.created_at))
        .unwrap_or(today);
    let chart_end = opt_date(&project.due_date).map_or(today, |d| d.max(today));
    (chart_end >= chart_start).then_some((chart_start, chart_end))
}

fn snapshots_on(days: &[NaiveDate], dates: &[IssueDates]) -> Vec<Snapshot> {
    let count = |f: &dyn Fn(&IssueDates) -> Option<NaiveDate>, day: NaiveDate| -> u32 {
        dates
            .iter()
            .filter(|x| f(x).is_some_and(|v| v <= day))
            .count() as u32
    };
    days.iter()
        .map(|&day| Snapshot {
            date: day,
            scope: count(&|x| x.created, day),
            started: count(&|x| x.started, day),
            completed: count(&|x| x.completed, day),
        })
        .collect()
}

fn expected_for(snapshots: &[Snapshot], start: Option<NaiveDate>, due: Option<NaiveDate>) -> Option<Vec<f32>> {
    match (start, due) {
        (Some(s), Some(due)) if (due - s).num_days() > 0 => {
            let total_days = (due - s).num_days() as f32;
            Some(
                snapshots
                    .iter()
                    .map(|snap| {
                        let frac =
                            ((snap.date - s).num_days() as f32).clamp(0.0, total_days) / total_days;
                        snap.scope as f32 * frac
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// Compute the chart series for `project` from the issues belonging to it.
pub fn compute(project: &Project, issues: &[Issue], today: NaiveDate) -> ChartData {
    let dates = issue_dates(project, issues);
    if dates.is_empty() {
        return ChartData::default();
    }
    let Some((chart_start, chart_end)) = day_range(project, &dates, today) else {
        return ChartData::default();
    };
    let mut days = Vec::new();
    let mut d = chart_start;
    while d <= chart_end {
        days.push(d);
        d += chrono::Duration::days(1);
    }
    let days = sample_days(days, MAX_SAMPLES);
    let snapshots = snapshots_on(&days, &dates);
    let expected = expected_for(&snapshots, effective_start(project, &dates), opt_date(&project.due_date));
    ChartData {
        snapshots,
        expected,
        behind: behind_from_dates(project, &dates, today),
        today: Some(today),
    }
}

/// The week-by-week table behind the Burndown page: the same counts as
/// [`compute`], taken every 7 days from the chart's first day, plus its last
/// day. Counted from the full daily range, not the sampled series, so a long
/// project's weeks stay exact. `expected` pairs with `snapshots` as in `compute`.
pub fn weekly(project: &Project, issues: &[Issue], today: NaiveDate) -> ChartData {
    let dates = issue_dates(project, issues);
    if dates.is_empty() {
        return ChartData::default();
    }
    let Some((start, end)) = day_range(project, &dates, today) else {
        return ChartData::default();
    };
    let mut days = Vec::new();
    let mut d = start;
    while d < end {
        days.push(d);
        d += chrono::Duration::days(7);
    }
    days.push(end);
    let snapshots = snapshots_on(&days, &dates);
    let expected = expected_for(&snapshots, effective_start(project, &dates), opt_date(&project.due_date));
    ChartData { snapshots, expected, behind: behind_from_dates(project, &dates, today), today: Some(today) }
}

/// Whole days from `today` to the project's target date: positive before it,
/// 0 on it, negative once past. `None` without a (parseable) target date.
pub fn days_to_target(project: &Project, today: NaiveDate) -> Option<i64> {
    opt_date(&project.due_date).map(|d| (d - today).num_days())
}

/// Whether `project` is behind schedule, worked out from its local issues so
/// the answer moves with the calendar. Use this, not `project.behind_schedule`:
/// that field is Rails' answer as of the project's last pull, and a project is
/// only re-pulled when its own row changes, so finishing issues (or days
/// passing) leaves it stale. It's the fallback only when none of the project's
/// issues are mirrored locally.
pub fn behind_schedule(project: &Project, issues: &[Issue], today: NaiveDate) -> bool {
    let dates = issue_dates(project, issues);
    if dates.is_empty() {
        return project.behind_schedule;
    }
    behind_from_dates(project, &dates, today)
}

fn behind_from_dates(project: &Project, dates: &[IssueDates], today: NaiveDate) -> bool {
    let completed = dates.iter().filter(|d| d.completed.is_some()).count() as f32;
    is_behind(
        effective_start(project, dates),
        opt_date(&project.due_date),
        today,
        dates.len() as f32,
        completed,
    )
}

fn issue_dates(project: &Project, issues: &[Issue]) -> Vec<IssueDates> {
    issues
        .iter()
        .filter(|i| i.project_id.as_deref() == Some(project.id.as_str()))
        .map(|i| IssueDates {
            created: parse_date(&i.created_at),
            started: opt_date(&i.started_at),
            completed: [opt_date(&i.completed_at), opt_date(&i.canceled_at)]
                .into_iter()
                .flatten()
                .min(),
        })
        .collect()
}

/// Mirrors `Project#effective_start_date`: the start date, else the earliest
/// issue start.
fn effective_start(project: &Project, dates: &[IssueDates]) -> Option<NaiveDate> {
    opt_date(&project.start_date).or_else(|| dates.iter().filter_map(|d| d.started).min())
}

/// Mirrors `Project#behind_schedule?`.
fn is_behind(
    start: Option<NaiveDate>,
    due: Option<NaiveDate>,
    today: NaiveDate,
    total: f32,
    completed: f32,
) -> bool {
    let (Some(s), Some(due)) = (start, due) else {
        return false;
    };
    if due <= s {
        return false;
    }
    let total_days = (due - s).num_days() as f32;
    let elapsed = (today.min(due) - s).num_days() as f32;
    if elapsed <= 0.0 {
        return false;
    }
    completed < (elapsed / total_days * total).round()
}

pub fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// Bezier control points `(c1, c2)` for each segment of a monotone cubic
/// (Fritsch-Carlson) curve through `pts` -- port of `smoothPath` in Rails'
/// `progress_chart_controller.js`, so curves never overshoot the data (e.g.
/// dip below 0). Returns `pts.len() - 1` segments; empty for < 2 points.
pub fn monotone_controls(pts: &[(f32, f32)]) -> Vec<((f32, f32), (f32, f32))> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let slopes: Vec<f32> = pts
        .windows(2)
        .map(|w| {
            let dx = w[1].0 - w[0].0;
            if dx == 0.0 {
                0.0
            } else {
                (w[1].1 - w[0].1) / dx
            }
        })
        .collect();
    let mut tan = vec![slopes[0]];
    for i in 1..n - 1 {
        tan.push(if slopes[i - 1] * slopes[i] <= 0.0 {
            0.0
        } else {
            (slopes[i - 1] + slopes[i]) / 2.0
        });
    }
    tan.push(slopes[n - 2]);
    for i in 0..n - 1 {
        if slopes[i] == 0.0 {
            tan[i] = 0.0;
            tan[i + 1] = 0.0;
            continue;
        }
        let a = tan[i] / slopes[i];
        let b = tan[i + 1] / slopes[i];
        let h = a.hypot(b);
        if h > 3.0 {
            tan[i] = (3.0 / h) * a * slopes[i];
            tan[i + 1] = (3.0 / h) * b * slopes[i];
        }
    }
    (0..n - 1)
        .map(|i| {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[i + 1];
            let dx = (x1 - x0) / 3.0;
            ((x0 + dx, y0 + tan[i] * dx), (x1 - dx, y1 - tan[i + 1] * dx))
        })
        .collect()
}

/// Round the y-axis top up to 3 even steps (17 -> max 18, ticks 0/6/12/18).
/// Mirrors Rails `niceScale`.
pub fn nice_scale(max_val: f32) -> (f32, [f32; 4]) {
    let raw = (max_val / 3.0).max(f32::MIN_POSITIVE);
    // Counts are integers: floor the magnitude at 1 (Rails would give 0.4/0.8/1.2 ticks).
    let magnitude = 10f32.powf(raw.log10().floor()).max(1.0);
    let step = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0]
        .iter()
        .map(|m| m * magnitude)
        .find(|s| *s >= raw - 1e-6)
        .unwrap_or(10.0 * magnitude);
    (step * 3.0, [0.0, step, step * 2.0, step * 3.0])
}

/// Push end-of-line labels apart (min `gap` px) so close values don't overlap.
/// Takes y positions, returns label y's in the same order. Mirrors Rails
/// `spreadLabels`.
pub fn spread_labels(ys: &[f32], gap: f32, min_y: f32, max_y: f32) -> Vec<f32> {
    let mut idx: Vec<usize> = (0..ys.len()).collect();
    idx.sort_by(|&a, &b| ys[a].total_cmp(&ys[b]));
    let mut l: Vec<f32> = idx.iter().map(|&i| ys[i]).collect();
    for i in 1..l.len() {
        l[i] = l[i].max(l[i - 1] + gap);
    }
    if let Some(&last) = l.last() {
        let overflow = last - max_y;
        if overflow > 0.0 {
            l.iter_mut().for_each(|v| *v -= overflow);
        }
    }
    for i in (0..l.len().saturating_sub(1)).rev() {
        l[i] = l[i].min(l[i + 1] - gap);
    }
    l.iter_mut().for_each(|v| *v = v.max(min_y));
    let mut out = vec![0.0; ys.len()];
    for (k, &i) in idx.iter().enumerate() {
        out[i] = l[k];
    }
    out
}


/// Indices of the samples to label on the x axis: first, last, and evenly
/// spaced ones in between, at most `max_labels` total.
pub fn axis_label_indices(n: usize, max_labels: usize) -> Vec<usize> {
    match n {
        0 => return Vec::new(),
        1 => return vec![0],
        _ => {}
    }
    let m = max_labels.clamp(2, n);
    let mut out: Vec<usize> = (0..m)
        .map(|k| ((k as f32) * (n - 1) as f32 / (m - 1) as f32).round() as usize)
        .collect();
    out.dedup();
    out
}

/// Fractional sample index of `date` (samples may skip days), or `None`
/// when it falls outside the sampled range.
pub fn date_position(snaps: &[Snapshot], date: NaiveDate) -> Option<f32> {
    let (first, last) = (snaps.first()?, snaps.last()?);
    if date < first.date || date > last.date {
        return None;
    }
    let i = snaps.windows(2).position(|w| date <= w[1].date)?;
    let (a, b) = (snaps[i].date, snaps[i + 1].date);
    let span = (b - a).num_days().max(1) as f32;
    Some(i as f32 + (date - a).num_days() as f32 / span)
}

/// Nearest sample index for a cursor at `px`, or `None` when the cursor is
/// outside the plot's horizontal extent (with a little slack at the edges).
pub fn hover_index(px: f32, pl: f32, w: f32, n: usize) -> Option<usize> {
    if n == 0 || px < pl - 8.0 || px > pl + w + 8.0 {
        return None;
    }
    if n == 1 {
        return Some(0);
    }
    let f = ((px - pl) / w).clamp(0.0, 1.0) * (n - 1) as f32;
    Some((f.round() as usize).min(n - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProjectStatus;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn project(start: Option<&str>, due: Option<&str>) -> Project {
        Project {
            id: "p1".into(),
            remote_id: None,
            team_id: "t".into(),
            name: "P".into(),
            description: None,
            status: Some(ProjectStatus::Started),
            priority: 0,
            lead_id: None,
            start_date: start.map(String::from),
            due_date: due.map(String::from),
            roadmap_commitment: None,
            velocity_score: 0,
            completed_issues_count: 0,
            total_issues_count: 0,
            progress_percentage: 0,
            behind_schedule: false,
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
        }
    }

    fn ts(d: &str) -> String {
        format!("{d}T10:00:00.000Z")
    }

    fn issue(created: &str, started: Option<&str>, done: Option<&str>) -> Issue {
        Issue {
            id: "i".into(),
            title: "t".into(),
            description: None,
            priority: 0,
            team_number: None,
            due_date: None,
            estimate: None,
            started_at: started.map(ts),
            completed_at: done.map(ts),
            canceled_at: None,
            lane_id: "l".into(),
            team_id: "t".into(),
            project_id: Some("p1".into()),
            parent_issue_id: None,
            assignee_id: None,
            creator_id: None,
            remote_id: None,
            created_at: ts(created),
            updated_at: ts(created),
        }
    }

    #[test]
    fn empty_project_has_no_data() {
        let c = compute(&project(None, None), &[], d("2026-02-01"));
        assert!(c.snapshots.is_empty());
        assert!(!c.behind);
    }

    #[test]
    fn no_dates_has_no_expected_line() {
        let issues = [issue("2026-01-01", None, None)];
        let c = compute(&project(None, None), &issues, d("2026-01-05"));
        assert_eq!(c.snapshots.len(), 5);
        assert!(c.expected.is_none());
        assert!(!c.behind);
        assert_eq!(c.snapshots[4].scope, 1);
    }

    #[test]
    fn all_complete_is_not_behind() {
        let issues = [
            issue("2026-01-01", Some("2026-01-02"), Some("2026-01-03")),
            issue("2026-01-01", Some("2026-01-02"), Some("2026-01-04")),
        ];
        let c = compute(
            &project(Some("2026-01-01"), Some("2026-01-11")),
            &issues,
            d("2026-01-10"),
        );
        assert!(!c.behind);
        let last = c.snapshots.last().unwrap();
        assert_eq!((last.scope, last.started, last.completed), (2, 2, 2));
        assert_eq!(c.expected.as_ref().unwrap().len(), c.snapshots.len());
    }

    #[test]
    fn past_due_incomplete_is_behind() {
        let issues = [
            issue("2026-01-01", None, None),
            issue("2026-01-01", None, Some("2026-01-02")),
        ];
        let c = compute(
            &project(Some("2026-01-01"), Some("2026-01-11")),
            &issues,
            d("2026-02-01"),
        );
        assert!(c.behind);
        let exp = c.expected.unwrap();
        assert!((exp.last().unwrap() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn stale_synced_flag_does_not_override_local_answer() {
        // Rails said "behind" at the last pull; since then the work got done.
        let mut p = project(Some("2026-01-01"), Some("2026-01-11"));
        p.behind_schedule = true;
        let issues = [
            issue("2026-01-01", Some("2026-01-02"), Some("2026-01-03")),
            issue("2026-01-01", None, None),
        ];
        let today = d("2026-01-04"); // 3/10 elapsed -> expect 1 of 2 done
        assert!(!compute(&p, &issues, today).behind);
        assert!(!behind_schedule(&p, &issues, today));
    }

    #[test]
    fn synced_flag_is_fallback_without_local_issues() {
        let mut p = project(Some("2026-01-01"), Some("2026-01-11"));
        p.behind_schedule = true;
        assert!(behind_schedule(&p, &[], d("2026-01-04")));
    }

    #[test]
    fn samples_are_capped() {
        let issues = [issue("2025-01-01", None, None)];
        let c = compute(&project(None, None), &issues, d("2026-01-01"));
        assert!(c.snapshots.len() <= MAX_SAMPLES);
        assert_eq!(c.snapshots.last().unwrap().date, d("2026-01-01"));
    }

    #[test]
    fn monotone_never_overshoots() {
        let pts = [(0.0, 10.0), (1.0, 10.0), (2.0, 0.0), (3.0, 0.0)];
        let segs = monotone_controls(&pts);
        assert_eq!(segs.len(), 3);
        for (c1, c2) in &segs {
            assert!(c1.1 >= -1e-5 && c1.1 <= 10.0 + 1e-5);
            assert!(c2.1 >= -1e-5 && c2.1 <= 10.0 + 1e-5);
        }
        // flat segment stays flat
        assert_eq!(segs[0].0 .1, 10.0);
        assert_eq!(segs[0].1 .1, 10.0);
    }

    #[test]
    fn monotone_linear_is_linear() {
        let segs = monotone_controls(&[(0.0, 0.0), (3.0, 3.0), (6.0, 6.0)]);
        assert!((segs[0].0 .1 - 1.0).abs() < 1e-5);
        assert!((segs[0].1 .1 - 2.0).abs() < 1e-5);
        assert!(monotone_controls(&[(0.0, 1.0)]).is_empty());
    }

    #[test]
    fn nice_scale_matches_rails() {
        assert_eq!(nice_scale(17.0), (18.0, [0.0, 6.0, 12.0, 18.0]));
        assert_eq!(nice_scale(1.0).0, 3.0);
        assert_eq!(nice_scale(100.0).0, 120.0);
    }

    #[test]
    fn hover_index_snaps_to_nearest_sample() {
        assert_eq!(hover_index(10.0, 32.0, 100.0, 5), None);
        assert_eq!(hover_index(32.0, 32.0, 100.0, 5), Some(0));
        assert_eq!(hover_index(70.0, 32.0, 100.0, 5), Some(2));
        assert_eq!(hover_index(136.0, 32.0, 100.0, 5), Some(4));
        assert_eq!(hover_index(50.0, 32.0, 100.0, 1), Some(0));
    }

    #[test]
    fn axis_labels_include_ends_and_spread_evenly() {
        assert!(axis_label_indices(0, 5).is_empty());
        assert_eq!(axis_label_indices(1, 5), vec![0]);
        assert_eq!(axis_label_indices(2, 5), vec![0, 1]);
        assert_eq!(axis_label_indices(9, 5), vec![0, 2, 4, 6, 8]);
        assert_eq!(axis_label_indices(60, 2), vec![0, 59]);
        let idx = axis_label_indices(60, 6);
        assert_eq!((idx[0], *idx.last().unwrap(), idx.len()), (0, 59, 6));
    }

    #[test]
    fn today_position_interpolates_between_samples() {
        let snap = |s: &str| Snapshot {
            date: d(s),
            scope: 0,
            started: 0,
            completed: 0,
        };
        let snaps = [snap("2026-01-01"), snap("2026-01-05"), snap("2026-01-09")];
        assert_eq!(date_position(&snaps, d("2026-01-01")), Some(0.0));
        assert_eq!(date_position(&snaps, d("2026-01-03")), Some(0.5));
        assert_eq!(date_position(&snaps, d("2026-01-05")), Some(1.0));
        assert_eq!(date_position(&snaps, d("2026-01-09")), Some(2.0));
        assert_eq!(date_position(&snaps, d("2025-12-31")), None);
        assert_eq!(date_position(&snaps, d("2026-01-10")), None);
    }

    #[test]
    fn compute_records_today() {
        let issues = [issue("2026-01-01", None, None)];
        let c = compute(&project(None, Some("2026-01-20")), &issues, d("2026-01-05"));
        assert_eq!(c.today, Some(d("2026-01-05")));
    }

    #[test]
    fn spread_labels_separates_and_clamps() {
        let out = spread_labels(&[100.0, 101.0, 102.0], 20.0, 10.0, 200.0);
        assert!(out[1] - out[0] >= 19.99 && out[2] - out[1] >= 19.99);
        let out = spread_labels(&[195.0, 196.0], 20.0, 10.0, 200.0);
        assert!(out.iter().all(|v| *v <= 200.0 && *v >= 10.0));
        assert!(out[1] - out[0] >= 19.99);
    }
}
