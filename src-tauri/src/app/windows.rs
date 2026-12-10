//! Windows: creation, focus tracking, per-window bootstrap data, and saving and restoring them
//! across launches (TERM-18). Quitting asks first while programs run (TERM-13). The window in
//! front at launch shows the splash screen; no later window does (SPL-01, SPL-08).
//!
//! Each window is one webview with its own tab bar; native window tabbing stays off. Tabs are
//! owned by the window's frontend, sessions by `Sessions`. A tab can move to another window, or
//! to a new one, its shell running on (USA-02). The Settings window (SET-01) is a window of its
//! own, one at most, and never the target of terminal actions.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::webview::NewWindowResponse;
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, State, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::settings::keymap::{self, Binding};
use crate::platform::keyboard::LayoutMap;
use crate::session::Sessions;
use crate::settings::{Appearance, Problems, Settings, SettingsStore, Theme};
use crate::app::state::{SavedWindow, StateStore, WindowFrame};

/// The tabs a new window opens with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Restore {
    /// Each tab's working directory, in order.
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    /// Tabs moved here from another window, which open instead (USA-02).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub adopt: Vec<MovingTab>,
}

/// A tab on its way to another window (USA-02): its session, and what its page knew of it, which
/// the page of the window it goes to takes up as it is. A tab whose shell didn't start has no
/// session, only its error view to show again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovingTab {
    pub session: Option<u64>,
    pub state: serde_json::Value,
}

/// A point in logical points: on screen, from its top left, or in a page.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Where tabs move to.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MoveTo {
    /// Into the tab bar of window `label`, where it is at `x` in its page, or at its end.
    Window { label: String, x: Option<f64> },
    /// Into a new window. Dropped at `drop` on screen, it opens with the point `grab` of its
    /// page there, so the tab stays under the pointer; otherwise it opens a little below and
    /// to the right of the window it left.
    #[serde(rename_all = "camelCase")]
    NewWindow {
        drop: Option<Point>,
        grab: Option<Point>,
    },
}

/// What a window's page hears when tabs move in.
#[derive(Clone, Debug, Serialize)]
struct Adoption {
    tabs: Vec<MovingTab>,
    x: Option<f64>,
}

/// How long a tab may take to arrive in its new window before it goes back, as long as a
/// shell may take to start.
const MOVE_TIMEOUT: Duration = Duration::from_secs(10);

/// How far a window opened from another is placed below and to its right, as macOS cascades
/// windows.
const CASCADE: f64 = 22.0;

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
    /// The window whose tab bar a tab dragged from another is over, while it is (USA-02).
    drag_over: Mutex<Option<String>>,
    /// The user confirmed quitting with programs running.
    quit_confirmed: AtomicBool,
    /// The windows were saved for this quit.
    saved: AtomicBool,
}

impl Windows {
    fn next_label(&self) -> String {
        format!("win-{}", self.next.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Takes tabs `ids` out of window `label`'s, as they leave it.
    fn tabs_left(&self, label: &str, ids: &[u64]) {
        if let Some((tabs, active)) = self.tabs.lock().unwrap().get_mut(label) {
            let active_id = tabs.get(*active).copied();
            tabs.retain(|id| !ids.contains(id));
            *active = active_id
                .and_then(|id| tabs.iter().position(|&tab| tab == id))
                .unwrap_or(0);
        }
    }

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
        ..Restore::default()
    });
    open_with(app, restore, None, false)
}

/// Reopens a window saved at the last quit.
fn reopen(app: &AppHandle, saved: SavedWindow, splash: bool) -> tauri::Result<WebviewWindow> {
    let frame = saved.frame.filter(|frame| on_screen(app, frame));
    let restore = (!saved.tabs.is_empty()).then(|| Restore {
        active: saved.active.min(saved.tabs.len() - 1),
        tabs: saved.tabs,
        adopt: Vec::new(),
    });
    open_with(app, restore, frame, splash)
}

fn open_with(
    app: &AppHandle,
    restore: Option<Restore>,
    frame: Option<WindowFrame>,
    splash: bool,
) -> tauri::Result<WebviewWindow> {
    let label = app.state::<Windows>().next_label();
    open_labelled(app, label, restore, frame, splash)
}

