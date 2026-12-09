//! Windows: creation, focus tracking, per-window bootstrap data, and saving and restoring them
//! across launches (TERM-18). Quitting asks first while programs run (TERM-13). The window in
//! front at launch shows the splash screen; no later window does (SPL-01, SPL-08).
//!
//! Each window is one webview with its own tab bar; native window tabbing stays off. Tabs are
//! owned by the window's frontend, sessions by `Sessions`. The Settings window (SET-01) is a
//! window of its own, one at most, and never the target of terminal actions.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::keymap::{self, Binding};
use crate::platform::keyboard::LayoutMap;
use crate::session::Sessions;
use crate::settings::{Appearance, Problems, Settings, SettingsStore, Theme};
use crate::state::{SavedWindow, StateStore, WindowFrame};

/// The tabs a new window opens with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Restore {
    /// Each tab's working directory, in order.
    pub tabs: Vec<PathBuf>,
    pub active: usize,
}

#[derive(Default)]
pub struct Windows {
    next: AtomicU32,
    /// The window focused last. Kept after it loses focus to a panel, like macOS's main window.
    focused: Mutex<Option<String>>,
    /// The tabs each new window starts with, until its page asks for them.
    restore: Mutex<HashMap<String, Restore>>,
    /// Each window's tabs as its frontend last reported them: session ids and the active index.
    tabs: Mutex<HashMap<String, (Vec<u64>, usize)>>,
    /// The current keyboard layout, for Option-as-Meta (TERM-12).
    keyboard: Mutex<LayoutMap>,
    /// The window showing the splash screen, until its page asks (SPL-01).
    splash: Mutex<Option<String>>,
    /// The user confirmed quitting with programs running.
    quit_confirmed: AtomicBool,
    /// The windows were saved for this quit.
    saved: AtomicBool,
}

impl Windows {
    pub fn focused(&self) -> Option<String> {
        self.focused.lock().unwrap().clone()
    }

    /// Records the terminal window focused last; the Settings window doesn't count.
    pub fn set_focused(&self, label: &str) {
        if is_terminal(label) {
            *self.focused.lock().unwrap() = Some(label.to_owned());
        }
    }

    pub fn forget(&self, label: &str) {
        let mut focused = self.focused.lock().unwrap();
        if focused.as_deref() == Some(label) {
            *focused = None;
        }
        self.restore.lock().unwrap().remove(label);
        self.tabs.lock().unwrap().remove(label);
    }

    pub fn set_keyboard_layout(&self, layout: LayoutMap) {
        *self.keyboard.lock().unwrap() = layout;
    }

    /// Whether `label` shows the splash screen. Answers yes once, so a reloaded page doesn't
    /// show it again.
    fn take_splash(&self, label: &str) -> bool {
        let mut splash = self.splash.lock().unwrap();
        if splash.as_deref() != Some(label) {
            return false;
        }
        *splash = None;
        true
    }
}

/// Opens the windows of a cold start: those saved at the last quit (TERM-18), or one new window
/// (TERM-01). The last one opened ends up in front and shows the splash screen, unless the user
/// turned it off (SPL-01, SPL-07).
pub fn open_at_launch(app: &AppHandle, saved: Vec<SavedWindow>) -> tauri::Result<()> {
    let splash = app.state::<SettingsStore>().get().show_splash;
    if saved.is_empty() {
        open_with(app, None, None, splash)?;
        return Ok(());
    }
    let last = saved.len() - 1;
    for (index, window) in saved.into_iter().enumerate() {
        reopen(app, window, splash && index == last)?;
    }
    Ok(())
}

/// Shows the splash layer from the page's first frame, before any of its scripts run.
const SPLASH_SCRIPT: &str = "document.documentElement.dataset.splash = \"\";";

/// Notes when the page draws its first frame, for the performance log (PERF-01). Only while
/// measurements are being recorded.
const FIRST_FRAME_SCRIPT: &str =
    "requestAnimationFrame((time) => { window.__twominalFirstFrame = time; });";

/// Opens a window whose first tab starts in `cwd`, or in the home directory. Never with the
/// splash screen (SPL-08).
pub fn open(app: &AppHandle, cwd: Option<PathBuf>) -> tauri::Result<WebviewWindow> {
    let restore = cwd.map(|cwd| Restore {
        tabs: vec![cwd],
        active: 0,
    });
    open_with(app, restore, None, false)
}

