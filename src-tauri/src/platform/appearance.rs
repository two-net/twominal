//! OS appearance (SI-03), display accessibility options (SI-04), and whether a screen reader
//! (VoiceOver, Orca, Narrator) is running (USA-05).
//!
//! The light/dark value is the application's effective appearance, which follows the system as
//! long as nobody sets an appearance on the application object. So a forced Dark or Light theme
//! (THM-01) must be applied per window (`set_window_theme`) or in CSS, never with
//! `NSApp.setAppearance` or Tauri's `set_theme`, which sets it app-wide, or this would stop
//! reporting the OS. On Linux, Tauri's `set_theme` sets GTK's dark preference, which this reads.

use serde::Serialize;

use super::window::WindowHandle;

/// What the OS asks of apps' appearance right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsAppearance {
    pub dark: bool,
    pub reduce_motion: bool,
    pub increase_contrast: bool,
    /// A screen reader is running: VoiceOver, Orca or Narrator, say.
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

/// Reads the OS appearance and calls `on_change` with each later change, for the rest of the
/// app's life: from the desktop portal, GTK's settings and GNOME's accessibility settings. Must
/// be called on GTK's main thread; elsewhere it returns the defaults and watches nothing.
#[cfg(target_os = "linux")]
pub fn watch(on_change: impl Fn(OsAppearance) + 'static) -> OsAppearance {
    if gtk::is_initialized_main_thread() {
        gtk_imp::watch(on_change)
    } else {
        OsAppearance::default()
    }
}

/// Reads the OS appearance and calls `on_change` with each later change, for the rest of the
/// app's life, looking again each second: Windows tells of some changes by window messages
/// alone, which only Tauri's windows get. Must be called on the main thread, the one with the
/// app's windows; elsewhere it returns the defaults and watches nothing.
#[cfg(target_os = "windows")]
pub fn watch(on_change: impl Fn(OsAppearance) + 'static) -> OsAppearance {
    // SAFETY: only asks whether this thread has windows and a message queue.
    if unsafe { windows::Win32::UI::WindowsAndMessaging::IsGUIThread(false) }.as_bool() {
        win::watch(on_change)
    } else {
        OsAppearance::default()
    }
}

