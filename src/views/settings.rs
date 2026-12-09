use iced::widget::{button, column, container, pick_list, row, slider, Space};
use iced::{Alignment, Border, Element, Length, Theme};

use crate::theme::{radius, space, type_scale};
use crate::views::{checkbox, form_page, text, util};

use crate::app::Message;
use crate::config::Config;
use crate::fonts;
use crate::theme as t;
use crate::window_effects;

/// The settings form's text fields in Tab order: base URL, then token.
pub const TAB_ORDER: [&str; 2] = ["settings-base-url", "settings-token"];

/// The Settings page's sections, in nav order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Terminal,
    Notifications,
    Devices,
    Connection,
    /// Pair a phone (JRST-854).
    Phone,
    Usage,
    Updates,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 8] = [
        SettingsSection::Appearance,
        SettingsSection::Terminal,
        SettingsSection::Notifications,
        SettingsSection::Devices,
        SettingsSection::Connection,
        SettingsSection::Phone,
        SettingsSection::Usage,
        SettingsSection::Updates,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::Appearance => "Appearance",
            SettingsSection::Terminal => "Terminal",
            SettingsSection::Notifications => "Notifications",
            SettingsSection::Devices => "Devices",
            SettingsSection::Connection => "Connection",
            SettingsSection::Phone => "Pair a phone",
            SettingsSection::Usage => "Usage",
            SettingsSection::Updates => "Updates",
        }
    }

    /// The line under the section's title.
    fn blurb(self) -> &'static str {
        match self {
            SettingsSection::Appearance => "Theme, fonts and the window. Changes apply as you make them.",
            SettingsSection::Terminal => "The Terminal panel's font, and whether Terminals keep running when you quit.",
            SettingsSection::Notifications => "How JAIT tells you about new notifications.",
            SettingsSection::Devices => "Phones paired with this Mac's Terminal Host.",
            SettingsSection::Connection => {
                "The JAIT server this app syncs with. Save to apply a new URL or token."
            }
            SettingsSection::Phone => "Connect JAIT on your phone to this Mac's Terminals over Tailscale.",
            SettingsSection::Usage => "Show your Claude plan Usage, taken from Claude Code's status line.",
            SettingsSection::Updates => "This install's version and how it updates.",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsFormState {
    /// The section the page shows.
    pub section: SettingsSection,
    pub api_base_url: String,
    pub api_token: String,
    pub theme: t::ThemeChoice,
    pub font: fonts::FontChoice,
    pub terminal_font: fonts::FontChoice,
    pub terminal_size: u16,
    /// Settings -> Terminal: the Login Item reads on (macOS's word, or the saved answer).
    pub background_on: bool,
    /// The Terminal Host is connected: Stop all Terminals can run.
    pub host_up: bool,
    pub native_notifications: bool,
    pub sidebar_side: crate::window_arrangement::SidebarSide,
    /// Window opacity in percent.
    pub window_opacity: u8,
    /// Background blur radius.
    pub window_blur: u8,
    pub status: Option<String>,
    pub testing: bool,
    /// Explains why Check for updates did nothing (dev builds).
    pub update_note: Option<String>,
    /// Whether the Usage script is installed in Claude's settings.
    pub usage_set_up: bool,
    /// The last Set up / Remove outcome, shown under the Usage rows.
    pub usage_status: Option<String>,
    /// The Host's Paired devices (JRST-856); `None` until the Host answers.
    pub devices: Option<Vec<jait_proto::control::DeviceInfo>>,
}

impl SettingsFormState {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            section: SettingsSection::default(),
            api_base_url: cfg.api_base_url.clone(),
            api_token: cfg.api_token.clone().unwrap_or_default(),
            theme: t::choice_for_key(&cfg.theme),
            font: fonts::choice_for_key(&cfg.font),
            terminal_font: fonts::terminal_choice_for_key(&cfg.terminal_font),
            terminal_size: fonts::clamp_terminal_size(cfg.terminal_font_size).round() as u16,
            background_on: cfg.terminal_background == Some(true),
            host_up: false,
            native_notifications: cfg.native_notifications,
            sidebar_side: cfg.sidebar_side,
            window_opacity: cfg.window_opacity.clamp(t::MIN_WINDOW_OPACITY, 100),
            window_blur: cfg.window_blur.min(window_effects::MAX_BLUR_RADIUS),
            status: None,
            testing: false,
            update_note: None,
            usage_set_up: false,
            usage_status: None,
            devices: None,
        }
    }
}

