//! The app menu (UI-01). Items and shortcuts come from the keymap, and follow it when the user
//! rebinds one (SET-05).
//!
//! Menu actions go to the terminal window the user last focused, whose frontend decides what they
//! mean. Only actions that need no window are handled here, and those the Settings window takes
//! while it is in front: editing its fields and closing it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{
    AboutMetadata, CheckMenuItem, CheckMenuItemBuilder, IsMenuItem, Menu, MenuBuilder, MenuEvent,
    MenuItem, MenuItemBuilder, MenuItemKind, PredefinedMenuItem, SubmenuBuilder, HELP_SUBMENU_ID,
    WINDOW_SUBMENU_ID,
};

use tauri::{AppHandle, Emitter, EventTarget, Listener, Manager, Wry};

use crate::app::windows;
use crate::settings::keymap::{self, Style};
use crate::settings::{
    AnimationSetting, Change, CommandLineEditing, Settings, SettingsStore, ThemeSetting,
};

/// The Theme setting's menu items (THM-01), in menu order.
const THEMES: [(&str, ThemeSetting); 3] = [
    ("theme-system", ThemeSetting::System),
    ("theme-dark", ThemeSetting::Dark),
    ("theme-light", ThemeSetting::Light),
];

/// The Animations setting's menu items (ANI-05), in menu order.
const ANIMATIONS: [(&str, AnimationSetting); 4] = [
    ("animations-system", AnimationSetting::System),
    ("animations-full", AnimationSetting::Full),
    ("animations-reduced", AnimationSetting::Reduced),
    ("animations-off", AnimationSetting::Off),
];

/// The app menu. It is built again, rather than changed, when a shortcut changes: muda can give
/// an item a shortcut but can't take one away.
pub struct MenuHandles {
    /// The items of the menu as last built.
    items: Mutex<Option<Items>>,
    /// The active tab's smart command line, as its window last said.
    tab: Mutex<TabLine>,
    /// How many terminal windows are open, for Merge All Windows.
    windows: AtomicUsize,
    /// The Settings window is recording a shortcut: the menu's shortcuts go to it as the keys
    /// recorded, rather than running their actions.
    recording: AtomicBool,
    /// The focused window is in full screen.
    full_screen: AtomicBool,
}

/// Menu items whose state follows settings, or the active tab.
struct Items {
    /// Show Tab Bar or Hide Tab Bar, as macOS names it: the Always Show Tab Bar setting (UI-02).
    tab_bar: MenuItem<Wry>,
    move_tab_to_new_window: MenuItem<Wry>,
    merge_all_windows: MenuItem<Wry>,
    hide_settings_notice: MenuItem<Wry>,
    /// Enter Full Screen or Exit Full Screen; none while a shortcut is recorded on a Mac.
    full_screen: Option<FullScreen>,
    themes: Vec<CheckMenuItem<Wry>>,
    animations: Vec<CheckMenuItem<Wry>>,
    smooth_cursor: CheckMenuItem<Wry>,
    /// Only a Mac has Secure Keyboard Entry.
    secure_keyboard_entry: Option<CheckMenuItem<Wry>>,
    smart_command_line: CheckMenuItem<Wry>,
    smart_command_line_tab: CheckMenuItem<Wry>,
    vim_mode: CheckMenuItem<Wry>,
}

/// Enter or Exit Full Screen: AppKit's own item on a Mac, which gets the system's key; the app's
/// own elsewhere, which Linux and Windows have none of.
enum FullScreen {
    Native(PredefinedMenuItem<Wry>),
    Own(MenuItem<Wry>),
}

impl FullScreen {
    fn set_text(&self, text: &str) {
        let _ = match self {
            FullScreen::Native(item) => item.set_text(text),
            FullScreen::Own(item) => item.set_text(text),
        };
    }
}

/// The focused window as its page last said: where its active tab's smart command line stands
/// (SCL-06), and how many tabs it has.
#[derive(Clone, Copy, Debug)]
struct TabLine {
    /// Its shell can have one: it runs with integration.
    available: bool,
    /// The tab has it on.
    on: bool,
    tabs: usize,
}

/// What the items about windows, tabs and the settings notice say, and which can be chosen, as
/// macOS has them (USA-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowItems {
    /// The tab bar shows, so the item reads Hide Tab Bar.
    tab_bar_shown: bool,
    /// The tab bar can be shown or hidden: a window with several tabs always shows it.
    tab_bar_enabled: bool,
    move_tab_to_new_window: bool,
    merge_all_windows: bool,
    hide_settings_notice: bool,
}

