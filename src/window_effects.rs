//! Native window effects iced doesn't expose: the background blur behind a
//! translucent window (see `theme::set_window_opacity`).
//!
//! The blur uses `CGSSetWindowBackgroundBlurRadius`, a private CoreGraphics
//! call that Terminal.app, winit's own `set_blur`, Ghostty and kitty all use.
//! Being private, it would block a Mac App Store release.

use iced::window;
use iced::Task;

/// Largest blur radius Settings offers.
pub const MAX_BLUR_RADIUS: u8 = 60;

/// Set the background blur behind the latest window. `radius` 0 turns it off.
pub fn set_blur<M: Send + 'static>(radius: u8) -> Task<M> {
    let radius = radius.min(MAX_BLUR_RADIUS);
    window::latest()
        .and_then(move |id| {
            window::run(id, move |w| {
                if let Ok(handle) = w.window_handle() {
                    apply_blur(handle, radius);
                }
            })
        })
        .discard()
}

#[cfg(target_os = "macos")]
fn apply_blur(handle: window::raw_window_handle::WindowHandle<'_>, radius: u8) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use window::raw_window_handle::RawWindowHandle;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGSMainConnectionID() -> *mut AnyObject;
        fn CGSSetWindowBackgroundBlurRadius(
            connection_id: *mut AnyObject,
            window_id: isize,
            radius: i64,
        ) -> i32;
    }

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
        let number: isize = msg_send![ns_window, windowNumber];
        CGSSetWindowBackgroundBlurRadius(CGSMainConnectionID(), number, radius as i64);
    }
}

#[cfg(not(target_os = "macos"))]
fn apply_blur(_handle: window::raw_window_handle::WindowHandle<'_>, _radius: u8) {}

/// Height of the title bar before `native_titlebar` measures it.
pub const DEFAULT_TITLEBAR_HEIGHT: f32 = 28.0;

/// Give the latest window an empty compact toolbar, the way native macOS apps
/// do: the title bar grows and the traffic lights move in from the corner.
/// Yields the title bar's height then, which the app's title strip matches
/// (presses there belong to the title bar, not the app).
pub fn native_titlebar() -> Task<f32> {
    window::latest()
        .and_then(|id| {
            window::run(id, |w| match w.window_handle() {
                Ok(handle) => add_toolbar(handle),
                Err(_) => None,
            })
        })
        // `None` (not macOS, or nothing measured) yields nothing.
        .and_then(Task::done)
}

#[cfg(target_os = "macos")]
fn add_toolbar(handle: window::raw_window_handle::WindowHandle<'_>) -> Option<f32> {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSRect;
    use window::raw_window_handle::RawWindowHandle;

    /// `NSWindowToolbarStyleUnifiedCompact`.
    const TOOLBAR_STYLE_UNIFIED_COMPACT: isize = 4;
    /// `NSTitlebarSeparatorStyleNone`.
    const SEPARATOR_NONE: isize = 1;

    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    // SAFETY: iced runs this on the main thread with the window alive; the
    // handle's `ns_view` is the window's content view. The window retains
    // the toolbar, so ours is released once set.
    unsafe {
        let view = appkit.ns_view.as_ptr() as *mut AnyObject;
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return None;
        }
        let existing: *mut AnyObject = msg_send![ns_window, toolbar];
        if existing.is_null() {
            let toolbar: *mut AnyObject = msg_send![class!(NSToolbar), alloc];
            let toolbar: *mut AnyObject = msg_send![toolbar, init];
            let _: () = msg_send![ns_window, setToolbar: toolbar];
            let _: () = msg_send![toolbar, release];
        }
        let _: () = msg_send![ns_window, setToolbarStyle: TOOLBAR_STYLE_UNIFIED_COMPACT];
        let _: () = msg_send![ns_window, setTitlebarSeparatorStyle: SEPARATOR_NONE];
        // The title bar is what the content layout rect leaves of the frame.
        let frame: NSRect = msg_send![ns_window, frame];
        let content: NSRect = msg_send![ns_window, contentLayoutRect];
        let height = (frame.size.height - content.size.height) as f32;
        (height > 0.0 && height < 120.0).then_some(height)
    }
}

#[cfg(not(target_os = "macos"))]
fn add_toolbar(_handle: window::raw_window_handle::WindowHandle<'_>) -> Option<f32> {
    None
}