/// The Settings page (its own Tab), laid out like the web's: a nav of
/// sections on the left, the picked section's card on the right. Everything
/// but the connection applies as it changes; the connection saves with its
/// own button.
pub fn view<'a>(
    form: &'a SettingsFormState,
    updates: &UpdatesInfo,
    ctx: &crate::views::body::BodyCtx<'a>,
) -> Element<'a, Message> {
    let section = form.section;
    let rows = match section {
        SettingsSection::Appearance => appearance_rows(form),
        SettingsSection::Terminal => terminal_rows(form),
        SettingsSection::Notifications => notification_rows(form),
        SettingsSection::Devices => device_rows(form, chrono::Utc::now().timestamp()),
        SettingsSection::Connection => connection_rows(form),
        SettingsSection::Phone => phone_rows(),
        SettingsSection::Usage => usage_rows(form),
        SettingsSection::Updates => updates_rows(updates, form.update_note.as_deref(), ctx),
    };
    let page = row![]
        .spacing(space::S12)
        .align_y(Alignment::Start)
        .push(nav(section))
        .push(section_card(section, rows));
    form_page::centered(page, NAV_WIDTH + space::S12 + form_page::WIDTH_3XL)
}

/// Width of the section nav.
const NAV_WIDTH: f32 = 200.0;

/// The left nav: one row per section, the picked one filled.
fn nav<'a>(current: SettingsSection) -> Element<'a, Message> {
    let mut col = column![].spacing(space::S1).width(Length::Fixed(NAV_WIDTH));
    for section in SettingsSection::ALL {
        let active = section == current;
        col = col.push(
            button(text(section.label()).size(type_scale::SM))
                .on_press(Message::SettingsSectionSelected(section))
                .padding([space::S2, space::S3])
                .width(Length::Fill)
                .style(move |_theme: &Theme, status| {
                    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
                    button::Style {
                        background: (active || hovered)
                            .then(|| iced::Background::Color(t::bg_card_focused())),
                        text_color: if active || hovered { t::text_strong() } else { t::text_secondary() },
                        border: Border { radius: radius::MD.into(), ..Default::default() },
                        ..Default::default()
                    }
                }),
        );
    }
    col.into()
}

/// The picked section: its title and blurb, then its rows split by rules.
fn section_card<'a>(section: SettingsSection, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut body = column![];
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            body = body.push(form_page::rule());
        }
        body = body.push(container(r).padding([space::S4, 0.0]).width(Length::Fill));
    }
    let head = column![]
        .spacing(space::S1_5)
        .push(text(section.label()).size(type_scale::XL).color(t::text_strong()))
        .push(text(section.blurb()).size(type_scale::SM).color(t::text_muted()));
    container(column![].spacing(space::S4).push(head).push(body))
        .padding([space::S6, space::S8])
        .width(Length::Fill)
        .style(card_style)
        .into()
}

fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(iced::Background::Color(t::bg_secondary())),
        border: Border { color: t::border(), width: 1.0, radius: radius::LG.into() },
        ..Default::default()
    }
}

/// Width of the label column on the left of each row.
const LABEL_WIDTH: f32 = 220.0;

/// One row: the label (and a hint under it) on the left, `control` filling
/// the rest.
fn setting_row<'a>(
    label: &'static str,
    hint: Option<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut left = column![]
        .spacing(space::S0_5)
        .width(Length::Fixed(LABEL_WIDTH))
        .push(text(label).size(type_scale::SM).color(t::text_body()));
    if let Some(hint) = hint {
        left = left.push(text(hint).size(type_scale::XS).color(t::text_muted()));
    }
    row![]
        .spacing(space::S4)
        .align_y(Alignment::Center)
        .push(left)
        .push(container(control).width(Length::Fill))
        .into()
}

