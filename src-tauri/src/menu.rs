//! The app menu (UI-01). Items and shortcuts come from the keymap, and follow it when the user
//! rebinds one (SET-05).
//!
//! Menu actions go to the terminal window the user last focused, whose frontend decides what they
//! mean. Only actions that need no window are handled here, and those the Settings window takes
//! while it is in front: editing its fields and closing it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::menu::{
    AboutMetadata, CheckMenuItem, CheckMenuItemBuilder, IsMenuItem, Menu, MenuBuilder, MenuEvent,
    MenuItem, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder, HELP_SUBMENU_ID,
    WINDOW_SUBMENU_ID,
};

use tauri::{AppHandle, Emitter, EventTarget, Manager, Wry};

use crate::keymap;
use crate::settings::{
    AnimationSetting, Change, CommandLineEditing, Settings, SettingsStore, ThemeSetting,
};
use crate::windows;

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
    /// The Settings window is recording a shortcut: the menu's shortcuts go to it as the keys
    /// recorded, rather than running their actions.
    recording: AtomicBool,
}

/// Menu items whose state follows settings, or the active tab.
struct Items {
    always_show_tab_bar: CheckMenuItem<Wry>,
    themes: Vec<CheckMenuItem<Wry>>,
    animations: Vec<CheckMenuItem<Wry>>,
    smooth_cursor: CheckMenuItem<Wry>,
    smart_command_line: CheckMenuItem<Wry>,
    smart_command_line_tab: CheckMenuItem<Wry>,
    vim_mode: CheckMenuItem<Wry>,
}

/// Where the active tab's smart command line stands (SCL-06).
#[derive(Clone, Copy, Debug)]
struct TabLine {
    /// Its shell can have one: it runs with integration.
    available: bool,
    /// The tab has it on.
    on: bool,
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
}

impl Items {
    fn sync(&self, settings: &Settings, tab: TabLine) {
        let _ = self
            .always_show_tab_bar
            .set_checked(settings.always_show_tab_bar);
        for (item, &(_, theme)) in self.themes.iter().zip(&THEMES) {
            let _ = item.set_checked(settings.theme == theme);
        }
        for (item, &(_, animations)) in self.animations.iter().zip(&ANIMATIONS) {
            let _ = item.set_checked(settings.animations == animations);
        }
        let _ = self.smooth_cursor.set_checked(settings.smooth_cursor);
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
        }),
        recording: AtomicBool::new(false),
    });
}

/// Builds the menu from the settings as they are, and sets it as the app menu.
fn rebuild(app: &AppHandle) -> tauri::Result<()> {
    let handles = app.state::<MenuHandles>();
    let settings = app.state::<SettingsStore>().get();
    let items = build(app, &settings, handles.recording.load(Ordering::SeqCst))?;
    items.sync_tab(&settings, *handles.tab.lock().unwrap());
    *handles.items.lock().unwrap() = Some(items);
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
    let app_menu = SubmenuBuilder::new(app, &name)
        .item(&PredefinedMenuItem::about(
            app,
            Some(&format!("About {name}")),
            Some(about),
        )?)
        .separator()
        .item(&item("settings")?)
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
        .build()?;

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
    let shell = SubmenuBuilder::new(app, "Shell")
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
        .item(&item("close-window")?)
        .build()?;

    let find = SubmenuBuilder::new(app, "Find")
        .item(&item("find")?)
        .item(&item("find-next")?)
        .item(&item("find-previous")?)
        .build()?;
    // Undo and Redo act on the smart command line (SCL-51, SCL-60), so they are our own items.
    let edit = SubmenuBuilder::new(app, "Edit")
        .item(&item("undo")?)
        .item(&item("redo")?)
        .separator()
        .item(&*native("cut", "Cut", &|| {
            PredefinedMenuItem::cut(app, None)
        })?)
        .item(&item("copy")?)
        .item(&*native("paste", "Paste", &|| {
            PredefinedMenuItem::paste(app, None)
        })?)
        .item(&item("select-all")?)
        .item(&item("copy-mode")?)
        .separator()
        .item(&find)
        .build()?;

    let always_show_tab_bar = check(
        "always-show-tab-bar",
        keymap::find(&bindings, "always-show-tab-bar").label,
        settings.always_show_tab_bar,
    )?;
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
    let view = SubmenuBuilder::new(app, "View")
        .item(&item("zoom-in")?)
        .item(&item("zoom-out")?)
        .item(&item("zoom-reset")?)
        .item(&item("font-settings")?)
        .separator()
        .item(&theme.build()?)
        .item(&motion)
        .item(&always_show_tab_bar)
        .separator()
        .item(&*native("fullscreen", "Enter Full Screen", &|| {
            PredefinedMenuItem::fullscreen(app, None)
        })?)
        .build()?;

    let mut go_to_tab = SubmenuBuilder::new(app, "Go to Tab");
    for n in 1..=9 {
        go_to_tab = go_to_tab.item(&item(&format!("select-tab-{n}"))?);
    }
    let window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "Window")
        .item(&*native("minimize", "Minimize", &|| {
            PredefinedMenuItem::minimize(app, None)
        })?)
        .maximize()
        .separator()
        .item(&item("prev-tab")?)
        .item(&item("next-tab")?)
        .item(&go_to_tab.build()?)
        .separator()
        .item(&item("move-tab-left")?)
        .item(&item("move-tab-right")?)
        .separator()
        .item(&PredefinedMenuItem::bring_all_to_front(app, None)?)
        .build()?;

    let help = SubmenuBuilder::with_id(app, HELP_SUBMENU_ID, "Help")
        .item(&item("keyboard-shortcuts")?)
        .item(&item("welcome-tour")?)
        .build()?;

    let menu: Menu<Wry> = MenuBuilder::new(app)
        .items(&[&app_menu, &shell, &edit, &view, &window, &help])
        .build()?;
    app.set_menu(menu)?;
    Ok(Items {
        always_show_tab_bar,
        themes,
        animations,
        smooth_cursor,
        smart_command_line,
        smart_command_line_tab,
        vim_mode,
    })
}

