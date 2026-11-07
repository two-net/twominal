//! OS appearance (SI-03) and display accessibility options (SI-04).
//!
//! The light/dark value is the application's effective appearance, which follows the system as
//! long as nobody sets an appearance on the application object. So a forced Dark or Light theme
//! (THM-01) must be applied per window (`set_window_theme`) or in CSS, never with
//! `NSApp.setAppearance` or Tauri's `set_theme`, which sets it app-wide, or this would stop
//! reporting the OS.

use std::ffi::c_void;

use serde::Serialize;

/// What the OS asks of apps' appearance right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsAppearance {
    pub dark: bool,
    pub reduce_motion: bool,
    pub increase_contrast: bool,
}

/// Reads the OS appearance and calls `on_change` with each later change, for the rest of the
/// app's life. Must be called on the main thread; elsewhere it returns the defaults and watches
/// nothing.
#[cfg(target_os = "macos")]
pub fn watch(on_change: impl Fn(OsAppearance) + 'static) -> OsAppearance {
    match objc2::MainThreadMarker::new() {
        Some(mtm) => imp::watch(mtm, on_change),
        None => OsAppearance::default(),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn watch(_on_change: impl Fn(OsAppearance) + 'static) -> OsAppearance {
    OsAppearance::default()
}

/// Draws one window's title bar and controls dark or light, or as the OS does with `None`. Does
/// nothing off the main thread.
///
/// # Safety
///
/// `ns_window` must point to a live `NSWindow`.
#[cfg(target_os = "macos")]
pub unsafe fn set_window_theme(ns_window: *mut c_void, dark: Option<bool>) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSWindow,
    };

    if objc2::MainThreadMarker::new().is_none() || ns_window.is_null() {
        return;
    }
    // SAFETY: the caller vouches for the pointer; AppKit's appearance names are immutable statics.
    unsafe {
        let window = &*ns_window.cast::<NSWindow>();
        let appearance = dark.and_then(|dark| {
            NSAppearance::appearanceNamed(if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            })
        });
        window.setAppearance(appearance.as_deref());
    }
}

/// # Safety
///
/// Nothing to uphold: there is nothing to draw on other platforms yet.
#[cfg(not(target_os = "macos"))]
pub unsafe fn set_window_theme(_window: *mut c_void, _dark: Option<bool>) {}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::Cell;
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSWorkspace,
        NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    };
    use objc2_foundation::{
        ns_string, NSArray, NSDistributedNotificationCenter, NSNotification, NSOperationQueue,
    };

    use super::OsAppearance;

    pub fn read(mtm: MainThreadMarker) -> OsAppearance {
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: AppKit's appearance name constants are immutable statics.
        let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let best = app
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark_aqua]));
        let workspace = NSWorkspace::sharedWorkspace();
        OsAppearance {
            dark: best.is_some_and(|name| &*name == dark_aqua),
            reduce_motion: workspace.accessibilityDisplayShouldReduceMotion(),
            increase_contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
        }
    }

    pub fn watch(
        mtm: MainThreadMarker,
        on_change: impl Fn(OsAppearance) + 'static,
    ) -> OsAppearance {
        let current = read(mtm);
        let last = Cell::new(current);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            let now = read(mtm);
            if last.replace(now) != now {
                on_change(now);
            }
        });
        let main_queue = NSOperationQueue::mainQueue();
        let workspace_center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: both observers run on the main queue, the thread this block was made on, so
        // its non-`Send` captures stay on one thread. The notification names are AppKit statics.
        unsafe {
            // Posted when the user or the automatic day/night schedule switches Light and Dark.
            let theme = NSDistributedNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(ns_string!("AppleInterfaceThemeChangedNotification")),
                    None,
                    Some(&main_queue),
                    &block,
                );
            // Posted when Reduce Motion, Increase Contrast and the like change.
            let accessibility = workspace_center.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                None,
                Some(&main_queue),
                &block,
            );
            // The observers stay registered until the app quits.
            std::mem::forget(theme);
            std::mem::forget(accessibility);
        }
        current
    }
}
