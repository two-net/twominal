//! Window behaviour the OS decides: native window tabs, full screen and the title bar (USA-02).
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

/// The Win32 window `window` is. `None` for another kind of handle, or off the thread the window
/// runs on, the main thread.
#[cfg(target_os = "windows")]
pub(super) fn hwnd(window: WindowHandle<'_>) -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let raw_window_handle::RawWindowHandle::Win32(handle) = window.as_raw() else {
        return None;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut std::ffi::c_void);
    // SAFETY: a borrowed `WindowHandle` keeps its window alive, and both only read thread ids.
    let on_its_thread = unsafe { GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId() };
    on_its_thread.then_some(hwnd)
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

/// Linux and Windows have no native window tabs: nothing to keep apart.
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

/// Linux and Windows give windows no full-screen button or menu item of their own: nothing to
/// forbid.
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

/// How far below the window's top its page starts: the title bar's and menu bar's height, in
/// logical pixels, as the menu bar is outside the page on Windows. `None` off the main thread.
#[cfg(target_os = "windows")]
pub fn title_bar_height(window: WindowHandle<'_>) -> Option<f64> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let hwnd = hwnd(window)?;
    let mut page = POINT::default();
    let mut frame = RECT::default();
    // SAFETY: `hwnd` is a live window of this thread, and the point and rectangle outlive the
    // calls that fill them.
    let dpi = unsafe {
        if !ClientToScreen(hwnd, &mut page).as_bool() {
            return None;
        }
        GetWindowRect(hwnd, &mut frame).ok()?;
        GetDpiForWindow(hwnd)
    };
    let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
    Some(f64::from((page.y - frame.top).max(0)) / scale)
}

/// 0 on Linux, which can't tell: GTK gives no way from a window handle to its window, and on
/// Wayland the compositor alone knows its frame. Tabs aren't dragged between windows there (see
/// `screen`), so a tab dragged out opens a window that is at most a title bar off.
#[cfg(target_os = "linux")]
pub fn title_bar_height(_window: WindowHandle<'_>) -> Option<f64> {
    Some(0.0)
}
