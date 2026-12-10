//! Settings and Theme's commands, for the Settings window and the menu. Changes reach every
//! component through the store's subscriptions, the pages among them.

use std::path::PathBuf;

use serde_json::Value;
use tauri::{State, WebviewWindow};

use crate::platform::{self, dialogs::Choose};
use crate::settings::keymap::BindError;
use crate::settings::{Import, SettingsState, SettingsStore};

#[tauri::command]
pub fn settings_state(store: State<'_, SettingsStore>) -> SettingsState {
    store.state()
}

/// Sets one setting, by its key in the file, from the Settings window. An invalid value is
/// refused with what is wrong.
#[tauri::command]
pub fn settings_set(store: State<'_, SettingsStore>, key: String, value: Value) -> Result<(), String> {
    store.set(&key, &value)
}

/// Puts a section's settings back to their defaults (SET-04).
#[tauri::command]
pub fn settings_restore_defaults(store: State<'_, SettingsStore>, section: String) {
    store.restore_defaults(&section);
}

/// Hides the notice of invalid settings in every window until they change.
#[tauri::command]
pub fn settings_dismiss_problems(store: State<'_, SettingsStore>) {
    store.dismiss_problems();
}

/// Opens the settings file in the user's text editor.
#[tauri::command]
pub fn settings_open_file(store: State<'_, SettingsStore>) -> Result<(), String> {
    platform::open::open_text_file(&store.file()?)
}

/// Shows the settings file in Finder.
#[tauri::command]
pub fn settings_reveal_file(store: State<'_, SettingsStore>) -> Result<(), String> {
    platform::open::reveal(&store.file()?)
}

/// Binds a menu action to a shortcut (SET-05): `None` restores its default and `""` unbinds it.
/// A key another menu item has is refused, naming that item, unless `replace` unbinds it.
#[tauri::command]
pub fn keymap_bind(
    store: State<'_, SettingsStore>,
    id: String,
    accelerator: Option<String>,
    replace: bool,
) -> Result<(), BindError> {
    store.bind(&id, accelerator.as_deref(), replace)
}

/// Saves a copy of the settings file where the user chooses (SET-06). Whether it was saved.
#[tauri::command]
pub async fn settings_export(
    window: WebviewWindow,
    store: State<'_, SettingsStore>,
) -> Result<bool, String> {
    let Some(path) = choose(&window, Choose::Save("Twominal Settings.toml".into())).await? else {
        return Ok(false);
    };
    store.export(&path)?;
    Ok(true)
}

/// Asks for a settings file to import (SET-06) and reads it. Nothing changes until the window
/// confirms with `settings_replace`.
#[tauri::command]
pub async fn settings_import(window: WebviewWindow) -> Result<Option<Import>, String> {
    let Some(path) = choose(&window, Choose::Open).await? else {
        return Ok(None);
    };
    Import::read(&path).map(Some)
}

/// Makes `text` the settings file and applies it, after the user confirmed an import.
#[tauri::command]
pub fn settings_replace(store: State<'_, SettingsStore>, text: String) -> Result<(), String> {
    store.replace(&text)
}

/// Sets the shell new tabs run, or `None` for the account's login shell (SI-01), as chosen when
/// the shell won't start (SPL-09). Whether it runs is checked when a session starts, which
/// reports why it can't.
#[tauri::command]
pub fn settings_set_shell(store: State<'_, SettingsStore>, shell: Option<String>) -> Result<(), String> {
    store.set_shell(shell)
}

/// Shows the standard panel as a sheet on `window` and waits for the user's choice.
async fn choose(window: &WebviewWindow, what: Choose) -> Result<Option<PathBuf>, String> {
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            let Ok(ns_window) = target.ns_window() else {
                let _ = tx.try_send(None);
                return;
            };
            // SAFETY: this is the main thread, and `target` keeps the window alive.
            unsafe {
                platform::dialogs::choose(ns_window, what, move |path| {
                    let _ = tx.try_send(path);
                })
            };
        })
        .map_err(|err| err.to_string())?;
    Ok(rx.recv().await.flatten())
}