fn open_labelled(
    app: &AppHandle,
    label: String,
    restore: Option<Restore>,
    frame: Option<WindowFrame>,
    splash: bool,
) -> tauri::Result<WebviewWindow> {
    let windows = app.state::<Windows>();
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
        .on_navigation(navigation_guard(app))
        .on_new_window(|_, _| NewWindowResponse::Deny)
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
pub fn is_terminal(label: &str) -> bool {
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
        .on_navigation(navigation_guard(app))
        .on_new_window(|_, _| NewWindowResponse::Deny)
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
    #[cfg(target_os = "macos")]
    {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            if let Ok(ns_window) = target.ns_window() {
                // SAFETY: the window is alive while `target` holds it, and this is the main
                // thread.
                unsafe { crate::platform::window::forbid_full_screen(ns_window) };
            }
        });
    }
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
    crate::app::finish_setup_once(&app);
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

/// Moves tabs from this window to another, or to a new one (USA-02), their shells running on.
/// Their sessions wait, parked, until the page they go to takes them up. Returns the window
/// they went to; if they can't go, they stay, and nothing changed.
#[tauri::command]
pub async fn tab_move(
    app: AppHandle,
    window: WebviewWindow,
    tabs: Vec<MovingTab>,
    to: MoveTo,
) -> Result<String, String> {
    let from = window.label().to_owned();
    if tabs.is_empty() {
        return Err("no tabs to move".into());
    }
    let ids: Vec<u64> = tabs.iter().filter_map(|tab| tab.session).collect();
    let windows = app.state::<Windows>();
    let sessions = app.state::<Sessions>();
    let target = match &to {
        MoveTo::Window { label, .. } => {
            if !is_terminal(label) || *label == from || app.get_webview_window(label).is_none() {
                return Err(format!("tabs can’t move to window {label}"));
            }
            label.clone()
        }
        MoveTo::NewWindow { .. } => windows.next_label(),
    };
    sessions.park(&ids, &from, &target)?;
    match to {
        MoveTo::Window { x, .. } => {
            let adoption = Adoption {
                tabs: tabs.clone(),
                x,
            };
            let _ = app.emit_to(EventTarget::webview_window(&target), "tabs-adopt", adoption);
            if let Some(target) = app.get_webview_window(&target) {
                let _ = target.set_focus();
            }
        }
        MoveTo::NewWindow { drop, grab } => {
            let frame = new_window_frame(&app, &window, drop, grab);
            let restore = Restore {
                active: tabs.len() - 1,
                adopt: tabs.clone(),
                ..Restore::default()
            };
            if let Err(err) = open_labelled(&app, target.clone(), Some(restore), frame, false) {
                sessions.unpark(&ids);
                return Err(err.to_string());
            }
        }
    }
    windows.tabs_left(&from, &ids);
    expire_move(app.clone(), tabs, target.clone(), Some(from));
    Ok(target)
}

/// Where a tab dragged out of `source` opens its new window: with the point `grab` of its page
/// at `drop` on screen, at the source's size; or, without them or off every screen, cascaded
/// from the source.
fn new_window_frame(
    app: &AppHandle,
    source: &WebviewWindow,
    drop: Option<Point>,
    grab: Option<Point>,
) -> Option<WindowFrame> {
    let frame = window_frame(source)?;
    // The new window's page starts as far below its top as the source's does.
    let (sender, receiver) = std::sync::mpsc::channel();
    let window = source.clone();
    let asked = source.run_on_main_thread(move || {
        let _ = sender.send(title_bar_height(&window));
    });
    let title = asked
        .ok()
        .and_then(|()| receiver.recv_timeout(Duration::from_secs(1)).ok())
        .unwrap_or(0.0);
    let dropped = drop.zip(grab).map(|(drop, grab)| WindowFrame {
        x: drop.x - grab.x,
        y: drop.y - grab.y - title,
        ..frame
    });
    dropped
        .filter(|dropped| on_screen(app, dropped))
        .or(Some(WindowFrame {
            x: frame.x + CASCADE,
            y: frame.y + CASCADE,
            ..frame
        }))
}

