//! OS appearance (SI-03) and display accessibility options (SI-04).
//!
//! The light/dark value is the application's effective appearance, which follows the system as
//! long as nobody sets an appearance on the application object. So a forced Dark or Light theme
//! (THM-01) must be applied per window or in CSS, never with `NSApp.setAppearance` or Tauri's
//! app-wide `set_theme`, or this would stop reporting the OS.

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