/// A boolean setting: its name and what it does on the left, the checkbox
/// against the right edge.
fn toggle_row<'a>(
    label: &'static str,
    hint: &'static str,
    checked: bool,
    on_toggle: fn(bool) -> Message,
) -> Element<'a, Message> {
    setting_row(
        label,
        Some(hint.into()),
        container(checkbox(checked).on_toggle(on_toggle).size(16)).align_right(Length::Fill),
    )
}

/// A row whose value is read-only text on the right.
fn value_row<'a>(label: &'static str, value: String) -> Element<'a, Message> {
    setting_row(
        label,
        None,
        container(text(value).size(type_scale::SM).color(t::text_secondary()))
            .align_right(Length::Fill),
    )
}

/// A pick list in the app's control style.
fn picker<'a, T>(
    options: Vec<T>,
    selected: T,
    on_select: fn(T) -> Message,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
{
    pick_list(options, Some(selected), on_select)
        .padding(CONTROL_PADDING)
        .text_size(type_scale::SM)
        .width(Length::Fill)
        .style(|theme: &Theme, status| pick_list::Style {
            background: iced::Background::Color(t::bg_primary()),
            ..util::sidebar_pick_list_style(theme, status)
        })
        .menu_style(util::sidebar_menu_style)
        .into()
}

/// Padding of every control on the page (inputs, pick lists, buttons).
const CONTROL_PADDING: [f32; 2] = [space::S2, space::S3];

/// The page's main action: the forms' submit button (accent outline, filled
/// on hover, `radius::MD`), as on the web's settings page.
fn primary_button<'a>(label: &'static str, on_press: Message) -> button::Button<'a, Message> {
    form_page::submit_button(label, on_press).padding(CONTROL_PADDING)
}

/// A secondary action: the controls' fill and stroke, `radius::MD`.
fn secondary_button<'a>(label: String, on_press: Option<Message>) -> button::Button<'a, Message> {
    button(text(label).size(type_scale::SM))
        .on_press_maybe(on_press)
        .padding(CONTROL_PADDING)
        .style(|_theme: &Theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let disabled = matches!(status, button::Status::Disabled);
            button::Style {
                background: Some(iced::Background::Color(if hovered {
                    t::bg_card_focused()
                } else {
                    t::bg_primary()
                })),
                text_color: if disabled { t::text_muted() } else { t::text_body() },
                border: Border {
                    color: if hovered { t::text_muted() } else { t::border() },
                    width: 1.0,
                    radius: radius::MD.into(),
                },
                ..Default::default()
            }
        })
}

/// The status line under the connection: muted, or red for a failure.
fn status_text_el<'a>(status: Option<&str>) -> Element<'a, Message> {
    match status {
        Some(s) => {
            let color = if s.starts_with("Failed") || s.starts_with("Error") {
                t::danger()
            } else {
                t::text_muted()
            };
            text(s.to_string()).size(type_scale::XS).color(color).into()
        }
        None => Space::new().into(),
    }
}

fn connection_rows<'a>(form: &'a SettingsFormState) -> Vec<Element<'a, Message>> {
    let input = |key: &'static str, placeholder: &'static str, value: &'a str, on: fn(String) -> Message| {
        crate::undo_input::text_input(key, placeholder, value, on)
            .padding(CONTROL_PADDING)
            .size(type_scale::SM)
            .style(|theme: &Theme, status| iced::widget::text_input::Style {
                background: iced::Background::Color(t::bg_primary()),
                ..util::sidebar_input_style(theme, status)
            })
    };
    let actions = row![]
        .spacing(space::S2)
        .align_y(Alignment::Center)
        .push(container(status_text_el(form.status.as_deref())).width(Length::Fill))
        .push(secondary_button(
            if form.testing { "Testing…".into() } else { "Test connection".into() },
            (!form.testing).then_some(Message::TestConnection),
        ))
        .push(primary_button("Save", Message::SaveSettings));
    vec![
        setting_row(
            "API base URL",
            None,
            input(
                TAB_ORDER[0],
                "https://your-jait-instance.example.com",
                &form.api_base_url,
                Message::SettingsBaseUrlChanged,
            ),
        ),
        setting_row(
            "API token",
            Some("Sent as a Bearer token".into()),
            input(TAB_ORDER[1], "Bearer token", &form.api_token, Message::SettingsTokenChanged).secure(true),
        ),
        actions.into(),
    ]
}

