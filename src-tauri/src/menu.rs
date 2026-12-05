//! The app menu (UI-01). Items and shortcuts come from the keymap.
//!
//! Menu actions go to the window the user last focused, whose frontend decides what they mean.
//! Only actions that need no window are handled here.

use std::sync::Mutex;
use tauri::menu::{
    AboutMetadata, CheckMenuItem, CheckMenuItemBuilder, Menu, MenuBuilder, MenuEvent, MenuItem,
    MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder, HELP_SUBMENU_ID, WINDOW_SUBMENU_ID,
};

use tauri::{AppHandle, Emitter, EventTarget, Manager, Wry};

use crate::keymap;
use crate::settings::{
    AnimationSetting, CommandLineEditing, Settings, SettingsStore, ThemeSetting,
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

/// Menu items whose state follows settings, or the active tab.
pub struct MenuHandles {
    always_show_tab_bar: CheckMenuItem<Wry>,
    themes: Vec<CheckMenuItem<Wry>>,
    animations: Vec<CheckMenuItem<Wry>>,
    smooth_cursor: CheckMenuItem<Wry>,
    smart_command_line: CheckMenuItem<Wry>,
    smart_command_line_tab: CheckMenuItem<Wry>,
    vim_mode: CheckMenuItem<Wry>,
    /// The active tab's smart command line, as its window last said.
    tab: Mutex<TabLine>,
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
        self.sync_tab(settings);
    }

    /// The tab's item is checked while the tab has the smart command line, and can be chosen
    /// only while the setting is on and the tab's shell can have it.
    fn sync_tab(&self, settings: &Settings) {
        let tab = *self.tab.lock().unwrap();
        let enabled = settings.smart_command_line && tab.available;
        let _ = self.smart_command_line_tab.set_enabled(enabled);
        let _ = self.smart_command_line_tab.set_checked(enabled && tab.on);
    }
}

/// Builds the menu and sets it as the app menu.
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let settings = app.state::<SettingsStore>().get();
    let bindings = keymap::bindings(&settings.keymap);
    let name = app.package_info().name.clone();

    let item = |id: &str| -> tauri::Result<MenuItem<Wry>> {
        let binding = keymap::find(&bindings, id);
        let mut builder = MenuItemBuilder::with_id(id, binding.label);
        if let Some(accelerator) = &binding.accelerator {
            builder = builder.accelerator(accelerator);
        }
        builder.build(app)
    };
    let check = |id: &str, label: &str, checked: bool| -> tauri::Result<CheckMenuItem<Wry>> {
        let binding = keymap::find(&bindings, id);
        let mut builder = CheckMenuItemBuilder::with_id(id, label).checked(checked);
        if let Some(accelerator) = &binding.accelerator {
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
        .item(&PredefinedMenuItem::services(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::hide(
            app,
            Some(&format!("Hide {name}")),
        )?)
        .item(&PredefinedMenuItem::hide_others(app, None)?)
        .item(&PredefinedMenuItem::show_all(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::quit(
            app,
            Some(&format!("Quit {name}")),
        )?)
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
        .item(&item("copy")?)
        .paste()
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
        .fullscreen()
        .build()?;

    let mut go_to_tab = SubmenuBuilder::new(app, "Go to Tab");
    for n in 1..=9 {
        go_to_tab = go_to_tab.item(&item(&format!("select-tab-{n}"))?);
    }
    let window = SubmenuBuilder::with_id(app, WINDOW_SUBMENU_ID, "Window")
        .minimize()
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
    app.manage(MenuHandles {
        always_show_tab_bar,
        themes,
        animations,
        smooth_cursor,
        smart_command_line,
        smart_command_line_tab,
        vim_mode,
        tab: Mutex::new(TabLine {
            available: false,
            on: true,
        }),
    });
    Ok(())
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

/// Changes a setting from the menu and brings the menu's check items in line. Every window
/// hears of it through `settings-changed`, and `appearance-changed` when it changes the look or
/// the motion.
fn change(app: &AppHandle, change: impl FnOnce(&mut Settings)) {
    let settings = app.state::<SettingsStore>().update(app, change);
    app.state::<MenuHandles>().sync(&settings);
}

pub fn handle(app: &AppHandle, event: MenuEvent) {
    let id = event.id().as_ref();
    if id == "always-show-tab-bar" {
        change(app, |settings| {
            settings.always_show_tab_bar = !settings.always_show_tab_bar
        });
        return;
    }
    if let Some(&(_, theme)) = THEMES.iter().find(|(theme_id, _)| *theme_id == id) {
        // The Theme setting (THM-01): the title bars and sessions follow too.
        change(app, |settings| settings.theme = theme);
        windows::apply_appearance(app);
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

    match windows::menu_target(app) {
        Some(label) => {
            let _ = app.emit_to(EventTarget::webview_window(label), "menu-action", id);
        }
        None if matches!(id, "new-window" | "new-tab") => {
            let _ = windows::open(app, None);
        }
        None => {}
    }
}