/// The items' state for a focused window of `tabs` tabs among `windows` terminal windows.
fn window_items(tabs: usize, windows: usize, settings: &Settings, notice: bool) -> WindowItems {
    WindowItems {
        tab_bar_shown: settings.always_show_tab_bar || tabs > 1,
        tab_bar_enabled: tabs == 1,
        move_tab_to_new_window: tabs > 1,
        merge_all_windows: windows > 1,
        hide_settings_notice: notice,
    }
}

impl MenuHandles {
    /// Brings every check item in line with `settings`. A check item toggles itself when
    /// chosen, so every one is set, the chosen one included.
    fn sync(&self, settings: &Settings) {
        let tab = *self.tab.lock().unwrap();
        if let Some(items) = &*self.items.lock().unwrap() {
            items.sync(settings, tab);
        }
    }

    fn sync_tab(&self, settings: &Settings) {
        let tab = *self.tab.lock().unwrap();
        if let Some(items) = &*self.items.lock().unwrap() {
            items.sync_tab(settings, tab);
        }
    }

    /// Brings the items about windows, tabs and the settings notice in line.
    fn sync_windows(&self, settings: &Settings, notice: bool) {
        let tab = *self.tab.lock().unwrap();
        let windows = self.windows.load(Ordering::SeqCst);
        if let Some(items) = &*self.items.lock().unwrap() {
            items.sync_windows(window_items(tab.tabs, windows, settings, notice));
        }
    }
}

impl Items {
    fn sync(&self, settings: &Settings, tab: TabLine) {
        for (item, &(_, theme)) in self.themes.iter().zip(&THEMES) {
            let _ = item.set_checked(settings.theme == theme);
        }
        for (item, &(_, animations)) in self.animations.iter().zip(&ANIMATIONS) {
            let _ = item.set_checked(settings.animations == animations);
        }
        let _ = self.smooth_cursor.set_checked(settings.smooth_cursor);
        if let Some(item) = &self.secure_keyboard_entry {
            let _ = item.set_checked(settings.secure_keyboard_entry);
        }
        let _ = self
            .smart_command_line
            .set_checked(settings.smart_command_line);
        let _ = self
            .vim_mode
            .set_checked(settings.command_line_editing == CommandLineEditing::Vim);
        self.sync_tab(settings, tab);
    }

    /// The tab's item is checked while the tab has the smart command line, and can be chosen
    /// only while the setting is on and the tab's shell can have it.
    fn sync_tab(&self, settings: &Settings, tab: TabLine) {
        let enabled = settings.smart_command_line && tab.available;
        let _ = self.smart_command_line_tab.set_enabled(enabled);
        let _ = self.smart_command_line_tab.set_checked(enabled && tab.on);
    }

    fn sync_windows(&self, state: WindowItems) {
        let _ = self.tab_bar.set_text(if state.tab_bar_shown {
            "Hide Tab Bar"
        } else {
            "Show Tab Bar"
        });
        let _ = self.tab_bar.set_enabled(state.tab_bar_enabled);
        let _ = self
            .move_tab_to_new_window
            .set_enabled(state.move_tab_to_new_window);
        let _ = self.merge_all_windows.set_enabled(state.merge_all_windows);
        let _ = self
            .hide_settings_notice
            .set_enabled(state.hide_settings_notice);
    }

    /// The item says what it will do, as macOS's own apps' does (USA-02).
    fn sync_full_screen(&self, on: bool) {
        if let Some(item) = &self.full_screen {
            item.set_text(if on {
                "Exit Full Screen"
            } else {
                "Enter Full Screen"
            });
        }
    }
}

/// Whether the settings notice shows in the windows (SET-03): there are problems the user hasn't
/// dismissed.
fn notice_shows(app: &AppHandle) -> bool {
    let problems = app.state::<SettingsStore>().problems();
    !problems.problems.is_empty() && !problems.dismissed
}

/// The Settings section that shows the first problem the notice names, while it shows, so ⌘,
/// leads to it from the keyboard (USA-01).
fn problem_section(app: &AppHandle) -> Option<String> {
    if !notice_shows(app) {
        return None;
    }
    let problems = app.state::<SettingsStore>().problems();
    let key = &problems.problems.first()?.key;
    key.split_once('.').map(|(section, _)| section.to_owned())
}

