//! Commands that give the frontend the platform services it uses directly: the clipboard
//! (SI-05), installed fonts (SI-06), the default handler for links and files (SI-09) and the
//! alert sound (TERM-16).

use tauri::{AppHandle, State};

use crate::platform;
use crate::session::Sessions;

/// Copies the user's selection as plain text.
#[tauri::command]
pub fn clipboard_write_text(text: String) -> Result<(), String> {
    if platform::clipboard::write_text(&text) {
        Ok(())
    } else {
        Err("Couldn’t write to the clipboard.".into())
    }
}

/// The installed monospaced font families, for the font setting (FNT-01).
#[tauri::command]
pub async fn fonts_monospaced() -> Vec<String> {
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