/// Gives tabs that haven't arrived in `to` a while after they left back to the window they
/// came from, `back`, if it is still open; and closes those that come back neither, so no
/// shell is left running with no tab.
fn expire_move(app: AppHandle, tabs: Vec<MovingTab>, to: String, back: Option<String>) {
    std::thread::spawn(move || {
        std::thread::sleep(MOVE_TIMEOUT);
        let sessions = app.state::<Sessions>();
        let ids: Vec<u64> = tabs.iter().filter_map(|tab| tab.session).collect();
        let left = sessions.unclaimed(&ids, &to);
        if left.is_empty() {
            return;
        }
        let back = back.filter(|label| app.get_webview_window(label).is_some());
        let Some(back) = back else {
            sessions.close_all(&left);
            return;
        };
        sessions.redirect(&left, &back);
        let tabs: Vec<MovingTab> = tabs
            .into_iter()
            .filter(|tab| tab.session.is_some_and(|id| left.contains(&id)))
            .collect();
        let _ = app.emit_to(
            EventTarget::webview_window(&back),
            "tabs-adopt",
            Adoption {
                tabs: tabs.clone(),
                x: None,
            },
        );
        expire_move(app.clone(), tabs, back, None);
    });
}

/// Another window's tab bar under a dragged tab: the window, and where the tab is in its page.
#[derive(Clone, Debug, Serialize)]
pub struct DragTarget {
    label: String,
    x: f64,
}

#[derive(Clone, Serialize)]
struct DragOver {
    x: f64,
}

/// A tab dragged out of this window's tab bar is at (`x`, `y`) on screen (USA-02). Returns the
/// other window whose tab bar strip is frontmost there, if any, and where the tab is in its
/// page; that window shows where the tab would go, and the one it left stops showing it.
#[tauri::command]
pub fn tab_drag_over(
    app: AppHandle,
    window: WebviewWindow,
    windows: State<'_, Windows>,
    x: f64,
    y: f64,
) -> Option<DragTarget> {
    let found = strip_at(&app, x, y).filter(|(label, _)| label != window.label());
    let label = found.as_ref().map(|(label, _)| label.clone());
    let left = std::mem::replace(&mut *windows.drag_over.lock().unwrap(), label.clone());
    if let Some(left) = left.filter(|left| Some(left) != label.as_ref()) {
        let _ = app.emit_to(EventTarget::webview_window(left), "tab-drag-leave", ());
    }
    let (label, x) = found?;
    let _ = app.emit_to(
        EventTarget::webview_window(&label),
        "tab-drag-over",
        DragOver { x },
    );
    Some(DragTarget { label, x })
}

/// The drag of a tab ended: no window shows where it would go any more.
#[tauri::command]
pub fn tab_drag_end(app: AppHandle, windows: State<'_, Windows>) {
    if let Some(left) = windows.drag_over.lock().unwrap().take() {
        let _ = app.emit_to(EventTarget::webview_window(left), "tab-drag-leave", ());
    }
}

/// How far below `window`'s top its page starts: its title bar's height. On the main thread.
fn title_bar_height(window: &WebviewWindow) -> f64 {
    #[cfg(target_os = "macos")]
    let height = window
        .ns_window()
        .ok()
        // SAFETY: the window is alive while `window` holds it; off the main thread this is None.
        .and_then(|ns_window| unsafe { crate::platform::window::title_bar_height(ns_window) });
    #[cfg(not(target_os = "macos"))]
    let height = {
        let _ = window;
        None
    };
    height.unwrap_or(0.0)
}