/// Brings the window and notice items in line with the app as it is now.
fn sync_windows(app: &AppHandle) {
    let handles = app.state::<MenuHandles>();
    handles.sync_windows(&app.state::<SettingsStore>().get(), notice_shows(app));
}

/// Counts the terminal windows again, leaving out `closing`, which is going (USA-02).
pub fn windows_changed(app: &AppHandle, closing: Option<&str>) {
    let Some(handles) = app.try_state::<MenuHandles>() else {
        return;
    };
    let open = app
        .webview_windows()
        .keys()
        .filter(|label| windows::is_terminal(label) && Some(label.as_str()) != closing)
        .count();
    handles.windows.store(open, Ordering::SeqCst);
    sync_windows(app);
}

/// The focused window went into full screen or out of it, or another window was focused.
pub fn full_screen_changed(app: &AppHandle, on: bool) {
    let Some(handles) = app.try_state::<MenuHandles>() else {
        return;
    };
    handles.full_screen.store(on, Ordering::SeqCst);
    let items = handles.items.lock().unwrap();
    if let Some(items) = &*items {
        items.sync_full_screen(on);
    }
}

/// Builds the menu and sets it as the app menu.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    rebuild(app)
}

/// Keeps the menu's state, from before the menu is built, for the windows that ask about it.
pub fn manage(app: &AppHandle) {
    app.manage(MenuHandles {
        items: Mutex::new(None),
        tab: Mutex::new(TabLine {
            available: false,
            on: true,
            tabs: 1,
        }),
        windows: AtomicUsize::new(1),
        recording: AtomicBool::new(false),
        full_screen: AtomicBool::new(false),
    });
    // Hide Settings Notice can be chosen while the notice shows.
    let handle = app.clone();
    app.listen("settings-problems", move |_| {
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || sync_windows(&app));
    });
}

/// Builds the menu from the settings as they are, and sets it as the app menu.
fn rebuild(app: &AppHandle) -> tauri::Result<()> {
    let handles = app.state::<MenuHandles>();
    let settings = app.state::<SettingsStore>().get();
    let items = build(app, &settings, handles.recording.load(Ordering::SeqCst))?;
    items.sync_tab(&settings, *handles.tab.lock().unwrap());
    items.sync_full_screen(handles.full_screen.load(Ordering::SeqCst));
    *handles.items.lock().unwrap() = Some(items);
    sync_windows(app);
    Ok(())
}