/// Reopens a window saved at the last quit.
fn reopen(app: &AppHandle, saved: SavedWindow, splash: bool) -> tauri::Result<WebviewWindow> {
    let frame = saved.frame.filter(|frame| on_screen(app, frame));
    let restore = (!saved.tabs.is_empty()).then(|| Restore {
        active: saved.active.min(saved.tabs.len() - 1),
        tabs: saved.tabs,
    });
    open_with(app, restore, frame, splash)
}

fn open_with(
    app: &AppHandle,
    restore: Option<Restore>,
    frame: Option<WindowFrame>,
    splash: bool,
) -> tauri::Result<WebviewWindow> {
    let windows = app.state::<Windows>();
    let label = format!("win-{}", windows.next.fetch_add(1, Ordering::Relaxed) + 1);
    if let Some(restore) = restore {
        windows
            .restore
            .lock()
            .unwrap()
            .insert(label.clone(), restore);
    }
    // The page starts in the current appearance; `appearance-changed` keeps it there.
    let store = app.state::<SettingsStore>();
    let appearance = store.appearance();
    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .initialization_script(appearance.init_script())
        .background_color(background(&appearance))
        .title(&app.package_info().name)
        .inner_size(800.0, 600.0)
        .min_inner_size(360.0, 200.0);
    if let Some(frame) = frame {
        builder = builder
            .position(frame.x, frame.y)
            .inner_size(frame.width.max(360.0), frame.height.max(200.0));
    }
    if crate::perf::enabled() {
        builder = builder.initialization_script(FIRST_FRAME_SCRIPT);
    }
    if splash {
        // In the page's first frame, already in the effective theme (SPL-02).
        builder = builder.initialization_script(SPLASH_SCRIPT);
        *windows.splash.lock().unwrap() = Some(label.clone());
    }
    let window = builder.build()?;
    crate::perf::mark("window-built");
    set_window_theme(&window, store.get().theme.forced());
    // A new window becomes key; its focus event can arrive before it is registered.
    windows.set_focused(&label);
    Ok(window)
}

/// Whether a saved window's top-left corner is on a connected display, so it can be reached.
fn on_screen(app: &AppHandle, frame: &WindowFrame) -> bool {
    app.available_monitors().is_ok_and(|monitors| {
        monitors.iter().any(|monitor| {
            let scale = monitor.scale_factor();
            let position = monitor.position().to_logical::<f64>(scale);
            let size = monitor.size().to_logical::<f64>(scale);
            (position.x..position.x + size.width).contains(&frame.x)
                && (position.y..position.y + size.height).contains(&frame.y)
        })
    })
}

/// Brings everything outside the pages into the effective appearance; the pages follow
/// `appearance-changed` themselves (THM-03). macOS draws the title bar in the window's
/// background colour, and its text and buttons dark or light as the window's own appearance
/// says. Sessions answer colour queries with the new colours from now on (THM-06).
pub fn apply_appearance(app: &AppHandle) {
    let store = app.state::<SettingsStore>();
    let appearance = store.appearance();
    let forced = store.get().theme.forced();
    let color = background(&appearance);
    for window in app.webview_windows().values() {
        let _ = window.set_background_color(Some(color));
        set_window_theme(window, forced);
    }
    app.state::<Sessions>()
        .set_palette(appearance.colors.terminal(), appearance.dark());
}

/// The colour a window shows before its page draws, and behind its title bar.
fn background(appearance: &Appearance) -> Color {
    let (r, g, b) = appearance.background();
    Color(r, g, b, 255)
}

