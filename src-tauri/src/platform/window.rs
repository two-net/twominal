//! Window behaviour that macOS decides: native window tabs and full screen (USA-02).

use std::ffi::c_void;

/// Keeps macOS from gathering Twominal's windows into its own window tabs, and from adding its
/// Show Tab Bar and Show All Tabs items to the View menu: Twominal's windows have their own tab
/// bar (UI-02), with macOS's items and keys. Does nothing off the main thread.
#[cfg(target_os = "macos")]
pub fn disallow_native_tabs() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn disallow_native_tabs() {}

/// Keeps a window out of full screen, as macOS's own Settings windows are: its green button only
/// zooms, and View ▸ Enter Full Screen passes it by. Does nothing off the main thread.
///
/// # Safety
///
/// `ns_window` must point to a live `NSWindow`.
#[cfg(target_os = "macos")]
pub unsafe fn forbid_full_screen(ns_window: *mut c_void) {
    use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};

    if objc2::MainThreadMarker::new().is_none() || ns_window.is_null() {
        return;
    }
    // SAFETY: the caller vouches for the pointer.
    let window = unsafe { &*ns_window.cast::<NSWindow>() };
    let behavior = window.collectionBehavior();
    window.setCollectionBehavior(
        (behavior - NSWindowCollectionBehavior::FullScreenPrimary)
            | NSWindowCollectionBehavior::FullScreenNone,
    );
}

/// # Safety
///
/// Nothing to uphold: there are no windows to change on other platforms yet.
#[cfg(not(target_os = "macos"))]
pub unsafe fn forbid_full_screen(_ns_window: *mut c_void) {}

/// How far below the window's top its page starts: the title bar's height, 0 in full screen
/// without one. The web view fills the whole window and WebKit starts the page below the title
/// bar, so Tauri's inner position is the window's own, and this tells where the page is.
/// `None` off the main thread.
///
/// # Safety
///
/// `ns_window` must point to a live `NSWindow`.
#[cfg(target_os = "macos")]
pub unsafe fn title_bar_height(ns_window: *mut c_void) -> Option<f64> {
    use objc2_app_kit::NSWindow;

    if objc2::MainThreadMarker::new().is_none() || ns_window.is_null() {
        return None;
    }
    // SAFETY: the caller vouches for the pointer.
    let window = unsafe { &*ns_window.cast::<NSWindow>() };
    // In the window's coordinates, which count up from its bottom.
    let layout = window.contentLayoutRect();
    let height = window.frame().size.height;
    Some((height - (layout.origin.y + layout.size.height)).max(0.0))
}