/// Pair a phone (JRST-854): one row that opens the QR sheet.
fn phone_rows<'a>() -> Vec<Element<'a, Message>> {
    vec![
        setting_row(
            "Pair a phone",
            Some("Shows a QR code that lasts 5 minutes".into()),
            secondary_button("Pair a phone…".into(), Some(Message::PairPhoneOpen)),
        ),
        // JRAN-131: the Android app's own sign-in, not a Terminal Host pairing.
        setting_row(
            "Sign in a phone",
            Some("Shows a QR code that signs the JAIT phone app in as you; it lasts 5 minutes".into()),
            secondary_button("Sign in a phone…".into(), Some(Message::SignInPhoneOpen)),
        ),
    ]
}

fn appearance_rows<'a>(form: &'a SettingsFormState) -> Vec<Element<'a, Message>> {
    let blur_value = if form.window_blur == 0 {
        "Off".to_string()
    } else {
        form.window_blur.to_string()
    };
    let blur_hint = if form.window_opacity >= 100 {
        "Shows once opacity is below 100%"
    } else {
        "Blurs what's behind the window"
    };
    let slider_with_value = |s: iced::widget::Slider<'a, u8, Message>, value: String| {
        row![]
            .spacing(space::S3)
            .align_y(Alignment::Center)
            .push(s.width(Length::Fill))
            .push(
                container(text(value).size(type_scale::SM).color(t::text_secondary()))
                    .width(Length::Fixed(40.0))
                    .align_right(Length::Fixed(40.0)),
            )
    };
    vec![
        setting_row("Theme", None, picker(t::choices(), form.theme, Message::SettingsThemeChanged)),
        setting_row(
            "Font",
            Some("Applies after restart".into()),
            picker(fonts::choices(), form.font, Message::SettingsFontChanged),
        ),
        setting_row(
            "Sidebar side",
            None,
            picker(
                crate::window_arrangement::SidebarSide::ALL.to_vec(),
                form.sidebar_side,
                Message::SettingsSidebarSideChanged,
            ),
        ),
        setting_row(
            "Window opacity",
            None,
            slider_with_value(
                slider(t::MIN_WINDOW_OPACITY..=100, form.window_opacity, Message::SettingsWindowOpacityChanged)
                    .on_release(Message::SettingsWindowEffectsReleased),
                format!("{}%", form.window_opacity),
            ),
        ),
        setting_row(
            "Background blur",
            Some(blur_hint.into()),
            slider_with_value(
                slider(0..=window_effects::MAX_BLUR_RADIUS, form.window_blur, Message::SettingsWindowBlurChanged)
                    .on_release(Message::SettingsWindowEffectsReleased),
                blur_value,
            ),
        ),
    ]
}

fn terminal_rows<'a>(form: &'a SettingsFormState) -> Vec<Element<'a, Message>> {
    vec![
        setting_row(
            "Font",
            None,
            picker(fonts::terminal_choices(), form.terminal_font, Message::SettingsTerminalFontChanged),
        ),
        setting_row(
            "Font size",
            None,
            picker(fonts::TERMINAL_SIZES.to_vec(), form.terminal_size, Message::SettingsTerminalSizeChanged),
        ),
        toggle_row(
            "Keep Terminals running in the background",
            "Starts a small helper at login so Terminals survive quitting JAIT. Also in System Settings, Login Items.",
            form.background_on,
            Message::SettingsBackgroundToggled,
        ),
        setting_row(
            "Stop all Terminals",
            Some("Ends every open Terminal. The helper stays idle.".into()),
            container(secondary_button(
                "Stop all".into(),
                form.host_up.then_some(Message::SettingsStopAllTerminals),
            ))
            .align_right(Length::Fill),
        ),
    ]
}

