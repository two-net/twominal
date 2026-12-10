//! The page's way in: every command the page invokes on a component (§6 rule 2), with the same
//! names as before. Each takes the component's state from the app, reads settings from the
//! store, and calls the component's plain interface; Session, the Smart Command Line and
//! Settings and Theme know nothing of the IPC that carries them.

pub mod command_line;
pub mod session;
pub mod settings;

/// Runs `work` on the async runtime's blocking threads, so a component that waits never holds
/// up the commands of others (REL-02).
pub async fn blocking<R: Send + 'static>(
    work: impl FnOnce() -> R + Send + 'static,
) -> Result<R, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| err.to_string())
}
