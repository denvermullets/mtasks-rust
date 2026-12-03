//! Double-clicking the title strip (JRST-536).
//!
//! With `fullsize_content_view` the app's own view covers the native title
//! bar, so AppKit never sees the double-click there. The strip catches it
//! instead (`header::titlebar`) and does what System Settings > Desktop & Dock
//! > "Double-click a window's title bar to" says: zoom, minimize, or nothing.
//! Zoom is AppKit's own `zoom:`, so a second double-click restores the
//! window's previous size and position.

use iced::window;
use iced::Task;

/// Run the macOS title-bar double-click action on the latest window.
pub fn double_click<M: Send + 'static>() -> Task<M> {
    window::latest()
        .and_then(|id| {
            window::run(id, |w| {
                if let Ok(handle) = w.window_handle() {
                    perform(handle);
                }
            })
        })
        .discard()
}

#[cfg(target_os = "macos")]
fn perform(handle: window::raw_window_handle::WindowHandle<'_>) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use window::raw_window_handle::RawWindowHandle;

    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    // SAFETY: iced runs this on the main thread with the window alive; the
    // handle's `ns_view` is the window's content view.
    unsafe {
        let view = appkit.ns_view.as_ptr() as *mut AnyObject;
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        match action() {
            Action::Zoom => {
                let _: () = msg_send![ns_window, zoom: std::ptr::null::<AnyObject>()];
            }
            Action::Minimize => {
                let _: () = msg_send![ns_window, miniaturize: std::ptr::null::<AnyObject>()];
            }
            Action::None => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn perform(_handle: window::raw_window_handle::WindowHandle<'_>) {}

#[derive(Debug, PartialEq)]
enum Action {
    Zoom,
    Minimize,
    None,
}

/// The user's setting, read on every double-click so a change in System
/// Settings applies without a relaunch.
#[cfg(target_os = "macos")]
fn action() -> Action {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::NSString;

    // SAFETY: plain NSUserDefaults reads; the returned objects are retained.
    unsafe {
        let defaults: Retained<AnyObject> =
            msg_send_id![class!(NSUserDefaults), standardUserDefaults];
        let key = NSString::from_str("AppleActionOnDoubleClick");
        let value: Option<Retained<NSString>> = msg_send_id![&defaults, stringForKey: &*key];
        if let Some(value) = value {
            return parse(&value.to_string());
        }
        // Before `AppleActionOnDoubleClick`, macOS stored only this flag.
        let key = NSString::from_str("AppleMiniaturizeOnDoubleClick");
        let minimize: bool = msg_send![&defaults, boolForKey: &*key];
        if minimize {
            Action::Minimize
        } else {
            Action::Zoom
        }
    }
}

/// `AppleActionOnDoubleClick` values: "Maximize" (Zoom), "Fill" (macOS 15's
/// Fill, which the window's `zoom:` approximates), "Minimize", "None".
/// Anything unknown falls back to the macOS default, Zoom.
fn parse(value: &str) -> Action {
    match value {
        "Minimize" => Action::Minimize,
        "None" => Action::None,
        _ => Action::Zoom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_double_click_setting() {
        assert_eq!(parse("Maximize"), Action::Zoom);
        assert_eq!(parse("Fill"), Action::Zoom);
        assert_eq!(parse("Minimize"), Action::Minimize);
        assert_eq!(parse("None"), Action::None);
        assert_eq!(parse(""), Action::Zoom);
    }
}
