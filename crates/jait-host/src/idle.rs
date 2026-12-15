//! How long since the Mac last had keyboard, mouse or trackpad input: the
//! reporter's "is the person at the Mac" (`reporter::INPUT_QUIET_MS`).
//!
//! Reads the session-wide HID idle time from CoreGraphics. The Host runs as
//! the user's Login Item, inside their GUI session, so it sees their input.
//! `None` off macOS or when the reading is not a sane number.

use std::time::Duration;

#[cfg(target_os = "macos")]
mod sys {
    /// `kCGEventSourceStateCombinedSessionState`.
    pub const COMBINED_SESSION_STATE: i32 = 0;
    /// `kCGAnyInputEventType` (`~0`).
    pub const ANY_INPUT_EVENT: u32 = u32::MAX;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        pub fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }
}

/// Time since the last user input on this Mac, if it can be read.
#[cfg(target_os = "macos")]
pub fn since_last_input() -> Option<Duration> {
    // SAFETY: a pure query with plain value arguments; no pointers involved.
    let secs = unsafe {
        sys::CGEventSourceSecondsSinceLastEventType(sys::COMBINED_SESSION_STATE, sys::ANY_INPUT_EVENT)
    };
    (secs.is_finite() && secs >= 0.0).then(|| Duration::from_secs_f64(secs))
}

#[cfg(not(target_os = "macos"))]
pub fn since_last_input() -> Option<Duration> {
    None
}