/// The terminal window whose tab bar strip is frontmost at (`x`, `y`) on screen, and the point's
/// x in its page. On the main thread, where synchronous commands run.
fn strip_at(app: &AppHandle, x: f64, y: f64) -> Option<(String, f64)> {
    use crate::platform::screen::{self, Rect, TAB_BAR_HEIGHT};

    let number = screen::window_number_at(x, y)?;
    app.webview_windows()
        .into_iter()
        .filter(|(label, _)| is_terminal(label))
        .find_map(|(label, window)| {
            #[cfg(target_os = "macos")]
            {
                let ns_window = window.ns_window().ok()?;
                // SAFETY: the window is alive while `window` holds it, and this is the main thread.
                if unsafe { screen::window_number(ns_window) } != Some(number) {
                    return None;
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = number;
            let scale = window.scale_factor().ok()?;
            let outer = window.outer_position().ok()?.to_logical::<f64>(scale);
            let size = window.inner_size().ok()?.to_logical::<f64>(scale);
            let title = title_bar_height(&window);
            let page = Rect {
                x: outer.x,
                y: outer.y + title,
                width: size.width,
                height: size.height - title,
            };
            let page_x = screen::in_strip(x, y, outer.y, page, TAB_BAR_HEIGHT)?;
            Some((label, page_x))
        })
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

/// Keeps a window's page on the app's own pages, and so everything shown or typed in it on the
/// Mac (SEC-01): nothing a page holds can send it somewhere else, nor open a window that would.
fn navigation_guard(app: &AppHandle) -> impl Fn(&Url) -> bool + Send + 'static {
    // `cargo tauri dev` may serve the pages from a server of its own.
    let dev = app
        .config()
        .build
        .dev_url
        .clone()
        .filter(|_| tauri::is_dev());
    move |url| stays_in_app(url, dev.as_ref())
}

fn stays_in_app(url: &Url, dev: Option<&Url>) -> bool {
    (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || dev.is_some_and(|dev| url.origin() == dev.origin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_never_leave_the_app() {
        let url = |text: &str| Url::parse(text).unwrap();
        assert!(stays_in_app(&url("tauri://localhost/index.html"), None));
        assert!(stays_in_app(
            &url("tauri://localhost/settings.html#text"),
            None
        ));
        for elsewhere in [
            "https://example.com/",
            "http://localhost/",
            "tauri://example.com/",
            "file:///etc/passwd",
            "about:blank",
            "data:text/html,hi",
        ] {
            assert!(!stays_in_app(&url(elsewhere), None), "SEC-01: {elsewhere}");
        }
        let dev = url("http://localhost:1430/");
        assert!(stays_in_app(
            &url("http://localhost:1430/index.html"),
            Some(&dev)
        ));
        assert!(!stays_in_app(&url("http://localhost:1431/"), Some(&dev)));
    }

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
    fn tabs_that_leave_are_no_longer_saved_with_their_window() {
        let windows = Windows::default();
        windows
            .tabs
            .lock()
            .unwrap()
            .insert("win-1".into(), (vec![4, 5, 6, 7], 2));
        windows.tabs_left("win-1", &[5]);
        assert_eq!(windows.tabs.lock().unwrap()["win-1"], (vec![4, 6, 7], 1));
        windows.tabs_left("win-1", &[6]);
        assert_eq!(
            windows.tabs.lock().unwrap()["win-1"],
            (vec![4, 7], 0),
            "the active tab left"
        );
        windows.tabs_left("win-2", &[1]);
    }

    #[test]
    fn a_move_says_where_tabs_go() {
        let to: MoveTo =
            serde_json::from_str(r#"{"kind":"window","label":"win-3","x":120.5}"#).unwrap();
        assert_eq!(
            to,
            MoveTo::Window {
                label: "win-3".into(),
                x: Some(120.5)
            }
        );
        let to: MoveTo = serde_json::from_str(
            r#"{"kind":"newWindow","drop":{"x":400,"y":300},"grab":{"x":60,"y":15}}"#,
        )
        .unwrap();
        assert_eq!(
            to,
            MoveTo::NewWindow {
                drop: Some(Point { x: 400.0, y: 300.0 }),
                grab: Some(Point { x: 60.0, y: 15.0 })
            }
        );
        let restore = Restore {
            adopt: vec![MovingTab {
                session: Some(3),
                state: serde_json::json!({"title": "vim"}),
            }],
            ..Restore::default()
        };
        assert_eq!(
            serde_json::to_value(&restore).unwrap(),
            serde_json::json!({"tabs": [], "active": 0, "adopt": [{"session": 3, "state": {"title": "vim"}}]})
        );
        assert!(
            serde_json::to_value(Restore::default()).unwrap()["adopt"].is_null(),
            "a window that adopts nothing says nothing of it"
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