/// Builds the menu with the shortcuts of `settings`, and sets it as the app menu.
///
/// While `recording`, the items macOS runs itself (Quit, Hide, Paste…) are our own items with the
/// same text and keys, so that their keys come to [`handle`] as well, to be recorded.
fn build(app: &AppHandle, settings: &Settings, recording: bool) -> tauri::Result<Items> {
    let bindings = keymap::bindings(&settings.keymap);
    let name = app.package_info().name.clone();

    let accelerator = |id: &str| keymap::find(&bindings, id).accelerator.clone();
    let labelled = |id: &str, label: &str| -> tauri::Result<MenuItem<Wry>> {
        let mut builder = MenuItemBuilder::with_id(id, label);
        if let Some(accelerator) = accelerator(id) {
            builder = builder.accelerator(accelerator);
        }
        builder.build(app)
    };
    let item = |id: &str| labelled(id, keymap::find(&bindings, id).label);
    let native = |id: &str,
                  label: &str,
                  make: &dyn Fn() -> tauri::Result<PredefinedMenuItem<Wry>>|
     -> tauri::Result<Box<dyn IsMenuItem<Wry>>> {
        Ok(if recording {
            Box::new(labelled(id, label)?)
        } else {
            Box::new(make()?)
        })
    };
    let check = |id: &str, label: &str, checked: bool| -> tauri::Result<CheckMenuItem<Wry>> {
        let mut builder = CheckMenuItemBuilder::with_id(id, label).checked(checked);
        if let Some(accelerator) = accelerator(id) {
            builder = builder.accelerator(accelerator);
        }
        builder.build(app)
    };

    let about = AboutMetadata {
        name: Some(name.clone()),
        version: Some(app.package_info().version.to_string()),
        copyright: app.config().bundle.copyright.clone(),
        icon: app.default_window_icon().cloned(),
        ..Default::default()
    };
    // Item texts name the app explicitly so they read "Twominal" in dev builds too.
    let about = PredefinedMenuItem::about(app, Some(&format!("About {name}")), Some(about))?;
    // A Mac has the app's own menu; Linux and Windows keep its items in Shell and Help.
    let mac = Style::HERE == Style::Mac;
    // As in Terminal, where it is most found (SEC-07).
    let secure_keyboard_entry = mac
        .then(|| {
            check(
                "secure-keyboard-entry",
                keymap::find(&bindings, "secure-keyboard-entry").label,
                settings.secure_keyboard_entry,
            )
        })
        .transpose()?;
    let app_menu = match &secure_keyboard_entry {
        Some(secure_keyboard_entry) => Some(
            SubmenuBuilder::new(app, &name)
                .item(&about)
                .separator()
                .item(&item("settings")?)
                .separator()
                .item(secure_keyboard_entry)
                .separator()
                .item(&PredefinedMenuItem::services(app, None)?)
                .separator()
                .item(&*native("hide", &format!("Hide {name}"), &|| {
                    PredefinedMenuItem::hide(app, Some(&format!("Hide {name}")))
                })?)
                .item(&*native("hide-others", "Hide Others", &|| {
                    PredefinedMenuItem::hide_others(app, None)
                })?)
                .item(&PredefinedMenuItem::show_all(app, None)?)
                .separator()
                .item(&*native("quit", &format!("Quit {name}"), &|| {
                    PredefinedMenuItem::quit(app, Some(&format!("Quit {name}")))
                })?)
                .build()?,
        ),
        None => None,
    };

    let smart_command_line = check(
        "smart-command-line",
        keymap::find(&bindings, "smart-command-line").label,
        settings.smart_command_line,
    )?;
    let smart_command_line_tab = check(
        "smart-command-line-tab",
        keymap::find(&bindings, "smart-command-line-tab").label,
        false,
    )?;
    smart_command_line_tab.set_enabled(false)?;
    let vim_mode = check(
        "vim-mode",
        keymap::find(&bindings, "vim-mode").label,
        settings.command_line_editing == CommandLineEditing::Vim,
    )?;
    // Custom close items: the predefined Close Window would take ⌘W from Close Tab.
    let mut shell = SubmenuBuilder::new(app, "Shell")
        .item(&item("new-window")?)
        .item(&item("new-tab")?)
        .item(&item("new-private-tab")?)
        .separator()
        .item(&smart_command_line)
        .item(&smart_command_line_tab)
        .item(&vim_mode)
        .item(&item("clear-history")?)
        .item(&item("abbreviations")?)
        .separator()
        .item(&item("close-tab")?)
        .item(&item("close-window")?);
    if !mac {
        shell = shell
            .separator()
            .item(&item("settings")?)
            .separator()
            .item(&labelled("quit", &format!("Quit {name}"))?);
    }
    let shell = shell.build()?;

    let find = SubmenuBuilder::new(app, "Find")
        .item(&item("find")?)
        .item(&item("find-next")?)
        .item(&item("find-previous")?)
        .build()?;
    // Undo and Redo act on the smart command line (SCL-51, SCL-60), so they are our own items.
    // Off the Mac, Paste is too: the system's would take Ctrl+V from the terminal.
    let mut edit = SubmenuBuilder::new(app, "Edit")
        .item(&item("undo")?)
        .item(&item("redo")?)
        .separator();
    if mac {
        edit = edit.item(&*native("cut", "Cut", &|| {
            PredefinedMenuItem::cut(app, None)
        })?);
    }
    let paste: Box<dyn IsMenuItem<Wry>> = if mac {
        native("paste", "Paste", &|| PredefinedMenuItem::paste(app, None))?
    } else {
        Box::new(item("paste")?)
    };
    let edit = edit
        .item(&item("copy")?)
        .item(&*paste)
        .item(&item("select-all")?)
        .item(&item("copy-mode")?)
        .separator()
        .item(&find)
        .build()?;

    let tab_bar = item("always-show-tab-bar")?;
    // Within View ▸ Theme and View ▸ Animations the items need no prefix of their own.
    let choice = |id: &str, prefix: &str, checked: bool| {
        let label = keymap::find(&bindings, id).label;
        check(id, label.strip_prefix(prefix).unwrap_or(label), checked)
    };
    let themes = THEMES
        .iter()
        .map(|&(id, theme)| choice(id, "Theme: ", settings.theme == theme))
        .collect::<tauri::Result<Vec<_>>>()?;
    let mut theme = SubmenuBuilder::new(app, "Theme");
    for item in &themes {
        theme = theme.item(item);
    }
    let animations = ANIMATIONS
        .iter()
        .map(|&(id, setting)| choice(id, "Animations: ", settings.animations == setting))
        .collect::<tauri::Result<Vec<_>>>()?;
    let smooth_cursor = check(
        "smooth-cursor",
        keymap::find(&bindings, "smooth-cursor").label,
        settings.smooth_cursor,
    )?;
    let mut motion = SubmenuBuilder::new(app, "Animations");
    for item in &animations {
        motion = motion.item(item);
    }
    let motion = motion.separator().item(&smooth_cursor).build()?;
    // The scrollback from the keyboard, as in Terminal.app (USA-01).
    let scroll = SubmenuBuilder::new(app, "Scroll")
        .item(&item("scroll-to-top")?)
        .item(&item("scroll-to-bottom")?)
        .item(&item("page-up")?)
        .item(&item("page-down")?)
        .item(&item("line-up")?)
        .item(&item("line-down")?)
        .build()?;
    let hide_settings_notice = item("hide-settings-notice")?;
    // AppKit's own, so it gets the system's key, but its title is ours to keep right.
    let full_screen = if !mac {
        Some(FullScreen::Own(labelled(
            "fullscreen",
            "Enter Full Screen",
        )?))
    } else if !recording {
        Some(FullScreen::Native(PredefinedMenuItem::fullscreen(
            app,
            Some("Enter Full Screen"),
        )?))
    } else {
        None
    };
    let full_screen_item: Box<dyn IsMenuItem<Wry>> = match &full_screen {
        Some(FullScreen::Native(item)) => Box::new(item.clone()),
        Some(FullScreen::Own(item)) => Box::new(item.clone()),
        None => Box::new(labelled("fullscreen", "Enter Full Screen")?),
    };
    let view = SubmenuBuilder::new(app, "View")
        .item(&tab_bar)
        .separator()
        .item(&item("zoom-in")?)
        .item(&item("zoom-out")?)
        .item(&item("zoom-reset")?)
        .item(&item("font-settings")?)
        .separator()
        .item(&scroll)
        .separator()
        .item(&theme.build()?)
        .item(&motion)
        .item(&hide_settings_notice)
        .separator()
        .item(&*full_screen_item)
        .build()?;

    let mut go_to_tab = SubmenuBuilder::new(app, "Go to Tab");
    for n in 1..=9 {
        go_to_tab = go_to_tab.item(&item(&format!("select-tab-{n}"))?);
    }
    // In the order macOS gives a window's tabs (USA-02).
    let move_tab_to_new_window = item("move-tab-to-new-window")?;
    let merge_all_windows = item("merge-all-windows")?;
    let mut window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "Window");
    window = if mac {
        window
            .item(&*native("minimize", "Minimize", &|| {
                PredefinedMenuItem::minimize(app, None)
            })?)
            .maximize()
    } else {
        window.item(&item("minimize")?)
    };
    let mut window = window
        .separator()
        .item(&item("show-prev-tab")?)
        .item(&item("show-next-tab")?)
        .item(&move_tab_to_new_window)
        .item(&merge_all_windows)
        .separator()
        .item(&item("prev-tab")?)
        .item(&item("next-tab")?)
        .item(&go_to_tab.build()?)
        .item(&item("move-tab-left")?)
        .item(&item("move-tab-right")?);
    if mac {
        window = window
            .separator()
            .item(&PredefinedMenuItem::bring_all_to_front(app, None)?);
    }
    let window = window.build()?;

    let mut help = SubmenuBuilder::with_id(app, HELP_SUBMENU_ID, "Help")
        .item(&item("keyboard-shortcuts")?)
        .item(&item("welcome-tour")?);
    if !mac {
        help = help.separator().item(&about);
    }
    let help = help.build()?;

    let mut menu = MenuBuilder::new(app);
    if let Some(app_menu) = &app_menu {
        menu = menu.item(app_menu);
    }
    let menu: Menu<Wry> = menu
        .items(&[&shell, &edit, &view, &window, &help])
        .build()?;
    app.set_menu(menu)?;
    Ok(Items {
        tab_bar,
        move_tab_to_new_window,
        merge_all_windows,
        hide_settings_notice,
        full_screen,
        themes,
        animations,
        smooth_cursor,
        secure_keyboard_entry,
        smart_command_line,
        smart_command_line_tab,
        vim_mode,
    })
}