/// Settings → Usage: whether the Usage script is installed, and the action.
/// The only places JAIT edits Claude's own settings are this section's
/// Set up and Remove.
fn usage_rows<'a>(form: &'a SettingsFormState) -> Vec<Element<'a, Message>> {
    let state = if form.usage_set_up { "Set up" } else { "Not set up" };
    let mut action = row![]
        .spacing(space::S3)
        .align_y(Alignment::Center)
        .push(container(status_text_el(form.usage_status.as_deref())).width(Length::Fill));
    action = if form.usage_set_up {
        action.push(secondary_button("Remove".into(), Some(Message::SettingsUsageRemove)))
    } else {
        action.push(secondary_button("Set up Usage".into(), Some(Message::SettingsUsageSetUp)))
    };
    vec![
        value_row("Usage", state.into()),
        text(
            "Set up Usage backs up ~/.claude/settings.json, then sets a small script as Claude Code's \
             status line. It keeps your plan's 5h and weekly numbers and passes everything on to the \
             status line you had before. Remove puts your previous setting back exactly and deletes the script.",
        )
        .size(type_scale::XS)
        .color(t::text_muted())
        .into(),
        action.into(),
    ]
}

fn notification_rows<'a>(form: &'a SettingsFormState) -> Vec<Element<'a, Message>> {
    vec![toggle_row(
        "Native notifications",
        "Show macOS notifications while the window is unfocused",
        form.native_notifications,
        Message::SettingsNativeNotificationsToggled,
    )]
}

/// Settings → Devices: one row per Paired device, or a hint when there are none.
fn device_rows<'a>(form: &'a SettingsFormState, now: i64) -> Vec<Element<'a, Message>> {
    use crate::host_client::devices::{last_seen_label, paired_label};
    let note = |msg: &'static str| -> Vec<Element<'a, Message>> {
        vec![text(msg).size(type_scale::SM).color(t::text_muted()).into()]
    };
    match form.devices.as_deref() {
        None => note("Waiting for the Terminal Host."),
        Some([]) => note("No phones paired yet. Use Pair a phone to add one."),
        Some(list) => list
            .iter()
            .map(|d| {
                let left = column![]
                    .spacing(space::S0_5)
                    .push(text(d.name.clone()).size(type_scale::SM).color(t::text_body()))
                    .push(text(d.login.clone()).size(type_scale::XS).color(t::text_muted()));
                let right = column![]
                    .spacing(space::S0_5)
                    .align_x(Alignment::End)
                    .push(
                        text(format!("Paired {}", paired_label(d.paired_at)))
                            .size(type_scale::XS)
                            .color(t::text_secondary()),
                    )
                    .push(
                        text(format!("Last seen {}", last_seen_label(now, d.last_seen)))
                            .size(type_scale::XS)
                            .color(t::text_muted()),
                    );
                row![
                    left,
                    iced::widget::space::horizontal(),
                    right,
                    secondary_button("Remove".into(), Some(Message::RemoveDevice(d.id.clone())))
                ]
                .spacing(space::S3)
                .align_y(Alignment::Center)
                .into()
            })
            .collect(),
    }
}

/// What Settings → Updates shows, read from the updater state.
pub struct UpdatesInfo {
    pub installed: semver::Version,
    pub view: crate::updater::machine::UpdaterView,
    /// A check or download is running: the Check button waits.
    pub busy: bool,
    /// "Check for updates automatically" is on.
    pub auto_check: bool,
}

/// The one line for the current step, with whether it is an error. None when
/// nothing is going on. Download progress only reaches here for manual checks
/// (the machine's view decides).
fn status_text(status: &crate::updater::machine::Status) -> Option<(String, bool)> {
    use crate::updater::machine::Status;
    match status {
        Status::Idle => None,
        Status::Checking => Some(("Checking…".into(), false)),
        Status::UpToDate => Some(("Up to date ✓".into(), false)),
        Status::Downloading { version, percent: 0 } => {
            Some((format!("Update available: {version}"), false))
        }
        Status::Downloading { version, percent } => {
            Some((format!("Update available: {version} (downloading {percent}%)"), false))
        }
        Status::Verifying { version } => Some((format!("Verifying {version}…"), false)),
        Status::Failed { message } => Some((format!("Failed: {message}"), true)),
    }
}

/// When the last check ran, in local time, or "Never".
fn last_check_label(last: Option<chrono::DateTime<chrono::Utc>>) -> String {
    match last {
        Some(at) => at
            .with_timezone(&chrono::Local)
            .format("%b %-d, %Y at %-I:%M %p")
            .to_string(),
        None => "Never".to_string(),
    }
}

