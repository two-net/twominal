//! Where on screen a dragged tab is (USA-02): which window's tab bar is under the pointer.
//!
//! Points are logical points from the top left of the main screen, the one with the menu bar on
//! macOS and the primary display on Windows, as the pages and Tauri give them. AppKit counts up
//! from the bottom left instead, and Win32 in physical pixels.
//!
//! Linux has no answer: Wayland, its usual display server, tells no app where windows are on
//! screen or which is in front, so tabs aren't dragged between windows there.

use super::window::WindowHandle;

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
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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

/// The number of the frontmost window, of any app, at a point on screen: its top-level window
/// handle. `None` off every window.
#[cfg(target_os = "windows")]
pub fn window_number_at(x: f64, y: f64) -> Option<isize> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};

    // SAFETY: these only read the screen's scale and which windows are where.
    unsafe {
        let dpi = GetDpiForSystem();
        let point = POINT {
            x: physical(x, dpi),
            y: physical(y, dpi),
        };
        let under = WindowFromPoint(point);
        if under.is_invalid() {
            return None;
        }
        let window = GetAncestor(under, GA_ROOT);
        (!window.is_invalid()).then_some(window.0 as isize)
    }
}

/// `None` on Linux: Wayland tells no app which window is at a point.
#[cfg(target_os = "linux")]
pub fn window_number_at(_x: f64, _y: f64) -> Option<isize> {
    None
}

/// Physical pixels for `logical` points at `dpi` dots per inch: 96 is one pixel a point.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn physical(logical: f64, dpi: u32) -> i32 {
    (logical * f64::from(dpi) / 96.0).round() as i32
}

/// The window's number, as [`window_number_at`] gives it. `None` off the main thread.
#[cfg(target_os = "macos")]
pub fn window_number(window: WindowHandle<'_>) -> Option<isize> {
    Some(super::window::ns_window(window)?.windowNumber())
}

/// The window's number, as [`window_number_at`] gives it: its window handle. `None` off the main
/// thread.
#[cfg(target_os = "windows")]
pub fn window_number(window: WindowHandle<'_>) -> Option<isize> {
    Some(super::window::hwnd(window)?.0 as isize)
}

/// `None` on Linux, as [`window_number_at`] is.
#[cfg(target_os = "linux")]
pub fn window_number(_window: WindowHandle<'_>) -> Option<isize> {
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
    fn win32_counts_physical_pixels() {
        assert_eq!(physical(100.0, 96), 100);
        assert_eq!(physical(100.0, 144), 150, "150% scaling");
        assert_eq!(
            physical(-10.5, 192),
            -21,
            "a screen left of the primary one"
        );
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