/// Brings the menu in line with changed settings: its check items, and its shortcuts when the
/// user rebound one, which every window's Keyboard Shortcuts sheet hears of too (UI-06).
///
/// The menu changes on the main thread alone, where each item changes at once. A change made on
/// another thread, as the settings file's watcher, waits for the main thread while holding the
/// items' lock, which the main thread may be waiting for itself.
pub fn settings_changed(app: &AppHandle, change: &Change) {
    if app.try_state::<MenuHandles>().is_none() {
        return;
    }
    let rebound = change.before.keymap != change.after.keymap;
    let after = change.after.clone();
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let app = &handle;
        if !rebound {
            let handles = app.state::<MenuHandles>();
            handles.sync(&after);
            handles.sync_windows(&after, notice_shows(app));
            return;
        }
        if let Err(err) = rebuild(app) {
            eprintln!("Couldn’t rebuild the menu: {err}");
        }
        let _ = app.emit("keymap-changed", keymap::bindings(&after.keymap));
    });
}

/// While the Settings window records a shortcut, a key the menu has goes to the window as the
/// key recorded instead of running its action (SET-05), and keys the menu doesn't have reach the
/// page as they are. The menu keeps its shortcuts meanwhile, since a key equivalent no item
/// claims can still do what AppKit does with it, as ⌘W closing the window. Its native items are
/// rebuilt as our own, so that ⌘Q is recorded (and refused) rather than quitting.
#[tauri::command]
pub fn keymap_recording(app: AppHandle, on: bool) {
    let handles = app.state::<MenuHandles>();
    if handles.recording.swap(on, Ordering::SeqCst) != on {
        if let Err(err) = rebuild(&app) {
            eprintln!("Couldn’t rebuild the menu: {err}");
        }
    }
}

