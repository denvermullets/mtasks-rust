use std::sync::LazyLock;

use chrono::{DateTime, FixedOffset, Local, TimeZone, Utc};
use crate::claude::usage::reading::{Reading, UsageState, Window};
use iced::advanced::svg::Handle;
use iced::widget::{button, container, row, svg, tooltip};
use crate::views::text;
use iced::{Alignment, Border, Color, Element, Length, Theme};

use crate::app::Message;
use crate::theme as t;
use crate::views::util::format_age;

#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    pending_sync_count: i32,
    config_error: Option<&str>,
    last_sync_error: Option<&str>,
    sync_in_progress: bool,
    last_synced_at: Option<DateTime<Utc>>,
    token_configured: bool,
    inaccessible_teams: &[String],
    read_only: bool,
    usage: &UsageState,
    update_chip: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let status = sync_status(
        pending_sync_count,
        last_sync_error,
        sync_in_progress,
        last_synced_at,
        token_configured,
    );

    let now = Local::now();
    let mut bar = row![].spacing(16).push(usage_view(usage, now.timestamp_millis(), *now.offset()));

    if let Some(msg) = config_error {
        bar = bar.push(
            text(format!("\u{26A0} config: {}", msg))
                .size(12)
                .color(t::danger()),
        );
    }

    let bar = if read_only {
        bar.push(
            text("Read-only token \u{2014} edits are saved locally and will sync once a write token is set")
                .size(12)
                .color(t::warning()),
        )
    } else {
        bar
    };

    let bar = if inaccessible_teams.is_empty() {
        bar
    } else {
        bar.push(
            text(format!(
                "\u{26A0} No access to team: {} (checking\u{2026})",
                inaccessible_teams.join(", ")
            ))
            .size(12)
            .color(t::warning()),
        )
    };

    let bar = bar
        .push(update_chip)
        .push(sync_indicator(status, last_synced_at))
        .align_y(Alignment::Center);

    // On the window background under the panels, no box of its own.
    container(bar).padding([6, 14]).width(Length::Fill).into()
}

/// One rate-limit window as the bar words it.
#[derive(Debug, Clone, PartialEq)]
struct WindowText {
    label: &'static str,
    /// `42%`
    pct: String,
    /// `resets 3:40pm`, or `reset` once the time has passed.
    detail: String,
    /// Past its reset: shown muted until fresh numbers arrive.
    muted: bool,
}

/// The Usage line: plan label, then each window.
#[derive(Debug, Clone, PartialEq)]
struct UsageLine {
    plan: Option<String>,
    windows: Vec<WindowText>,
    /// `as of 2h ago`, when the numbers are over 15 minutes old.
    as_of: Option<String>,
}

/// Numbers older than this get the "as of" suffix.
const STALE_AFTER_SECS: i64 = 15 * 60;