/// Draws the window's title bar in a forced theme, or as the OS does with `None`.
fn set_window_theme(window: &WebviewWindow, forced: Option<Theme>) {
    #[cfg(target_os = "macos")]
    {
        let dark = forced.map(|theme| theme == Theme::Dark);
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            if let Ok(ns_window) = target.ns_window() {
                // SAFETY: the window is alive while `target` holds it, and this is the main
                // thread.
                unsafe { crate::platform::appearance::set_window_theme(ns_window, dark) };
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, forced);
}

/// The Settings window's label.
pub const SETTINGS: &str = "settings";

/// Whether `label` is a terminal window's, rather than the Settings window's.
fn is_terminal(label: &str) -> bool {
    label.starts_with("win-")
}

/// Opens the Settings window (SET-01) at `section`, or brings it to the front there if it is
/// open already.
pub fn open_settings(app: &AppHandle, section: Option<&str>) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        let _ = window.unminimize();
        window.show()?;
        window.set_focus()?;
        if let Some(section) = section {
            let _ = app.emit_to(
                EventTarget::webview_window(SETTINGS),
                "settings-show-section",
                section,
            );
        }
        return Ok(());
    }
    let store = app.state::<SettingsStore>();
    let appearance = store.appearance();
    // The section to start at, before the page's scripts run.
    let section = format!(
        "document.documentElement.dataset.section = {};",
        serde_json::to_string(section.unwrap_or("general")).unwrap_or_default()
    );
    let window = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
        .initialization_script(appearance.init_script())
        .initialization_script(&section)
        .background_color(background(&appearance))
        .title(format!("{} Settings", app.package_info().name))
        .inner_size(780.0, 580.0)
        .min_inner_size(620.0, 420.0)
        .maximizable(false)
        .center()
        .build()?;
    set_window_theme(&window, store.get().theme.forced());
    Ok(())
}

/// Whether the Settings window is the one in front.
pub fn settings_in_front(app: &AppHandle) -> bool {
    app.get_webview_window(SETTINGS)
        .is_some_and(|window| window.is_focused().unwrap_or(false))
}

/// The terminal window that menu actions go to: the focused one, or the one focused last while
/// something else, such as the About panel or the Settings window, has focus.
pub fn menu_target(app: &AppHandle) -> Option<String> {
    let open = app.webview_windows();
    open.iter()
        .filter(|(label, _)| is_terminal(label))
        .find(|(_, window)| window.is_focused().unwrap_or(false))
        .map(|(label, _)| label.clone())
        .or_else(|| {
            app.state::<Windows>()
                .focused()
                .filter(|label| open.contains_key(label))
        })
}

/// Saves the open windows, their tabs' directories and their frames for the next launch
/// (TERM-18). Windows closed before quitting are not reopened. Runs once per quit.
pub fn save_for_relaunch(app: &AppHandle) {
    let windows = app.state::<Windows>();
    if windows.saved.swap(true, Ordering::SeqCst) {
        return;
    }
    let sessions = app.state::<Sessions>();
    let focused = windows.focused();
    let mut saved: Vec<(bool, u32, SavedWindow)> = Vec::new();
    for (label, (ids, active)) in windows.tabs.lock().unwrap().iter() {
        let Some(window) = app.get_webview_window(label) else {
            continue;
        };
        let mut tabs = Vec::new();
        let mut active_tab = 0;
        for (index, &id) in ids.iter().enumerate() {
            if let Some(cwd) = sessions.cwd(id) {
                if index == *active {
                    active_tab = tabs.len();
                }
                tabs.push(cwd);
            }
        }
        if tabs.is_empty() {
            continue;
        }
        let number = label
            .strip_prefix("win-")
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        let frontmost = focused.as_deref() == Some(label.as_str());
        saved.push((
            frontmost,
            number,
            SavedWindow {
                tabs,
                active: active_tab,
                frame: window_frame(&window),
            },
        ));
    }
    // Reopened in this order, so the window that was in front ends up in front again.
    saved.sort_by_key(|(frontmost, number, _)| (*frontmost, *number));
    let saved = saved.into_iter().map(|(_, _, window)| window).collect();
    if let Err(err) = app.state::<StateStore>().save_windows(saved) {
        eprintln!("Couldn’t save the open windows: {err}");
    }
}

fn window_frame(window: &WebviewWindow) -> Option<WindowFrame> {
    let scale = window.scale_factor().ok()?;
    let position = window.outer_position().ok()?.to_logical::<f64>(scale);
    let size = window.inner_size().ok()?.to_logical::<f64>(scale);
    Some(WindowFrame {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    })
}

