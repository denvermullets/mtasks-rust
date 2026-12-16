mod app;
mod back_stack;
mod body_cache;
mod body_hover;
mod card_content;
mod card_placement;
mod claude;
mod config;
mod csv_io;
mod dashboard_session;
mod desktop_banner;
mod db;
mod dep_connectors;
mod display;
mod dock_badge;
mod emoji_palette;
mod document;
mod files;
mod fonts;
mod form_focus;
mod host_client;
mod image_tokens;
mod hover_card;
mod highlight;
mod inbox;
mod keys;
mod lane_icon;
mod mcp_prompt;
mod menu_bar;
mod palette_results;
mod phone_signin;
mod quit;
mod saved_view;
mod scroll;
mod shortcuts;
use jait_data::sidebar_layout;
mod tab_state;
mod open_tabs_store;
mod tab_id;
mod tabs;
mod terminal;
mod terminal_list;
mod theme;
mod titlebar;
mod undo_editor;
mod undo_input;
mod updater;
mod wake;
mod views;
mod window_arrangement;
mod window_effects;
mod window_frame;

// The API client and sync engine live in jait-data; these keep `crate::api` / `crate::sync` paths.
use jait_data::{api, sync};
use iced::{window, Size};

fn main() -> iced::Result {
    highlight::preload();
    let cfg = config::load().0;
    theme::set_by_key(&cfg.theme);
    theme::set_window_opacity(cfg.window_opacity);
    let font_key = cfg.font;
    let frame = window_frame::launch(cfg.window_frame.as_ref(), &window_frame::displays());
    let mut app = iced::application(app::App::new, app::App::update, app::App::view)
        .title(app::App::title);
    for bytes in fonts::FONT_BYTES {
        app = app.font(bytes);
    }
    fonts::set_active(fonts::font_for_key(&font_key));
    app.default_font(fonts::active())
        // The app owns quitting: see `quit.rs` and `App::quit`.
        .exit_on_close_request(false)
        .subscription(app::App::subscription)
        .theme(app::App::theme)
        .style(app::App::style)
        .window(window::Settings {
            size: Size::new(frame.width, frame.height),
            position: match frame.position {
                Some((x, y)) => window::Position::Specific(iced::Point::new(x, y)),
                None => window::Position::Default,
            },
            min_size: Some(Size::new(window_frame::MIN_SIZE.0, window_frame::MIN_SIZE.1)),
            // Always transparent so Settings' window opacity applies live; at
            // 100% every pixel is painted opaque (see `App::style`).
            transparent: true,
            #[cfg(target_os = "macos")]
            platform_specific: window::settings::PlatformSpecific {
                // The app paints its own title strip (`header::titlebar`) in
                // the theme's colors; only the traffic lights stay native.
                title_hidden: true,
                titlebar_transparent: true,
                fullsize_content_view: true,
            },
            ..Default::default()
        })
        .run()
}