/// "just now", "5m ago", "2h ago", "3d ago".
fn format_ago(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// "3:40pm" for a reset later today, "Tue 7:20pm" for another day; `:00` is
/// dropped from whole hours ("4pm"). `off` is the local timezone offset.
fn format_reset(resets_at: i64, now: i64, off: FixedOffset) -> String {
    let Some(at) = off.timestamp_opt(resets_at, 0).single() else {
        return String::new();
    };
    let time = if chrono::Timelike::minute(&at) == 0 {
        at.format("%-I%P").to_string()
    } else {
        at.format("%-I:%M%P").to_string()
    };
    let today = off.timestamp_opt(now, 0).single().map(|n| n.date_naive());
    if Some(at.date_naive()) == today {
        time
    } else {
        format!("{} {}", at.format("%a"), time)
    }
}

fn window_text(label: &'static str, w: &Window, now: i64, off: FixedOffset) -> WindowText {
    if w.resets_at.is_some_and(|at| at <= now) {
        return WindowText { label, pct: "0%".to_string(), detail: "reset".to_string(), muted: true };
    }
    let detail = match w.resets_at {
        Some(at) => format!("resets {}", format_reset(at, now, off)),
        None => String::new(),
    };
    WindowText { label, pct: format!("{}%", w.used_percentage.round() as i64), detail, muted: false }
}

fn usage_line(plan: Option<&str>, reading: &Reading, now_ms: i64, off: FixedOffset) -> UsageLine {
    let now = now_ms / 1000;
    let windows = [("5h", reading.five_hour), ("Week", reading.seven_day)]
        .into_iter()
        .filter_map(|(label, w)| w.map(|w| window_text(label, &w, now, off)))
        .collect();
    let age = now - reading.read_at_ms / 1000;
    let as_of = (age > STALE_AFTER_SECS).then(|| format!("as of {}", format_ago(age)));
    UsageLine { plan: plan.map(str::to_string), windows, as_of }
}

/// The next moment (epoch ms, after `now_ms`) the bar's text changes by
/// itself: the reading turning stale, or a window passing its reset. `None`
/// when nothing will change without new data. The app sleeps once until
/// then instead of ticking.
pub fn next_text_change_ms(state: &UsageState, now_ms: i64) -> Option<i64> {
    let UsageState::Reading { reading, .. } = state else { return None };
    let stale_at = (reading.read_at_ms.div_euclid(1000) + STALE_AFTER_SECS + 1) * 1000;
    let resets = [reading.five_hour, reading.seven_day].into_iter().flatten().filter_map(|w| w.resets_at).map(|s| s * 1000);
    std::iter::once(stale_at).chain(resets).filter(|&t| t > now_ms).min()
}

/// "in 47m", "in 2h 13m", "in 3d 4h".
fn format_countdown(secs: i64) -> String {
    let mins = secs.max(0) / 60;
    if mins < 1 {
        "in <1m".to_string()
    } else if mins < 60 {
        format!("in {mins}m")
    } else if mins < 24 * 60 {
        format!("in {}h {}m", mins / 60, mins % 60)
    } else {
        format!("in {}d {}h", mins / (24 * 60), (mins / 60) % 24)
    }
}

/// One window's block in the hover card.
#[derive(Debug, Clone, PartialEq)]
struct TipWindow {
    title: &'static str,
    pct: String,
    /// 0.0..=1.0, what the meter fills to.
    fill: f32,
    when: String,
    muted: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct UsageTip {
    windows: Vec<TipWindow>,
    as_of: String,
}

fn usage_tip(reading: &Reading, now_ms: i64, off: FixedOffset) -> UsageTip {
    let now = now_ms / 1000;
    let windows = [("5-hour window", reading.five_hour), ("Weekly window", reading.seven_day)]
        .into_iter()
        .filter_map(|(title, w)| {
            let w = w?;
            let past = w.resets_at.filter(|&at| at <= now);
            let (pct, fill, muted) = match past {
                Some(_) => (0.0, 0.0, true),
                None => (w.used_percentage, (w.used_percentage / 100.0).clamp(0.0, 1.0) as f32, false),
            };
            let when = match (w.resets_at, past) {
                (Some(at), Some(_)) => {
                    format!("Reset {} \u{00B7} waiting for fresh numbers", format_ago(now - at))
                }
                (Some(at), None) => {
                    format!("Resets {} \u{00B7} {}", format_reset(at, now, off), format_countdown(at - now))
                }
                (None, _) => String::new(),
            };
            Some(TipWindow { title, pct: format!("{}%", pct.round() as i64), fill, when, muted })
        })
        .collect();
    let as_of = format!("As of {} \u{00B7} from Claude's status line", format_ago(now - reading.read_at_ms / 1000));
    UsageTip { windows, as_of }
}

fn meter<'a>(fill: f32, width: f32, muted: bool) -> Element<'a, Message> {
    let color = if muted { t::text_faint() } else { t::accent() };
    let filled = if fill > 0.0 { (width * fill).max(2.0) } else { 0.0 };
    let bar = container(iced::widget::Space::new().width(Length::Fixed(filled)).height(Length::Fixed(5.0))).style(
        move |_th: &Theme| container::Style {
            background: Some(iced::Background::Color(color)),
            border: Border { radius: 2.5.into(), ..Default::default() },
            ..Default::default()
        },
    );
    container(bar)
        .width(Length::Fixed(width))
        .height(Length::Fixed(5.0))
        .style(|_th: &Theme| container::Style {
            background: Some(iced::Background::Color(t::border())),
            border: Border { radius: 2.5.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
}

fn usage_tip_view<'a>(tip: UsageTip) -> Element<'a, Message> {
    let mut col = iced::widget::column![].spacing(10).width(Length::Fixed(260.0));
    for w in tip.windows {
        let pct_color = if w.muted { t::text_faint() } else { t::text_strong() };
        col = col.push(
            iced::widget::column![
                row![
                    text(w.title).size(TEXT_SIZE).color(t::text_strong()).width(Length::Fill),
                    text(w.pct).size(TEXT_SIZE).font(crate::fonts::code()).color(pct_color),
                ],
                meter(w.fill, 240.0, w.muted),
                text(w.when).size(TEXT_SIZE).color(t::text_muted()),
            ]
            .spacing(4),
        );
    }
    col = col.push(text(tip.as_of).size(11).color(t::text_faint()));
    container(col)
        .padding(10)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Background::Color(t::bg_menu())),
            border: Border { color: t::border(), width: 1.0, radius: 6.0.into() },
            ..Default::default()
        })
        .into()
}

/// The line when there are no numbers to show.
fn empty_text(usage: &UsageState) -> Option<&'static str> {
    match usage {
        UsageState::NotSetUp => Some("Claude Usage isn't set up"),
        UsageState::Waiting => Some("Usage appears after Claude's next reply"),
        UsageState::NoPlan => Some("No plan usage"),
        UsageState::Reading { .. } => None,
    }
}

fn usage_view<'a>(usage: &UsageState, now_ms: i64, off: FixedOffset) -> Element<'a, Message> {
    let sep = || text("\u{2502}").size(TEXT_SIZE).color(t::text_faint());
    let mut line = row![].spacing(8).align_y(Alignment::Center);
    match usage {
        UsageState::Reading { plan, reading } => {
            let l = usage_line(plan.as_deref(), reading, now_ms, off);
            let mut first = true;
            if let Some(p) = l.plan {
                line = line.push(text(p).size(TEXT_SIZE).color(t::text_primary()));
                first = false;
            }
            for w in l.windows {
                if !first {
                    line = line.push(sep());
                }
                first = false;
                let pct_color = if w.muted { t::text_muted() } else { t::text_primary() };
                line = line.push(
                    row![
                        text(w.label).size(TEXT_SIZE).color(t::text_muted()),
                        text(w.pct).size(TEXT_SIZE).font(crate::fonts::code()).color(pct_color),
                        text(format!("\u{00B7} {}", w.detail)).size(TEXT_SIZE).color(t::text_muted()),
                    ]
                    .spacing(4),
                );
            }
            if let Some(as_of) = l.as_of {
                line = line.push(text(format!("\u{00B7} {as_of}")).size(TEXT_SIZE).color(t::text_faint()));
            }
        }
        _ => {
            if let Some(msg) = empty_text(usage) {
                line = line.push(text(msg).size(TEXT_SIZE).color(t::text_muted()));
            }
            if matches!(usage, UsageState::NotSetUp) {
                line = line.push(
                    button(text("Set up Usage").size(TEXT_SIZE))
                        .on_press(Message::SettingsUsageSetUp)
                        .padding([2, 8])
                        .style(|_th: &Theme, s| button::Style {
                            background: Some(iced::Background::Color(t::accent_fill(s))),
                            text_color: t::on_accent(s),
                            border: Border { radius: 4.0.into(), ..Default::default() },
                            ..Default::default()
                        }),
                );
            }
        }
    }
    let line: Element<'a, Message> = match usage {
        UsageState::Reading { reading, .. } => tooltip(
            line,
            usage_tip_view(usage_tip(reading, now_ms, off)),
            tooltip::Position::Top,
        )
        .gap(8)
        .into(),
        _ => line.into(),
    };
    container(line).width(Length::Fill).into()
}