/// Stops recording, as when the Settings window closes or loses focus while recording.
pub fn keymap_restore(app: &AppHandle) {
    if app.try_state::<MenuHandles>().is_some() {
        keymap_recording(app.clone(), false);
    }
}

/// While recording, sends the accelerator of menu action `id` to the Settings window as the key
/// recorded. A click on the item while recording records its key too. Whether it was sent.
fn record(app: &AppHandle, id: &str) -> bool {
    let handles = app.state::<MenuHandles>();
    if !handles.recording.load(Ordering::SeqCst) || !windows::settings_in_front(app) {
        return false;
    }
    let settings = app.state::<SettingsStore>().get();
    let bindings = keymap::bindings(&settings.keymap);
    let Some(accelerator) = bindings
        .iter()
        .find(|binding| binding.id == id)
        .and_then(|binding| binding.accelerator.clone())
    else {
        return false;
    };
    // A check item checked itself when chosen.
    handles.sync(&settings);
    let _ = app.emit_to(
        EventTarget::webview_window(windows::SETTINGS),
        "keymap-recorded",
        accelerator,
    );
    true
}

/// The focused window's active tab: whether its shell can have the smart command line, and
/// whether the tab has it on; and how many tabs the window has. Sent when any of them changes,
/// the tab changes, or the window gains focus, so the menu shows the window it acts on.
#[tauri::command]
pub fn menu_sync_tab(app: AppHandle, available: bool, on: bool, tabs: Option<usize>) {
    let handles = app.state::<MenuHandles>();
    {
        let mut tab = handles.tab.lock().unwrap();
        *tab = TabLine {
            available,
            on,
            tabs: tabs.unwrap_or(tab.tabs),
        };
    }
    handles.sync_tab(&app.state::<SettingsStore>().get());
    sync_windows(&app);
}

/// Changes a setting from the menu. Every window hears of it through `settings-changed`, and
/// `appearance-changed` when it changes the look or the motion; the menu's check items follow in
/// `settings_changed`, the chosen one included, which checked itself.
fn change(app: &AppHandle, change: impl FnOnce(&mut Settings)) {
    app.state::<SettingsStore>().update(change);
}

/// The actions the Settings window takes while it is in front: editing its fields, closing it,
/// and moving between its sections as between tabs.
const SETTINGS_ACTIONS: [&str; 10] = [
    "copy",
    "select-all",
    "undo",
    "redo",
    "close-tab",
    "close-window",
    "prev-tab",
    "next-tab",
    "show-prev-tab",
    "show-next-tab",
];

/// Whether the Settings window takes action `id` while it is in front. Paste comes as an action
/// only off the Mac, where it is the app's own item.
fn for_settings(id: &str) -> bool {
    SETTINGS_ACTIONS.contains(&id) || id.starts_with("select-tab-") || id == "paste"
}

pub fn handle(app: &AppHandle, event: MenuEvent) {
    if first_of_two(event.id().as_ref(), Way::Menu) {
        activate(app, event.id().as_ref());
    }
}

