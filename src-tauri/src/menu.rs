//! The app menu (UI-01). Items and shortcuts come from the keymap.
//!
//! Menu actions go to the window the user last focused, whose frontend decides what they mean.
//! Only actions that need no window are handled here.

use tauri::menu::{
    AboutMetadata, CheckMenuItem, CheckMenuItemBuilder, Menu, MenuBuilder, MenuEvent, MenuItem,
    MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder, HELP_SUBMENU_ID, WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Emitter, EventTarget, Manager, Wry};

use crate::keymap;
use crate::settings::{SettingsStore, ThemeSetting};
use crate::windows;

/// The Theme setting's menu items (THM-01), in menu order.
const THEMES: [(&str, ThemeSetting); 3] = [
    ("theme-system", ThemeSetting::System),
    ("theme-dark", ThemeSetting::Dark),
    ("theme-light", ThemeSetting::Light),
];

/// Menu items whose state follows settings.
pub struct MenuHandles {
    always_show_tab_bar: CheckMenuItem<Wry>,
    themes: Vec<CheckMenuItem<Wry>>,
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

    // Custom close items: the predefined Close Window would take ⌘W from Close Tab.
    let shell = SubmenuBuilder::new(app, "Shell")
        .item(&item("new-window")?)
        .item(&item("new-tab")?)
        .separator()
        .item(&item("close-tab")?)
        .item(&item("close-window")?)
        .build()?;

    let find = SubmenuBuilder::new(app, "Find")
        .item(&item("find")?)
        .item(&item("find-next")?)
        .item(&item("find-previous")?)
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .item(&item("copy")?)
        .paste()
        .item(&item("select-all")?)
        .separator()
        .item(&find)
        .build()?;

    let always_show_tab_bar = check(
        "always-show-tab-bar",
        keymap::find(&bindings, "always-show-tab-bar").label,
        settings.always_show_tab_bar,
    )?;
    // Within View ▸ Theme the items need no "Theme:" of their own.
    let themes = THEMES
        .iter()
        .map(|&(id, theme)| {
            let label = keymap::find(&bindings, id).label;
            let short = label.strip_prefix("Theme: ").unwrap_or(label);
            check(id, short, settings.theme == theme)
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let mut theme = SubmenuBuilder::new(app, "Theme");
    for item in &themes {
        theme = theme.item(item);
    }
    let mut view = SubmenuBuilder::new(app, "View")
        .item(&item("zoom-in")?)
        .item(&item("zoom-out")?)
        .item(&item("zoom-reset")?)
        .separator()
        .item(&theme.build()?)
        .item(&always_show_tab_bar)
        .separator()
        .fullscreen();
    if cfg!(debug_assertions) {
        view = view
            .separator()
            .text("show-test-overlay", "Show Test Overlay");
    }
    let view = view.build()?;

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
    });
    Ok(())
}

/// Sets the Theme setting (THM-01) and brings every window into it.
fn choose_theme(app: &AppHandle, theme: ThemeSetting) {
    let settings = app
        .state::<SettingsStore>()
        .update(app, |settings| settings.theme = theme);
    // A check item toggles itself when chosen, so every one is set, the chosen one included.
    for (item, &(_, item_theme)) in app.state::<MenuHandles>().themes.iter().zip(&THEMES) {
        let _ = item.set_checked(settings.theme == item_theme);
    }
    windows::apply_appearance(app);
}

pub fn handle(app: &AppHandle, event: MenuEvent) {
    let id = event.id().as_ref();
    if id == "always-show-tab-bar" {
        let settings = app.state::<SettingsStore>().update(app, |settings| {
            settings.always_show_tab_bar = !settings.always_show_tab_bar
        });
        let _ = app
            .state::<MenuHandles>()
            .always_show_tab_bar
            .set_checked(settings.always_show_tab_bar);
        return;
    }
    if let Some(&(_, theme)) = THEMES.iter().find(|(theme_id, _)| *theme_id == id) {
        choose_theme(app, theme);
        return;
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
