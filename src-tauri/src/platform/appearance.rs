//! OS appearance (SI-03), display accessibility options (SI-04), and whether VoiceOver is
//! running (USA-05).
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
    /// VoiceOver is running.
    pub screen_reader: bool,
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
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use std::rc::Rc;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{define_class, msg_send, AnyThread, MainThreadMarker};
    use objc2_app_kit::{
        NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSWorkspace,
        NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    };
    use objc2_foundation::{
        ns_string, NSArray, NSDistributedNotificationCenter, NSKeyValueObservingOptions,
        NSNotification, NSObject, NSObjectNSKeyValueObserverRegistration, NSOperationQueue,
        NSString,
    };

    use super::OsAppearance;

    thread_local! {
        /// Reads the appearance again and reports a change: set by `watch`, on the main thread.
        static RECHECK: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and this class has no `Drop`.
        #[unsafe(super(NSObject))]
        #[name = "TwominalVoiceOverObserver"]
        struct VoiceOverObserver;

        impl VoiceOverObserver {
            /// VoiceOver started or stopped: NSWorkspace tells of it by key-value observing alone.
            #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
            fn observe(
                &self,
                _key_path: Option<&NSString>,
                _object: Option<&AnyObject>,
                _change: Option<&AnyObject>,
                _context: *mut c_void,
            ) {
                let block = RcBlock::new(|| {
                    RECHECK.with(|recheck| {
                        if let Some(recheck) = recheck.borrow().clone() {
                            recheck();
                        }
                    });
                });
                // SAFETY: the block captures nothing, so it may run on the main thread.
                unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
            }
        }
    );

    impl VoiceOverObserver {
        fn new() -> Retained<Self> {
            let this = Self::alloc().set_ivars(());
            // SAFETY: NSObject's designated initializer.
            unsafe { msg_send![super(this), init] }
        }
    }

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
            screen_reader: workspace.isVoiceOverEnabled(),
        }
    }

    pub fn watch(
        mtm: MainThreadMarker,
        on_change: impl Fn(OsAppearance) + 'static,
    ) -> OsAppearance {
        let current = read(mtm);
        let last = Cell::new(current);
        let recheck: Rc<dyn Fn()> = Rc::new(move || {
            let now = read(mtm);
            if last.replace(now) != now {
                on_change(now);
            }
        });
        RECHECK.with(|cell| *cell.borrow_mut() = Some(Rc::clone(&recheck)));
        let block = RcBlock::new(move |_: NonNull<NSNotification>| recheck());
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
        let observer = VoiceOverObserver::new();
        let workspace: &NSObject = &NSWorkspace::sharedWorkspace();
        // SAFETY: `voiceOverEnabled` is a key path NSWorkspace supports observing, and the
        // observer is never released, so it outlives the registration.
        unsafe {
            workspace.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("voiceOverEnabled"),
                NSKeyValueObservingOptions::New,
                std::ptr::null_mut(),
            );
        }
        std::mem::forget(observer);
        current
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_voiceover_observer_takes_what_key_value_observing_sends() {
            // Registering the class checks the method against NSObject's own declaration, in
            // debug builds; calling it as NSWorkspace would only queues a check on the main thread.
            let observer = VoiceOverObserver::new();
            let workspace = NSWorkspace::sharedWorkspace();
            let _: () = unsafe {
                msg_send![
                    &*observer,
                    observeValueForKeyPath: ns_string!("voiceOverEnabled"),
                    ofObject: &*workspace,
                    change: Option::<&AnyObject>::None,
                    context: std::ptr::null_mut::<c_void>()
                ]
            };
        }
    }
}