/// Where a menu action came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// The menu: chosen, or its shortcut.
    Menu,
    /// A shortcut pressed in a page, which sent it on through [`menu_key`].
    Page,
}

/// How long after one way an action comes, it coming the other way is the same key press.
const SAME_PRESS: Duration = Duration::from_millis(150);

/// Whether action `id`, from `from`, is a press of its own rather than the other way the same
/// press came. Off the Mac, a shortcut may reach both the menu and the page, which can't tell
/// whether the menu had it; a key held down repeats one way only.
fn first_of_two(id: &str, from: Way) -> bool {
    static LAST: Mutex<Option<(String, Way, Instant)>> = Mutex::new(None);
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = Instant::now();
    let repeat = last.as_ref().is_some_and(|(last_id, last_from, at)| {
        last_id == id && *last_from != from && now.duration_since(*at) < SAME_PRESS
    });
    if repeat {
        *last = None;
        return false;
    }
    *last = Some((id.to_owned(), from, now));
    true
}

/// A menu item's ⌃ or ⌥ shortcut, pressed in a page (USA-02). WKWebView gives the page every key
/// without ⌘ first, and one the page leaves alone goes on up to the window, never to the menu: so
/// the page sends it here instead, and it does what choosing the item would. A disabled item does
/// nothing, and a check item changes as it would when chosen.
#[tauri::command]
pub fn menu_key(app: AppHandle, id: String) {
    let Some(item) = app
        .menu()
        .and_then(|menu| find_item(menu.items().ok()?, &id))
    else {
        return;
    };
    match item {
        MenuItemKind::MenuItem(item) if item.is_enabled().unwrap_or(false) => {}
        MenuItemKind::Check(item) if item.is_enabled().unwrap_or(false) => {
            let _ = item.set_checked(!item.is_checked().unwrap_or(false));
        }
        _ => return,
    }
    if first_of_two(&id, Way::Page) {
        activate(&app, &id);
    }
}

/// The item `id`, in `items` or the submenus in them.
fn find_item(items: Vec<MenuItemKind<Wry>>, id: &str) -> Option<MenuItemKind<Wry>> {
    items.into_iter().find_map(|item| match item {
        MenuItemKind::Submenu(submenu) => find_item(submenu.items().ok()?, id),
        item if item.id() == id => Some(item),
        _ => None,
    })
}

/// Does what choosing menu item `id` does.
fn activate(app: &AppHandle, id: &str) {
    if record(app, id) {
        return;
    }
    if id == "always-show-tab-bar" {
        // Show Tab Bar or Hide Tab Bar: the item says which.
        change(app, |settings| {
            settings.always_show_tab_bar = !settings.always_show_tab_bar
        });
        return;
    }
    if id == "hide-settings-notice" {
        app.state::<SettingsStore>().dismiss_problems();
        return;
    }
    if id == "merge-all-windows" {
        merge_all_windows(app);
        return;
    }
    // The app's own items off the Mac, where Linux and Windows have none for them.
    if id == "quit" {
        if windows::allow_quit(app) {
            app.exit(0);
        }
        return;
    }
    if matches!(id, "minimize" | "fullscreen") {
        let focused = app
            .webview_windows()
            .into_values()
            .find(|window| window.is_focused().unwrap_or(false));
        if let Some(window) = focused {
            let _ = if id == "minimize" {
                window.minimize()
            } else {
                window.set_fullscreen(!window.is_fullscreen().unwrap_or(false))
            };
        }
        return;
    }
    if let Some(&(_, theme)) = THEMES.iter().find(|(theme_id, _)| *theme_id == id) {
        // The Theme setting (THM-01): the title bars and sessions follow too.
        change(app, |settings| settings.theme = theme);
        return;
    }
    if let Some(&(_, animations)) = ANIMATIONS.iter().find(|(item_id, _)| *item_id == id) {
        change(app, |settings| settings.animations = animations);
        return;
    }
    if id == "smooth-cursor" {
        change(app, |settings| {
            settings.smooth_cursor = !settings.smooth_cursor
        });
        return;
    }
    if id == "secure-keyboard-entry" {
        change(app, |settings| {
            settings.secure_keyboard_entry = !settings.secure_keyboard_entry
        });
        return;
    }
    if id == "smart-command-line" {
        // Sessions started from now on run with integration or without (SCL-06).
        change(app, |settings| {
            settings.smart_command_line = !settings.smart_command_line
        });
        return;
    }
    if id == "vim-mode" {
        // Standard or Vim keys (VIM-01); every window switches its tabs at once.
        change(app, |settings| {
            settings.command_line_editing = match settings.command_line_editing {
                CommandLineEditing::Standard => CommandLineEditing::Vim,
                CommandLineEditing::Vim => CommandLineEditing::Standard,
            }
        });
        return;
    }
    if id == "smart-command-line-tab" {
        // The item toggled itself; the tab decides, and its window says so in `menu_sync_tab`.
        app.state::<MenuHandles>()
            .sync_tab(&app.state::<SettingsStore>().get());
    }

    // Settings and the dialogs it took over (SET-01). While the notice of invalid settings shows,
    // Settings opens where the first of them is (USA-01).
    let section = match id {
        "settings" => Some(problem_section(app)),
        "font-settings" => Some(Some("text".to_owned())),
        "abbreviations" => Some(Some("command-line".to_owned())),
        _ => None,
    };
    if let Some(section) = section {
        if let Err(err) = windows::open_settings(app, section.as_deref()) {
            eprintln!("Couldn’t open Settings: {err}");
        }
        return;
    }
    let settings_in_front = windows::settings_in_front(app);
    if settings_in_front && for_settings(id) {
        let _ = app.emit_to(
            EventTarget::webview_window(windows::SETTINGS),
            "menu-action",
            id,
        );
        return;
    }

    match windows::menu_target(app) {
        Some(label) => {
            // An action for a terminal, such as New Tab, brings its window to the front.
            if settings_in_front {
                if let Some(window) = app.get_webview_window(&label) {
                    let _ = window.set_focus();
                }
            }
            let _ = app.emit_to(EventTarget::webview_window(label), "menu-action", id);
        }
        None if matches!(id, "new-window" | "new-tab") => {
            let _ = windows::open(app, None);
        }
        None => {}
    }
}

