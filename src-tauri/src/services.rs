//! Commands that give the frontend the platform services it uses directly: the clipboard
//! (SI-05), installed fonts (SI-06), the default handler for links and files (SI-09), the
//! alert sound (TERM-16), the shells to choose from (SPL-09) and crash reports (REL-05).

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::platform;
use crate::session::Sessions;
use crate::settings::SettingsStore;

/// Copies the user's selection as plain text.
#[tauri::command]
pub fn clipboard_write_text(text: String) -> Result<(), String> {
    if platform::clipboard::write_text(&text) {
        Ok(())
    } else {
        Err("Couldn’t write to the clipboard.".into())
    }
}

/// The clipboard's plain text, or "" when it holds none, for Vim mode's put keys (VIM-07). The
/// page asks only when the user presses `p` or `P`; programs never can (SEC-05).
#[tauri::command]
pub fn clipboard_read_text() -> String {
    platform::clipboard::read_text().unwrap_or_default()
}

/// The installed monospaced font families and their real faces, for the Font dialog (FNT-01)
/// and for synthesizing bold only where a family has none (FNT-11).
#[tauri::command]
pub async fn fonts_monospaced() -> Vec<platform::fonts::Family> {
    platform::fonts::monospaced_families()
}

/// Opens a link or file path with its default app. Relative paths start in the working
/// directory of session `cwd_from`, else the home directory. Callers show the target first and
/// open it only on ⌘-click (SEC-06).
#[tauri::command]
pub async fn open_external(
    sessions: State<'_, Sessions>,
    target: String,
    cwd_from: Option<u64>,
) -> Result<(), String> {
    let home = platform::home_dir();
    let cwd = cwd_from
        .and_then(|id| sessions.cwd(id))
        .unwrap_or_else(|| home.clone());
    platform::open::open(&target, &cwd, &home)
}

/// Plays the system alert sound for a bell, when the user turned bell sounds on (TERM-16).
#[tauri::command]
pub fn bell_sound(app: AppHandle) {
    let _ = app.run_on_main_thread(platform::beep);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellChoices {
    /// The account's shell first, then those listed in `/etc/shells`, all runnable.
    shells: Vec<String>,
    /// The account's own shell, which choosing clears the setting for.
    account: Option<String>,
    /// The shell set in Settings, or `None` for the account's.
    current: Option<String>,
}

/// The shells to offer when the shell won't start (SPL-09).
#[tauri::command]
pub async fn shells_list(settings: State<'_, SettingsStore>) -> Result<ShellChoices, String> {
    let text = |shell: std::path::PathBuf| shell.to_string_lossy().into_owned();
    Ok(ShellChoices {
        shells: platform::available_shells().into_iter().map(text).collect(),
        account: platform::account_shell().map(text),
        current: settings.get().shell,
    })
}

/// Keeps a report of a failure the page caught (REL-05): the smart command line falling back
/// to plain input (REL-04), or an error nothing else caught. Never sent anywhere.
#[tauri::command]
pub async fn report_failure(what: String, message: String, stack: String) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        if let Err(err) = platform::reports::page_failure(&what, &message, &stack) {
            eprintln!("A report couldn’t be kept: {err}");
        }
    })
    .await;
}

/// Shows the newest crash report in the Finder, or the folder they are kept in if there is none.
#[tauri::command]
pub async fn report_reveal() -> Result<(), String> {
    let dir = platform::reports::dir();
    let target = platform::reports::newest(&dir).unwrap_or(dir);
    platform::open::reveal(&target)
}