const TEXT_SIZE: f32 = 12.0;
const ICON_SIZE: f32 = 14.0;
/// The time slot holds `34s ago`-style labels: 7 characters of mono text.
const TIME_CHARS: f32 = 7.0;
/// A mono glyph's advance as a fraction of the font size. The bundled mono
/// families sit at 0.6; the margin keeps a slightly wider face from clipping.
const MONO_ADVANCE_EM: f32 = 0.62;

// Heroicons (outline), as elsewhere in the app; tinted at draw time.
const ICON_ARROW_PATH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" stroke-width="2" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" d="M16.023 9.348h4.992v-.001M2.985 19.644v-4.992m0 0h4.992m-4.993 0 3.181 3.183a8.25 8.25 0 0 0 13.803-3.7M4.031 9.865a8.25 8.25 0 0 1 13.803-3.7l3.181 3.182m0-4.991v4.99"/></svg>"##;
const ICON_CHECK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" stroke-width="2" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" d="m4.5 12.75 6 6 9-13.5"/></svg>"##;
const ICON_WARNING: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="#000" stroke-width="2" viewBox="0 0 24 24"><path stroke-linecap="round" stroke-linejoin="round" d="M12 9v3.75m-9.303 3.376c-.866 1.5.217 3.374 1.948 3.374h14.71c1.73 0 2.813-1.874 1.948-3.374L13.949 3.378c-.866-1.5-3.032-1.5-3.898 0L2.697 16.126ZM12 15.75h.007v.008H12v-.008Z"/></svg>"##;