/// Merge All Windows (USA-02): every other terminal window moves its tabs into the one the menu
/// acts on, which their pages do, as a dragged tab's would.
fn merge_all_windows(app: &AppHandle) {
    let Some(target) = windows::menu_target(app) else {
        return;
    };
    for label in app.webview_windows().keys() {
        if windows::is_terminal(label) && *label != target {
            let _ = app.emit_to(
                EventTarget::webview_window(label),
                "merge-into",
                target.clone(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::keymap::Kind;

    #[test]
    fn window_items_follow_macos() {
        let mut settings = Settings::default();
        let one = window_items(1, 1, &settings, false);
        assert_eq!(
            one,
            WindowItems {
                tab_bar_shown: false,
                tab_bar_enabled: true,
                move_tab_to_new_window: false,
                merge_all_windows: false,
                hide_settings_notice: false,
            },
            "Show Tab Bar; a lone tab is a window already; nothing to merge"
        );
        let several = window_items(3, 2, &settings, true);
        assert!(
            several.tab_bar_shown && !several.tab_bar_enabled,
            "Hide Tab Bar, greyed out"
        );
        assert!(several.move_tab_to_new_window && several.merge_all_windows);
        assert!(several.hide_settings_notice);
        settings.always_show_tab_bar = true;
        let shown = window_items(1, 1, &settings, false);
        assert!(shown.tab_bar_shown && shown.tab_bar_enabled, "Hide Tab Bar");
        assert!(
            !window_items(0, 0, &settings, false).tab_bar_enabled,
            "no window"
        );
    }

    #[test]
    fn the_settings_window_takes_only_actions_it_can_do() {
        let bindings = keymap::bindings(&Default::default());
        for id in SETTINGS_ACTIONS {
            assert_eq!(keymap::find(&bindings, id).kind, Kind::Custom, "{id}");
        }
        assert!(for_settings("select-tab-3"));
        assert!(for_settings("paste"));
        assert!(!for_settings("new-tab"));
        assert!(!for_settings("find"));
    }

    #[test]
    fn a_press_that_comes_both_ways_acts_once() {
        assert!(first_of_two("zoom-in", Way::Page));
        assert!(!first_of_two("zoom-in", Way::Menu), "the same press");
        assert!(first_of_two("zoom-in", Way::Menu), "the next press");
        assert!(first_of_two("zoom-in", Way::Menu), "held down, it repeats");
        assert!(first_of_two("zoom-out", Way::Page), "another action");
        std::thread::sleep(SAME_PRESS);
        assert!(first_of_two("zoom-out", Way::Menu), "later, another press");
    }
}