/// Brings the menu in line with changed settings: its check items, and its shortcuts when the
/// user rebound one, which every window's Keyboard Shortcuts sheet hears of too (UI-06).
pub fn settings_changed(app: &AppHandle, change: &Change) {
    let Some(handles) = app.try_state::<MenuHandles>() else {
        return;
    };
    if change.before.keymap == change.after.keymap {
        handles.sync(change.after);
        return;
    }
    if let Err(err) = rebuild(app) {
        eprintln!("Couldn’t rebuild the menu: {err}");
    }
    let _ = app.emit("keymap-changed", keymap::bindings(&change.after.keymap));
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
/// whether the tab has it on. Sent when either changes, the tab changes, or the window gains
/// focus, so the Shell menu shows the tab the menu acts on.
#[tauri::command]
pub fn menu_sync_tab(app: AppHandle, available: bool, on: bool) {
    let handles = app.state::<MenuHandles>();
    *handles.tab.lock().unwrap() = TabLine { available, on };
    handles.sync_tab(&app.state::<SettingsStore>().get());
}

/// Changes a setting from the menu. Every window hears of it through `settings-changed`, and
/// `appearance-changed` when it changes the look or the motion; the menu's check items follow in
/// `settings_changed`, the chosen one included, which checked itself.
fn change(app: &AppHandle, change: impl FnOnce(&mut Settings)) {
    app.state::<SettingsStore>().update(app, change);
}

/// The actions the Settings window takes while it is in front: editing its fields, closing it,
/// and moving between its sections as between tabs.
const SETTINGS_ACTIONS: [&str; 8] = [
    "copy",
    "select-all",
    "undo",
    "redo",
    "close-tab",
    "close-window",
    "prev-tab",
    "next-tab",
];

/// Whether the Settings window takes action `id` while it is in front.
fn for_settings(id: &str) -> bool {
    SETTINGS_ACTIONS.contains(&id) || id.starts_with("select-tab-")
}

pub fn handle(app: &AppHandle, event: MenuEvent) {
    let id = event.id().as_ref();
    if record(app, id) {
        return;
    }
    if id == "always-show-tab-bar" {
        change(app, |settings| {
            settings.always_show_tab_bar = !settings.always_show_tab_bar
        });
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

    // Settings and the dialogs it took over (SET-01).
    let section = match id {
        "settings" => Some(None),
        "font-settings" => Some(Some("text")),
        "abbreviations" => Some(Some("command-line")),
        _ => None,
    };
    if let Some(section) = section {
        if let Err(err) = windows::open_settings(app, section) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Kind;

    #[test]
    fn the_settings_window_takes_only_actions_it_can_do() {
        let bindings = keymap::bindings(&Default::default());
        for id in SETTINGS_ACTIONS {
            assert_eq!(keymap::find(&bindings, id).kind, Kind::Custom, "{id}");
        }
        assert!(for_settings("select-tab-3"));
        assert!(!for_settings("new-tab"));
        assert!(!for_settings("find"));
    }
}