static ARROW_PATH: LazyLock<Handle> = LazyLock::new(|| Handle::from_memory(ICON_ARROW_PATH.as_bytes()));
static CHECK: LazyLock<Handle> = LazyLock::new(|| Handle::from_memory(ICON_CHECK.as_bytes()));
static WARNING: LazyLock<Handle> = LazyLock::new(|| Handle::from_memory(ICON_WARNING.as_bytes()));

/// Which icon the sync indicator shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncIcon {
    /// Spinning arrows.
    Syncing,
    /// Check mark.
    Synced,
    /// Still arrows: nothing has synced yet.
    NotYet,
    /// Warning triangle: failed, offline or paused.
    Warning,
}

/// The sync indicator's icon, its tint, and the full status shown on hover.
#[derive(Debug, Clone, PartialEq)]
struct SyncStatus {
    icon: SyncIcon,
    color: Color,
    detail: String,
}

fn sync_status(
    pending_sync_count: i32,
    last_sync_error: Option<&str>,
    sync_in_progress: bool,
    last_synced_at: Option<DateTime<Utc>>,
    token_configured: bool,
) -> SyncStatus {
    let pending = |base: String| {
        if pending_sync_count > 0 {
            format!("{base} \u{00B7} {pending_sync_count} pending")
        } else {
            base
        }
    };
    let status = |icon, color, detail| SyncStatus { icon, color, detail };
    if let Some(err) = last_sync_error {
        // Transient network failures are non-fatal (sync retries) — surface them
        // as an amber warning rather than a hard red error.
        if err.contains("network") {
            status(SyncIcon::Warning, t::warning(), pending(format!("Sync warning: {err}")))
        } else {
            status(SyncIcon::Warning, t::danger(), pending(format!("Sync error: {err}")))
        }
    } else if sync_in_progress {
        status(SyncIcon::Syncing, t::text_muted(), pending("Syncing\u{2026}".to_string()))
    } else if !token_configured {
        status(
            SyncIcon::Warning,
            t::text_muted(),
            "Sync paused \u{2014} set API token".to_string(),
        )
    } else if let Some(at) = last_synced_at {
        status(SyncIcon::Synced, t::text_muted(), pending(format!("Synced {}", format_age(at))))
    } else {
        status(SyncIcon::NotYet, t::text_muted(), pending("Not synced yet".to_string()))
    }
}

fn icon<'a>(handle: &Handle, color: Color) -> Element<'a, Message> {
    svg(handle.clone())
        .width(Length::Fixed(ICON_SIZE))
        .height(Length::Fixed(ICON_SIZE))
        .style(move |_theme: &Theme, _status| svg::Style { color: Some(color) })
        .into()
}

