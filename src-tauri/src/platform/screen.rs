//! Where on screen a dragged tab is (USA-02): which window's tab bar is under the pointer.
//!
//! Points are logical points from the top left of the main screen, the one with the menu bar, as
//! the pages and Tauri give them. AppKit counts up from the bottom left instead.

use std::ffi::c_void;

/// How high a terminal window's tab bar is: `--tabbar-h` in styles.css.
pub const TAB_BAR_HEIGHT: f64 = 30.0;

/// A rectangle on screen, from the top left of the main screen, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// AppKit's y for `y` on a main screen `height` points high.
pub fn flip(y: f64, height: f64) -> f64 {
    height - y
}

/// The x in the page of a point in a window's tab bar strip: from the window's top, `top`, its
/// title bar included, to the bottom of the tab bar, `bar` points into its page `page`. `None`
/// for a point outside it. A hidden bar's strip counts too: a tab dragged there shows it.
pub fn in_strip(x: f64, y: f64, top: f64, page: Rect, bar: f64) -> Option<f64> {
    let across = (page.x..page.x + page.width).contains(&x);
    let down = (top..page.y + bar).contains(&y);
    (across && down).then_some(x - page.x)
}

/// The number of the frontmost window, of any app, at a point on screen, so that a window behind
/// another app's doesn't count; `None` off every window. On the main thread only.
#[cfg(target_os = "macos")]
pub fn window_number_at(x: f64, y: f64) -> Option<isize> {
    use objc2_app_kit::{NSScreen, NSWindow};
    use objc2_foundation::NSPoint;

    let mtm = objc2::MainThreadMarker::new()?;
    let main = NSScreen::screens(mtm).firstObject()?;
    let point = NSPoint::new(x, flip(y, main.frame().size.height));
    let number = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, 0, mtm);
    (number > 0).then_some(number)
}

#[cfg(not(target_os = "macos"))]
pub fn window_number_at(_x: f64, _y: f64) -> Option<isize> {
    None
}

/// The window's number, as [`window_number_at`] gives it.
///
/// # Safety
///
/// `ns_window` must point to a live `NSWindow`, on the main thread.
#[cfg(target_os = "macos")]
pub unsafe fn window_number(ns_window: *mut c_void) -> Option<isize> {
    if ns_window.is_null() || objc2::MainThreadMarker::new().is_none() {
        return None;
    }
    // SAFETY: the caller vouches for the pointer.
    let window = unsafe { &*ns_window.cast::<objc2_app_kit::NSWindow>() };
    Some(window.windowNumber())
}

/// # Safety
///
/// Nothing to uphold: there are no windows to number on other platforms yet.
#[cfg(not(target_os = "macos"))]
pub unsafe fn window_number(_ns_window: *mut c_void) -> Option<isize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_counts_up_from_the_bottom_of_the_main_screen() {
        assert_eq!(flip(0.0, 900.0), 900.0);
        assert_eq!(flip(900.0, 900.0), 0.0);
        assert_eq!(flip(-100.0, 900.0), 1000.0, "a screen above the main one");
    }

    #[test]
    fn the_strip_runs_from_the_window_top_to_the_bottom_of_its_tab_bar() {
        // A window whose title bar is 28 points high, its page 800 wide.
        let page = Rect {
            x: 100.0,
            y: 228.0,
            width: 800.0,
            height: 600.0,
        };
        let strip = |x, y| in_strip(x, y, 200.0, page, TAB_BAR_HEIGHT);
        assert_eq!(strip(150.0, 210.0), Some(50.0), "the title bar");
        assert_eq!(strip(150.0, 250.0), Some(50.0), "the tab bar");
        assert_eq!(strip(150.0, 258.0), None, "the terminal below it");
        assert_eq!(strip(150.0, 199.0), None, "above the window");
        assert_eq!(strip(99.0, 210.0), None);
        assert_eq!(strip(900.0, 210.0), None);
    }

    #[test]
    fn the_tab_bar_is_as_high_as_the_page_draws_it() {
        let css = include_str!("../../../src/styles.css");
        let height = format!("--tabbar-h: {TAB_BAR_HEIGHT}px;");
        assert!(css.contains(&height), "styles.css should say {height}");
    }
}