/// Settings → Updates: the installed version, when the last check ran, the
/// check itself, and the last failure (so a quiet one can be found).
fn updates_rows<'a>(
    updates: &UpdatesInfo,
    note: Option<&str>,
    ctx: &crate::views::body::BodyCtx<'a>,
) -> Vec<Element<'a, Message>> {
    let status: Element<'a, Message> = match status_text(&updates.view.status) {
        Some((s, is_error)) => text(s)
            .size(type_scale::XS)
            .color(if is_error { t::danger() } else { t::text_muted() })
            .into(),
        None => Space::new().into(),
    };
    let mut rows = vec![
        value_row("Installed version", updates.installed.to_string()),
        value_row("Last checked", last_check_label(updates.view.last_checked)),
        toggle_row(
            "Automatic checks",
            "Check for updates in the background",
            updates.auto_check,
            Message::UpdateAutoCheckToggled,
        ),
        row![]
            .spacing(space::S3)
            .align_y(Alignment::Center)
            .push(container(status).width(Length::Fill))
            .push(secondary_button(
                "Check for updates".into(),
                (!updates.busy).then_some(Message::UpdateCheckClicked),
            ))
            .into(),
    ];
    if let Some(ready) = &updates.view.ready {
        rows.push(ready_update(ready, ctx));
    }
    if let Some(offer) = &updates.view.dmg_update {
        rows.push(dmg_offer(offer));
    }
    let mut notes = column![].spacing(space::S1);
    let mut any_note = false;
    if let Some(note) = note {
        notes = notes.push(text(note.to_string()).size(type_scale::XS).color(t::text_muted()));
        any_note = true;
    }
    if let Some(f) = &updates.view.last_failure {
        notes = notes.push(
            text(format!("Last failure ({}): {}", last_check_label(Some(f.at)), f.message))
                .size(type_scale::XS)
                .color(t::danger()),
        );
        any_note = true;
    }
    if any_note {
        rows.push(notes.into());
    }
    rows
}

/// A ready Update: its Release notes and Restart now, as in the popover.
fn ready_update<'a>(
    ready: &crate::updater::machine::ReadyUpdate,
    ctx: &crate::views::body::BodyCtx<'a>,
) -> Element<'a, Message> {
    column![]
        .spacing(6)
        .push(
            text(format!("JAIT {} is ready", ready.version))
                .size(type_scale::SM)
                .color(t::text_body()),
        )
        .push(crate::views::update_chip::notes_section(&ready.notes, ctx))
        .push(primary_button("Restart now", Message::RestartNowClicked))
        .into()
}

/// The DMG offer for an Update this install can't apply itself: the version,
/// the Release notes when they parse, and a button opening the manifest's URL.
fn dmg_offer<'a>(offer: &crate::updater::machine::DmgUpdate) -> Element<'a, Message> {
    use crate::updater::manifest::ReleaseNotes;
    let mut col = column![].spacing(4).push(
        text(format!("JAIT {} is available but can't install itself here.", offer.version))
            .size(type_scale::SM)
            .color(t::text_body()),
    );
    if let ReleaseNotes::Available(entries) = &offer.notes {
        for e in entries {
            col = col.push(
                text(format!("{}: {}", e.version, e.notes.trim()))
                    .size(11)
                    .color(t::text_muted()),
            );
        }
    }
    col.push(
        form_page::submit_button(&format!("Download JAIT {}", offer.version), Message::UpdateDmgClicked)
            .padding(CONTROL_PADDING),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_matches_the_ui_rules() {
        use crate::updater::machine::Status;
        assert_eq!(status_text(&Status::Idle), None);
        assert_eq!(status_text(&Status::Checking), Some(("Checking…".into(), false)));
        assert_eq!(status_text(&Status::UpToDate), Some(("Up to date ✓".into(), false)));
        let failed = status_text(&Status::Failed { message: "offline".into() }).unwrap();
        assert_eq!(failed, ("Failed: offline".to_string(), true));
    }

    #[test]
    fn last_check_reads_never_until_one_ran() {
        assert_eq!(last_check_label(None), "Never");
        assert_ne!(last_check_label(Some(chrono::Utc::now())), "Never");
    }
}