/// Decides whether the app may quit now (TERM-13). With programs running it asks in the front
/// window instead, which quits through `app_quit` once confirmed.
pub fn allow_quit(app: &AppHandle) -> bool {
    let windows = app.state::<Windows>();
    if !windows.quit_confirmed.load(Ordering::SeqCst) {
        let busy = app.state::<Sessions>().busy_programs();
        if !busy.is_empty() {
            if let Some(label) = menu_target(app) {
                // A quit from the Dock may come while another app is in front.
                if let Some(window) = app.get_webview_window(&label) {
                    let _ = window.set_focus();
                }
                let _ = app.emit_to(EventTarget::webview_window(label), "confirm-quit", busy);
                return false;
            }
        }
    }
    save_for_relaunch(app);
    true
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInit {
    /// The tabs to open, or `None` for one tab in the home directory.
    restore: Option<Restore>,
    settings: Settings,
    appearance: Appearance,
    keymap: Vec<Binding>,
    keyboard_layout: LayoutMap,
    tour_pending: bool,
    /// What in the settings file wasn't valid, for the notice (SET-03).
    settings_problems: Problems,
    /// This window shows the splash screen (SPL-01).
    splash: bool,
    /// The app version, for the splash screen (SPL-10).
    version: String,
    debug: bool,
    /// Measurements are being recorded (`TWOMINAL_PERF`), so the page records its own.
    perf: bool,
}

/// Everything a window's frontend needs to start.
#[tauri::command]
pub fn window_init(
    app: AppHandle,
    window: WebviewWindow,
    windows: State<'_, Windows>,
    store: State<'_, SettingsStore>,
    state: State<'_, StateStore>,
) -> WindowInit {
    // The first page to ask finishes starting up, the keyboard layout included.
    crate::finish_setup_once(&app);
    let settings = store.get();
    WindowInit {
        restore: windows.restore.lock().unwrap().remove(window.label()),
        keymap: keymap::bindings(&settings.keymap),
        keyboard_layout: windows.keyboard.lock().unwrap().clone(),
        settings,
        appearance: store.appearance(),
        tour_pending: state.take_tour_pending(),
        settings_problems: store.problems(),
        splash: windows.take_splash(window.label()),
        version: app.package_info().version.to_string(),
        debug: cfg!(debug_assertions),
        perf: crate::perf::enabled(),
    }
}

/// Opens the Settings window, at `section` if one is given.
#[tauri::command]
pub fn settings_open(app: AppHandle, section: Option<String>) -> Result<(), String> {
    open_settings(&app, section.as_deref()).map_err(|err| err.to_string())
}

/// Opens a new window starting in the directory of session `cwd_from`.
#[tauri::command]
pub async fn window_open(
    app: AppHandle,
    sessions: State<'_, Sessions>,
    cwd_from: Option<u64>,
) -> Result<(), String> {
    let cwd = cwd_from.and_then(|id| sessions.cwd(id));
    open(&app, cwd).map(drop).map_err(|err| err.to_string())
}

/// Records a window's tabs, in order, for restoring after a relaunch.
#[tauri::command]
pub fn window_tabs_changed(
    window: WebviewWindow,
    windows: State<'_, Windows>,
    sessions: Vec<u64>,
    active: usize,
) {
    windows
        .tabs
        .lock()
        .unwrap()
        .insert(window.label().to_owned(), (sessions, active));
}

/// Quits after the user confirmed it with programs running.
#[tauri::command]
pub fn app_quit(app: AppHandle, windows: State<'_, Windows>) {
    windows.quit_confirmed.store(true, Ordering::SeqCst);
    save_for_relaunch(&app);
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_splash_shows_once_and_only_in_its_window() {
        let windows = Windows::default();
        assert!(
            !windows.take_splash("win-1"),
            "no splash until a launch window asks"
        );
        *windows.splash.lock().unwrap() = Some("win-2".into());
        assert!(!windows.take_splash("win-1"));
        assert!(windows.take_splash("win-2"));
        assert!(
            !windows.take_splash("win-2"),
            "a reload doesn't show it again"
        );
    }
    #[test]
    fn the_settings_window_is_never_a_terminal_target() {
        let windows = Windows::default();
        windows.set_focused("win-1");
        windows.set_focused(SETTINGS);
        assert_eq!(windows.focused().as_deref(), Some("win-1"));
    }
}
