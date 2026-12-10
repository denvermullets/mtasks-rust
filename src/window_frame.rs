//! The window's last size and position (JRST-769): saved on quit, restored at
//! launch. Logical points, top-left origin, matching iced's `Moved` and
//! `Resized` events and `window::Position::Specific`.

use serde::{Deserialize, Serialize};

/// Size the window opens at when nothing is saved.
pub const DEFAULT_SIZE: (f32, f32) = (1100.0, 700.0);
/// Smallest size the window may take.
pub const MIN_SIZE: (f32, f32) = (800.0, 500.0);
/// How much of the title strip must land on a display for a saved position to
/// be kept: enough to grab and drag the window back.
const GRAB_WIDTH: f32 = 100.0;
const GRAB_HEIGHT: f32 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowFrame {
    pub width: f32,
    pub height: f32,
    /// `None` while the window has never been moved: the OS picks the spot.
    #[serde(default)]
    pub x: Option<f32>,
    #[serde(default)]
    pub y: Option<f32>,
}

/// A display's bounds in the same coordinates as `WindowFrame`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// What the window opens with: a size, and a position if the saved one is
/// still reachable on one of `displays`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Launch {
    pub width: f32,
    pub height: f32,
    pub position: Option<(f32, f32)>,
}

/// Decide the launch frame. A garbage size falls back to the default, a small
/// one is raised to the minimum, and a position whose title strip is off every
/// display (an unplugged monitor) is dropped so the OS places the window.
pub fn launch(saved: Option<&WindowFrame>, displays: &[Display]) -> Launch {
    let default = Launch { width: DEFAULT_SIZE.0, height: DEFAULT_SIZE.1, position: None };
    let Some(f) = saved else { return default };
    if !(f.width.is_finite() && f.height.is_finite() && f.width > 0.0 && f.height > 0.0) {
        return default;
    }
    let width = f.width.max(MIN_SIZE.0);
    let height = f.height.max(MIN_SIZE.1);
    let position = match (f.x, f.y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
            let grab_w = GRAB_WIDTH.min(width);
            let reachable = displays.iter().any(|d| {
                let overlap_w = (x + width).min(d.x + d.width) - x.max(d.x);
                let top_in = y >= d.y && y + GRAB_HEIGHT <= d.y + d.height;
                overlap_w >= grab_w && top_in
            });
            reachable.then_some((x, y))
        }
        _ => None,
    };
    Launch { width, height, position }
}

/// Bounds of every active display, in global points with a top-left origin.
#[cfg(target_os = "macos")]
pub fn displays() -> Vec<Display> {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayBounds(display: u32) -> CGRect;
    }
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: `ids` holds `ids.len()` entries and `count` is a valid out pointer.
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        return Vec::new();
    }
    ids[..count as usize]
        .iter()
        .map(|&id| {
            // SAFETY: `id` came from the active display list.
            let r = unsafe { CGDisplayBounds(id) };
            Display {
                x: r.origin.x as f32,
                y: r.origin.y as f32,
                width: r.size.width as f32,
                height: r.size.height as f32,
            }
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn displays() -> Vec<Display> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Display = Display { x: 0.0, y: 0.0, width: 1728.0, height: 1117.0 };
    const LEFT: Display = Display { x: -2560.0, y: -200.0, width: 2560.0, height: 1440.0 };

    fn frame(w: f32, h: f32, x: Option<f32>, y: Option<f32>) -> WindowFrame {
        WindowFrame { width: w, height: h, x, y }
    }

    #[test]
    fn nothing_saved_opens_at_the_default() {
        assert_eq!(launch(None, &[MAIN]), Launch { width: 1100.0, height: 700.0, position: None });
    }

    #[test]
    fn a_saved_frame_on_a_display_is_restored() {
        let l = launch(Some(&frame(1400.0, 900.0, Some(120.0), Some(60.0))), &[MAIN]);
        assert_eq!(l, Launch { width: 1400.0, height: 900.0, position: Some((120.0, 60.0)) });
    }

    #[test]
    fn a_frame_on_a_second_display_left_of_main_is_restored() {
        let f = frame(1200.0, 800.0, Some(-2000.0), Some(-100.0));
        assert_eq!(launch(Some(&f), &[MAIN, LEFT]).position, Some((-2000.0, -100.0)));
    }

    #[test]
    fn a_frame_on_an_unplugged_display_keeps_its_size_but_not_its_spot() {
        let f = frame(1200.0, 800.0, Some(-2000.0), Some(-100.0));
        assert_eq!(launch(Some(&f), &[MAIN]), Launch { width: 1200.0, height: 800.0, position: None });
    }

    #[test]
    fn a_title_strip_above_the_display_is_dropped() {
        let f = frame(1200.0, 800.0, Some(100.0), Some(-50.0));
        assert_eq!(launch(Some(&f), &[MAIN]).position, None);
    }

    #[test]
    fn a_window_mostly_off_the_right_edge_needs_a_grab_handle() {
        let barely = frame(1200.0, 800.0, Some(1700.0), Some(40.0));
        assert_eq!(launch(Some(&barely), &[MAIN]).position, None);
        let enough = frame(1200.0, 800.0, Some(1600.0), Some(40.0));
        assert_eq!(launch(Some(&enough), &[MAIN]).position, Some((1600.0, 40.0)));
    }

    #[test]
    fn a_small_size_is_raised_to_the_minimum() {
        let l = launch(Some(&frame(300.0, 200.0, None, None)), &[MAIN]);
        assert_eq!((l.width, l.height), MIN_SIZE);
    }

    #[test]
    fn a_garbage_size_falls_back_to_the_default() {
        let l = launch(Some(&frame(f32::NAN, 0.0, Some(10.0), Some(10.0))), &[MAIN]);
        assert_eq!(l, Launch { width: 1100.0, height: 700.0, position: None });
    }

    #[test]
    fn no_displays_known_means_no_position() {
        let f = frame(1200.0, 800.0, Some(10.0), Some(10.0));
        assert_eq!(launch(Some(&f), &[]).position, None);
    }

    #[test]
    fn round_trips_through_toml_and_reads_without_a_position() {
        let f = frame(1300.0, 850.0, Some(-40.0), Some(25.0));
        let back: WindowFrame = toml::from_str(&toml::to_string(&f).unwrap()).unwrap();
        assert_eq!(back, f);
        let old: WindowFrame = toml::from_str("width = 900.0\nheight = 600.0\n").unwrap();
        assert_eq!(old, frame(900.0, 600.0, None, None));
    }
}