/// The icon, then the time since the last sync in mono at a fixed width, so
/// nothing to its left moves as the time ticks or the state changes. Hovering
/// shows the full status (the error reason, pending count).
fn sync_indicator<'a>(status: SyncStatus, last_synced_at: Option<DateTime<Utc>>) -> Element<'a, Message> {
    let glyph = match status.icon {
        SyncIcon::Syncing => crate::views::spinner::spinner(ARROW_PATH.clone(), ICON_SIZE, status.color).into(),
        SyncIcon::Synced => icon(&CHECK, status.color),
        SyncIcon::NotYet => icon(&ARROW_PATH, status.color),
        SyncIcon::Warning => icon(&WARNING, status.color),
    };
    let age = last_synced_at.map(format_age).unwrap_or_default();
    let time = text(age)
        .size(TEXT_SIZE)
        .font(crate::fonts::code())
        .color(t::text_muted())
        .wrapping(text::Wrapping::None)
        .width(Length::Fixed(TIME_CHARS * MONO_ADVANCE_EM * TEXT_SIZE));
    let content = row![glyph, time].spacing(6).align_y(Alignment::Center);
    tooltip(
        content,
        container(text(status.detail).size(TEXT_SIZE).color(t::text_strong()))
            .padding([4, 8])
            .style(|_theme: &Theme| container::Style {
                background: Some(iced::Background::Color(t::bg_menu())),
                border: Border { color: t::border(), width: 1.0, radius: 4.0.into() },
                ..Default::default()
            }),
        tooltip::Position::Top,
    )
    .gap(6)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(err: Option<&str>, syncing: bool, at: bool, token: bool, pending: i32) -> SyncStatus {
        let at = at.then(|| Utc::now() - chrono::Duration::seconds(34));
        sync_status(pending, err, syncing, at, token)
    }

    #[test]
    fn each_sync_state_picks_its_icon() {
        assert_eq!(status(None, true, true, true, 0).icon, SyncIcon::Syncing);
        assert_eq!(status(None, false, true, true, 0).icon, SyncIcon::Synced);
        assert_eq!(status(None, false, false, true, 0).icon, SyncIcon::NotYet);
        assert_eq!(status(Some("boom"), false, true, true, 0).icon, SyncIcon::Warning);
        assert_eq!(status(None, false, true, false, 0).icon, SyncIcon::Warning);
    }

    #[test]
    fn the_hover_carries_the_reason_and_pending_count() {
        let failed = status(Some("network unreachable"), false, true, true, 2);
        assert_eq!(failed.detail, "Sync warning: network unreachable \u{00B7} 2 pending");
        assert_eq!(failed.color, t::warning());
        assert_eq!(status(Some("401"), false, true, true, 0).color, t::danger());
        assert_eq!(status(None, false, true, true, 3).detail, "Synced 34s ago \u{00B7} 3 pending");
        assert_eq!(status(None, false, true, false, 0).detail, "Sync paused \u{2014} set API token");
    }

    #[test]
    fn the_time_slot_fits_seven_mono_characters() {
        assert!(TIME_CHARS * MONO_ADVANCE_EM >= 7.0 * 0.6);
    }

    fn off() -> FixedOffset {
        FixedOffset::west_opt(5 * 3600).unwrap()
    }

    /// Epoch seconds for a local wall-clock time at UTC-5.
    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        off().with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp()
    }

    // 2026-12-08 is a Tuesday.
    fn now() -> i64 {
        at(2026, 12, 6, 13, 0)
    }

    fn win(pct: f64, resets_at: i64) -> Window {
        Window { used_percentage: pct, resets_at: Some(resets_at) }
    }

    fn reading(read_age_secs: i64, five_resets: i64) -> Reading {
        Reading {
            five_hour: Some(win(88.0, five_resets)),
            seven_day: Some(win(13.0, at(2026, 12, 8, 19, 20))),
            context_window_size: None,
            read_at_ms: (now() - read_age_secs) * 1000,
        }
    }

    fn line(r: &Reading) -> UsageLine {
        usage_line(None, r, now() * 1000, off())
    }

    fn state(read_age_secs: i64, five_resets: i64) -> UsageState {
        UsageState::Reading { plan: None, reading: reading(read_age_secs, five_resets) }
    }

    #[test]
    fn the_bar_wakes_at_the_earliest_of_going_stale_and_a_reset() {
        let now_ms = now() * 1000;
        // Stale in 10 minutes + 1s; the 5h window resets in 2h; the week later.
        let s = state(5 * 60, now() + 2 * 3600);
        assert_eq!(next_text_change_ms(&s, now_ms), Some(now_ms + (10 * 60 + 1) * 1000));
        // A reset before the stale moment wins.
        let s = state(5 * 60, now() + 60);
        assert_eq!(next_text_change_ms(&s, now_ms), Some(now_ms + 60_000));
    }

    #[test]
    fn already_stale_and_reset_leaves_nothing_to_wake_for() {
        let now_ms = now() * 1000;
        let mut s = state(3600, now() - 10);
        if let UsageState::Reading { reading, .. } = &mut s {
            reading.seven_day = None;
        }
        assert_eq!(next_text_change_ms(&s, now_ms), None);
        assert_eq!(next_text_change_ms(&UsageState::Waiting, now_ms), None);
    }

    #[test]
    fn numbers_over_fifteen_minutes_old_get_an_as_of_suffix() {
        let later = at(2026, 12, 6, 15, 40);
        assert_eq!(line(&reading(15 * 60, later)).as_of, None);
        assert_eq!(line(&reading(15 * 60 + 1, later)).as_of.as_deref(), Some("as of 15m ago"));
        assert_eq!(line(&reading(2 * 3600 + 120, later)).as_of.as_deref(), Some("as of 2h ago"));
        assert_eq!(line(&reading(3 * 86_400, later)).as_of.as_deref(), Some("as of 3d ago"));
    }

    #[test]
    fn a_window_past_its_reset_reads_zero_percent_reset_and_muted() {
        let l = line(&reading(60, at(2026, 12, 6, 12, 35)));
        let five = &l.windows[0];
        assert_eq!((five.pct.as_str(), five.detail.as_str(), five.muted), ("0%", "reset", true));
        // The other window is untouched.
        assert_eq!((l.windows[1].pct.as_str(), l.windows[1].muted), ("13%", false));
    }

    #[test]
    fn fresh_numbers_clear_both() {
        let l = line(&reading(30, at(2026, 12, 6, 15, 40)));
        assert_eq!(l.as_of, None);
        assert_eq!((l.windows[0].pct.as_str(), l.windows[0].muted), ("88%", false));
    }

    #[test]
    fn countdowns_read_in_minutes_hours_and_days() {
        assert_eq!(format_countdown(30), "in <1m");
        assert_eq!(format_countdown(47 * 60), "in 47m");
        assert_eq!(format_countdown(2 * 3600 + 13 * 60), "in 2h 13m");
        assert_eq!(format_countdown(3 * 86_400 + 4 * 3600), "in 3d 4h");
    }

    #[test]
    fn the_tooltip_has_a_block_per_window_and_the_as_of_line() {
        let tip = usage_tip(&reading(120, at(2026, 12, 6, 15, 13)), now() * 1000, off());
        assert_eq!(tip.as_of, "As of 2m ago \u{00B7} from Claude's status line");
        assert_eq!(tip.windows.len(), 2);
        assert_eq!(tip.windows[0].title, "5-hour window");
        assert_eq!(tip.windows[0].pct, "88%");
        assert_eq!(tip.windows[0].fill, 0.88);
        assert_eq!(tip.windows[0].when, "Resets 3:13pm \u{00B7} in 2h 13m");
        assert_eq!(tip.windows[1].when, "Resets Tue 7:20pm \u{00B7} in 2d 6h");
    }

    #[test]
    fn a_reset_window_in_the_tooltip_is_empty_and_says_so() {
        let tip = usage_tip(&reading(120, at(2026, 12, 6, 12, 35)), now() * 1000, off());
        let w = &tip.windows[0];
        assert_eq!((w.pct.as_str(), w.fill, w.muted), ("0%", 0.0, true));
        assert_eq!(w.when, "Reset 25m ago \u{00B7} waiting for fresh numbers");
    }

    #[test]
    fn each_empty_state_has_its_line() {
        assert_eq!(empty_text(&UsageState::NotSetUp), Some("Claude Usage isn't set up"));
        assert_eq!(empty_text(&UsageState::Waiting), Some("Usage appears after Claude's next reply"));
        assert_eq!(empty_text(&UsageState::NoPlan), Some("No plan usage"));
    }

    #[test]
    fn a_same_day_reset_is_a_clock_time() {
        assert_eq!(format_reset(at(2026, 12, 6, 15, 40), now(), off()), "3:40pm");
    }

    #[test]
    fn another_day_adds_the_weekday() {
        assert_eq!(format_reset(at(2026, 12, 8, 19, 20), now(), off()), "Tue 7:20pm");
    }

    #[test]
    fn whole_hours_drop_the_zero_minutes() {
        assert_eq!(format_reset(at(2026, 12, 6, 16, 0), now(), off()), "4pm");
        assert_eq!(format_reset(at(2026, 12, 8, 0, 0), now(), off()), "Tue 12am");
        assert_eq!(format_reset(at(2026, 12, 6, 15, 5), now(), off()), "3:05pm");
    }

    #[test]
    fn a_normal_reading_reads_plan_then_both_windows() {
        let reading = Reading {
            five_hour: Some(win(42.4, at(2026, 12, 6, 15, 40))),
            seven_day: Some(win(13.0, at(2026, 12, 8, 19, 20))),
            context_window_size: None,
            read_at_ms: now() * 1000,
        };
        let l = usage_line(Some("Max 20x"), &reading, now() * 1000, off());
        assert_eq!(l.plan.as_deref(), Some("Max 20x"));
        let got: Vec<_> = l.windows.iter().map(|w| format!("{} {} {}", w.label, w.pct, w.detail)).collect();
        assert_eq!(got, ["5h 42% resets 3:40pm", "Week 13% resets Tue 7:20pm"]);
    }
}
