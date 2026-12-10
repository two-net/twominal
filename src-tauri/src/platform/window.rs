//! Window behaviour that macOS decides: native window tabs and full screen (USA-02).
//!
//! The platform layer's functions on one window take it as a [`WindowHandle`], the handle every
//! desktop toolkit gives for its windows (POR-02). Borrowed, it vouches that the window is alive.

pub use raw_window_handle::WindowHandle;

/// The `NSWindow` whose content view `window` is. `None` for another kind of handle, a view
/// outside any window, or off the main thread.
#[cfg(target_os = "macos")]
pub(super) fn ns_window(
    window: WindowHandle<'_>,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    objc2::MainThreadMarker::new()?;
    let raw_window_handle::RawWindowHandle::AppKit(handle) = window.as_raw() else {
        return None;
    };
    // SAFETY: a borrowed `WindowHandle` keeps its view alive, an AppKit handle's view is an
    // `NSView`, and this is the main thread.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    view.window()
}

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
#[cfg(target_os = "macos")]
pub fn forbid_full_screen(window: WindowHandle<'_>) {
    use objc2_app_kit::NSWindowCollectionBehavior;

    let Some(window) = ns_window(window) else {
        return;
    };
    let behavior = window.collectionBehavior();
    window.setCollectionBehavior(
        (behavior - NSWindowCollectionBehavior::FullScreenPrimary)
            | NSWindowCollectionBehavior::FullScreenNone,
    );
}

#[cfg(not(target_os = "macos"))]
pub fn forbid_full_screen(_window: WindowHandle<'_>) {}

/// How far below the window's top its page starts: the title bar's height, 0 in full screen
/// without one. The web view fills the whole window and WebKit starts the page below the title
/// bar, so Tauri's inner position is the window's own, and this tells where the page is.
/// `None` off the main thread.
#[cfg(target_os = "macos")]
pub fn title_bar_height(window: WindowHandle<'_>) -> Option<f64> {
    let window = ns_window(window)?;
    // In the window's coordinates, which count up from its bottom.
    let layout = window.contentLayoutRect();
    let height = window.frame().size.height;
    Some((height - (layout.origin.y + layout.size.height)).max(0.0))
}

#[cfg(not(target_os = "macos"))]
pub fn title_bar_height(_window: WindowHandle<'_>) -> Option<f64> {
    None
}