/// Draws one window's title bar and controls dark or light, or as the OS does with `None`. Does
/// nothing off the main thread.
#[cfg(target_os = "macos")]
pub fn set_window_theme(window: WindowHandle<'_>, dark: Option<bool>) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    };

    let Some(window) = super::window::ns_window(window) else {
        return;
    };
    // SAFETY: AppKit's appearance names are immutable statics.
    unsafe {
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

/// Does nothing on Linux: GTK's dark preference is the whole app's, never one window's, and
/// setting it would stop `watch` reporting the OS. Pages draw the forced theme themselves.
#[cfg(target_os = "linux")]
pub fn set_window_theme(_window: WindowHandle<'_>, _dark: Option<bool>) {}

/// Draws one window's title bar dark or light, or as the OS does with `None`, until told
/// otherwise. Does nothing off the main thread.
#[cfg(target_os = "windows")]
pub fn set_window_theme(window: WindowHandle<'_>, dark: Option<bool>) {
    if let Some(hwnd) = super::window::hwnd(window) {
        win::set_window_theme(hwnd, dark);
    }
}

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

#[cfg(target_os = "linux")]
mod gtk_imp {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gtk::prelude::*;

    use super::OsAppearance;

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const SETTINGS: &str = "org.freedesktop.portal.Settings";
    const APPEARANCE: &str = "org.freedesktop.appearance";
    /// How long startup waits for the portal: it answers in a moment when it runs.
    const PORTAL_TIMEOUT: Duration = Duration::from_millis(200);
    /// The GTK settings the appearance is read from.
    const GTK_SETTINGS: &[&str] = &[
        "gtk-application-prefer-dark-theme",
        "gtk-theme-name",
        "gtk-enable-animations",
    ];
    /// GNOME's accessibility settings, which say whether Orca runs.
    const A11Y_SCHEMA: &str = "org.gnome.desktop.a11y.applications";
    const SCREEN_READER_KEY: &str = "screen-reader-enabled";

    /// What the desktop portal says, where it has said it.
    #[derive(Clone, Copy, Default)]
    struct Portal {
        dark: Option<bool>,
        contrast: Option<bool>,
    }

    /// The watch, which lives on GTK's main thread for the rest of the app's life.
    struct Watch {
        on_change: Box<dyn Fn(OsAppearance)>,
        last: Cell<OsAppearance>,
        portal: Cell<Portal>,
        /// GNOME's accessibility settings, when installed.
        a11y: Option<gio::Settings>,
    }

    impl Watch {
        fn read(&self) -> OsAppearance {
            let portal = self.portal.get();
            let settings = gtk::Settings::default();
            let theme = settings
                .as_ref()
                .and_then(|settings| settings.gtk_theme_name())
                .map(|name| name.to_lowercase())
                .unwrap_or_default();
            let prefers_dark = settings
                .as_ref()
                .is_some_and(|settings| settings.is_gtk_application_prefer_dark_theme());
            let dark_theme = theme.ends_with("-dark") || theme.contains(":dark");
            OsAppearance {
                dark: portal.dark.unwrap_or(prefers_dark || dark_theme),
                reduce_motion: settings
                    .as_ref()
                    .is_some_and(|settings| !settings.is_gtk_enable_animations()),
                increase_contrast: portal.contrast.unwrap_or(false)
                    || theme.contains("highcontrast"),
                screen_reader: self
                    .a11y
                    .as_ref()
                    .is_some_and(|a11y| a11y.boolean(SCREEN_READER_KEY)),
            }
        }

        /// Reads the appearance again and reports it if it changed.
        fn recheck(&self) {
            let now = self.read();
            if self.last.replace(now) != now {
                (self.on_change)(now);
            }
        }

        /// Takes what the portal says of `key`, `None` when it says nothing. A colour scheme of
        /// 1 prefers dark and 2 light; 0, no preference, leaves it to GTK's theme.
        fn set_portal(&self, key: &str, value: Option<u32>) {
            let mut portal = self.portal.get();
            match key {
                "color-scheme" => {
                    portal.dark = value.and_then(|scheme| match scheme {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    });
                }
                "contrast" => portal.contrast = value.map(|contrast| contrast == 1),
                _ => return,
            }
            self.portal.set(portal);
        }
    }

    pub fn watch(on_change: impl Fn(OsAppearance) + 'static) -> OsAppearance {
        let watch = Rc::new(Watch {
            on_change: Box::new(on_change),
            last: Cell::new(OsAppearance::default()),
            portal: Cell::new(Portal::default()),
            a11y: a11y_settings(),
        });

        if let Some(settings) = gtk::Settings::default() {
            for &property in GTK_SETTINGS {
                let watch = Rc::clone(&watch);
                settings.connect_notify_local(Some(property), move |_, _| watch.recheck());
            }
        }
        if let Some(a11y) = &watch.a11y {
            let again = Rc::clone(&watch);
            a11y.connect_changed(Some(SCREEN_READER_KEY), move |_, _| again.recheck());
        }
        if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            watch_portal(&bus, &watch);
        }

        let current = watch.read();
        watch.last.set(current);
        current
    }

    /// GNOME's accessibility settings, if their schema is installed: `gio::Settings::new` aborts
    /// the app on a schema it can't find.
    fn a11y_settings() -> Option<gio::Settings> {
        let schema = gio::SettingsSchemaSource::default()?.lookup(A11Y_SCHEMA, true)?;
        schema
            .has_key(SCREEN_READER_KEY)
            .then(|| gio::Settings::new(A11Y_SCHEMA))
    }

    /// Reads the portal's colour scheme and contrast, briefly, and follows their changes.
    fn watch_portal(bus: &gio::DBusConnection, watch: &Rc<Watch>) {
        let changed = Rc::clone(watch);
        bus.signal_subscribe(
            Some(PORTAL),
            Some(SETTINGS),
            Some("SettingChanged"),
            Some(PORTAL_PATH),
            Some(APPEARANCE),
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, parameters| {
                if let Some((_, key, value)) = parameters.get::<(String, String, glib::Variant)>() {
                    changed.set_portal(&key, portal_number(&value));
                    changed.recheck();
                }
            },
        );
        let mut slow = false;
        for key in ["color-scheme", "contrast"] {
            if slow {
                read_later(bus, key, Rc::clone(watch));
                continue;
            }
            match read_now(bus, key) {
                Ok(value) => watch.set_portal(key, value),
                // Still starting: its answer comes later.
                Err(err) if err.matches(gio::IOErrorEnum::TimedOut) => {
                    slow = true;
                    read_later(bus, key, Rc::clone(watch));
                }
                Err(_) => {}
            }
        }
    }

    /// The portal's `key`, waiting for it no longer than `PORTAL_TIMEOUT`. `ReadOne` is the
    /// newer portals'; older ones have `Read` alone.
    fn read_now(bus: &gio::DBusConnection, key: &str) -> Result<Option<u32>, glib::Error> {
        let timeout = PORTAL_TIMEOUT.as_millis() as i32;
        let call = |method| {
            bus.call_sync(
                Some(PORTAL),
                PORTAL_PATH,
                SETTINGS,
                method,
                Some(&(APPEARANCE, key).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                timeout,
                gio::Cancellable::NONE,
            )
        };
        let reply = match call("ReadOne") {
            Err(err) if !err.matches(gio::IOErrorEnum::TimedOut) => call("Read"),
            reply => reply,
        }?;
        Ok(reply_number(&reply))
    }

    /// Reads the portal's `key` without waiting, and reports the appearance once it answers.
    fn read_later(bus: &gio::DBusConnection, key: &'static str, watch: Rc<Watch>) {
        bus.call(
            Some(PORTAL),
            PORTAL_PATH,
            SETTINGS,
            "ReadOne",
            Some(&(APPEARANCE, key).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |reply| {
                if let Ok(reply) = reply {
                    watch.set_portal(key, reply_number(&reply));
                    watch.recheck();
                }
            },
        );
    }

    /// The number in a `Read` or `ReadOne` reply.
    fn reply_number(reply: &glib::Variant) -> Option<u32> {
        let (value,) = reply.get::<(glib::Variant,)>()?;
        portal_number(&value)
    }

    /// The number a portal setting holds, inside as many variants as it comes in: `Read` wraps
    /// it in one more than `ReadOne` and `SettingChanged`.
    fn portal_number(value: &glib::Variant) -> Option<u32> {
        let mut value = value.clone();
        while let Some(inner) = value.as_variant() {
            value = inner;
        }
        value.get::<u32>()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn portal_numbers_come_in_one_variant_or_two() {
            let one = 1u32.to_variant().to_variant();
            assert_eq!(portal_number(&one), Some(1));
            assert_eq!(
                portal_number(&one.to_variant()),
                Some(1),
                "as `Read` gives it"
            );
            assert_eq!(portal_number(&"dark".to_variant().to_variant()), None);
            let reply = glib::Variant::tuple_from_iter([2u32.to_variant().to_variant()]);
            assert_eq!(reply_number(&reply), Some(2));
        }
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::rc::Rc;

    use windows::core::{w, BOOL};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
    };
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, SetTimer, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
        SPI_GETHIGHCONTRAST, SPI_GETSCREENREADER, SYSTEM_PARAMETERS_INFO_ACTION,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_NCACTIVATE, WM_NCDESTROY, WM_SETTINGCHANGE,
    };

    use super::OsAppearance;

    /// How often the appearance is read again, in milliseconds.
    const POLL_MS: u32 = 1000;
    /// Marks the window subclass that keeps a forced title bar theme.
    const KEEP_THEME: usize = 0x5457_4d4e;
    /// The dark mode attribute's number before Windows 10 20H1 named it.
    const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(19);

    struct Watch {
        on_change: Box<dyn Fn(OsAppearance)>,
        last: Cell<OsAppearance>,
    }

    thread_local! {
        /// The watch `watch` started, on the main thread, which the timer runs on.
        static WATCH: RefCell<Option<Rc<Watch>>> = const { RefCell::new(None) };
    }

    pub fn read() -> OsAppearance {
        let mut contrast = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure outlives the call, which fills no more than its stated size.
        let high_contrast = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                Some(&mut contrast as *mut HIGHCONTRASTW as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .is_ok()
            && contrast.dwFlags.contains(HCF_HIGHCONTRASTON);
        OsAppearance {
            dark: apps_use_dark(),
            reduce_motion: system_flag(SPI_GETCLIENTAREAANIMATION) == Some(false),
            increase_contrast: high_contrast,
            screen_reader: system_flag(SPI_GETSCREENREADER) == Some(true),
        }
    }

    /// Whether apps are to be dark: Settings ▸ Personalization ▸ Colors. Light when unset.
    fn apps_use_dark() -> bool {
        let mut light = 1u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: the value and its size outlive the call, which writes no more than `size`.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut light as *mut u32 as *mut c_void),
                Some(&mut size),
            )
        };
        read.is_ok() && light == 0
    }

    /// A yes-or-no system setting, `None` when it can't be read.
    fn system_flag(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<bool> {
        let mut value = BOOL(0);
        // SAFETY: the flag outlives the call, which writes one BOOL.
        unsafe {
            SystemParametersInfoW(
                action,
                0,
                Some(&mut value as *mut BOOL as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .ok()?;
        Some(value.as_bool())
    }

    pub fn watch(on_change: impl Fn(OsAppearance) + 'static) -> OsAppearance {
        let current = read();
        let watch = Rc::new(Watch {
            on_change: Box::new(on_change),
            last: Cell::new(current),
        });
        WATCH.with(|cell| *cell.borrow_mut() = Some(watch));
        // A thread timer: its WM_TIMER comes through the main thread's message loop, which
        // calls `tick` there, for the rest of the app's life.
        // SAFETY: `tick` has the signature a timer procedure needs.
        unsafe { SetTimer(None, 0, POLL_MS, Some(tick)) };
        current
    }

    /// Reads the appearance again and reports it if it changed.
    unsafe extern "system" fn tick(_window: HWND, _message: u32, _timer: usize, _time: u32) {
        let Some(watch) = WATCH.with(|cell| cell.borrow().clone()) else {
            return;
        };
        let now = read();
        if watch.last.replace(now) != now {
            (watch.on_change)(now);
        }
    }

    pub fn set_window_theme(hwnd: HWND, dark: Option<bool>) {
        apply(hwnd, dark.unwrap_or_else(apps_use_dark));
        // Tao draws a window that follows the OS in the OS's theme whenever a setting changes:
        // a forced theme is drawn again after it, and a followed one left to it.
        let forced = match dark {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        // SAFETY: `hwnd` is a live window of this thread; the subclass removes itself when the
        // window goes, and setting it again only updates its value.
        unsafe {
            if forced == 0 {
                let _ = RemoveWindowSubclass(hwnd, Some(keep_theme), KEEP_THEME);
            } else {
                let _ = SetWindowSubclass(hwnd, Some(keep_theme), KEEP_THEME, forced);
            }
        }
    }

    /// Draws the title bar dark or light now.
    fn apply(hwnd: HWND, dark: bool) {
        let value = BOOL::from(dark);
        let size = std::mem::size_of::<BOOL>() as u32;
        let value = &value as *const BOOL as *const c_void;
        // SAFETY: `hwnd` is a live window of this thread, the value outlives the calls, and
        // `DefWindowProcW` only redraws its title bar as active or inactive, as it is.
        unsafe {
            if DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, value, size).is_err() {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                    value,
                    size,
                );
            }
            // Windows 10 redraws the title bar only when the window is activated or left.
            let active = GetActiveWindow() == hwnd;
            DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(usize::from(!active)), LPARAM(0));
            DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(usize::from(active)), LPARAM(0));
        }
    }

    /// Draws a forced theme again after a setting changed, `forced` 1 for light and 2 for dark.
    unsafe extern "system" fn keep_theme(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        forced: usize,
    ) -> LRESULT {
        // SAFETY: Windows calls this for `hwnd`'s messages, on its thread, and the subclass is
        // removed before the window is gone.
        unsafe {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            match message {
                WM_SETTINGCHANGE => apply(hwnd, forced == 2),
                WM_NCDESTROY => {
                    let _ = RemoveWindowSubclass(hwnd, Some(keep_theme), KEEP_THEME);
                }
                _ => {}
            }
            result
        }
    }
}
