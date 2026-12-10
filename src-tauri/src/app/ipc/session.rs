//! The Session's commands: spawning shells, input, the view, and what the page asks of a tab.

use std::path::PathBuf;
use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State, WebviewWindow};

use super::blocking;
use crate::app::copy_mode::CopyCommand;
use crate::app::links::{check_link, click, Click, Link};
use crate::app::tab::{integration_for, tab, Tab};
use crate::platform;
use crate::session::shell::Installed;
use crate::session::{
    palette, window_size, CommandLog, Launch, LineAction, SessionEvent, Sessions, Sink,
    SpawnOptions,
};
use crate::settings::SettingsStore;
use crate::term_core::select::SelectionKind;
use crate::term_core::{FindStatus, Scroll};

/// Starts a session in `window`, `cols` × `rows` cells of the given size, whose events go to
/// `on_event`: the user's login shell, or the one the settings name, in `cwd`, or in the
/// directory of session `cwd_from`, or else in the home directory. A `private` session keeps no
/// history (SCL-45).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn session_spawn(
    app: AppHandle,
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    settings: State<'_, SettingsStore>,
    scripts: State<'_, Installed>,
    log: State<'_, CommandLog>,
    on_event: Channel<SessionEvent>,
    cols: u16,
    rows: u16,
    cell_width: f64,
    cell_height: f64,
    cwd: Option<String>,
    cwd_from: Option<u64>,
    private: Option<bool>,
) -> Result<u64, String> {
    let appearance = settings.appearance();
    let settings = settings.get();
    let cwd = cwd_from
        .and_then(|id| sessions.cwd(id))
        .or_else(|| cwd.map(PathBuf::from))
        .filter(|dir| platform::fs::is_dir(dir))
        .unwrap_or_else(platform::home_dir);
    let info = app.package_info();
    let integration = integration_for(&settings, || scripts.get());
    let options = SpawnOptions {
        size: window_size(cols, rows, cell_width, cell_height),
        cwd,
        launch: Launch::LoginShell(settings.shell.map(PathBuf::from)),
        scrollback: settings.scrollback_lines,
        allow_clipboard_writes: settings.allow_clipboard_writes,
        clipboard: Box::new(|text| {
            platform::clipboard::write_text(&text);
        }),
        app_name: info.name.clone(),
        app_version: info.version.to_string(),
        palette: palette(&appearance.colors.terminal()),
        dark: appearance.dark(),
        integration,
        on_command: Some(log.0.clone()),
        private: private.unwrap_or(false),
        hook: Box::<Tab>::default(),
    };
    let sink: Sink = Arc::new(move |event| {
        let _ = on_event.send(event);
    });
    sessions
        .spawn(window.label(), options, sink)
        .map_err(|err| err.to_string())
}

/// A tab moved here from another window (USA-02) takes over session `id`, whose events now come
/// to `on_event`; its view here is `cols` × `rows` cells, and shown or not.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn session_attach(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    on_event: Channel<SessionEvent>,
    id: u64,
    cols: u16,
    rows: u16,
    cell_width: f64,
    cell_height: f64,
    visible: bool,
) -> Result<(), String> {
    let sink: Sink = Arc::new(move |event| {
        let _ = on_event.send(event);
    });
    let size = window_size(cols, rows, cell_width, cell_height);
    sessions.attach(id, window.label(), sink, size, visible)
}

#[tauri::command]
pub fn session_input(sessions: State<'_, Sessions>, id: u64, data: String) -> Result<(), String> {
    sessions.input(id, data.into_bytes())
}

/// Hands the shell what the smart command line finished (SCL-04). Like typing, it is not
/// waited for, so it stays in order with the keys typed after it. A shell no longer waiting at
/// its prompt gets nothing.
#[tauri::command]
pub fn session_command_line(
    sessions: State<'_, Sessions>,
    id: u64,
    seq: u32,
    action: LineAction,
) -> Result<(), String> {
    sessions.command_line(id, seq, action)
}

/// Sends a mouse report (TERM-03), as raw bytes: legacy reports are not UTF-8.
#[tauri::command]
pub fn session_report(sessions: State<'_, Sessions>, id: u64, bytes: Vec<u8>) -> Result<(), String> {
    sessions.report(id, bytes)
}

/// Pastes `text`. One the program would run line by line comes back as `confirmPaste` to be
/// asked about, and is sent once `confirmed` (SEC-04).
#[tauri::command]
pub fn session_paste(
    sessions: State<'_, Sessions>,
    id: u64,
    text: String,
    confirmed: Option<bool>,
) -> Result<(), String> {
    sessions.paste(id, text, confirmed.unwrap_or(false))
}

#[tauri::command]
pub fn session_resize(
    sessions: State<'_, Sessions>,
    id: u64,
    cols: u16,
    rows: u16,
    cell_width: f64,
    cell_height: f64,
) -> Result<(), String> {
    sessions.resize(id, window_size(cols, rows, cell_width, cell_height))
}

/// Scrolls the view by `delta` lines, up for positive; or to the bottom; or, with `to`, to the top
/// or bottom or by a page, as View ▸ Scroll does (USA-01). Frames echo `seq` from the first one
/// that shows this scroll.
#[tauri::command]
pub fn session_scroll(
    sessions: State<'_, Sessions>,
    id: u64,
    delta: i32,
    to_bottom: Option<bool>,
    to: Option<String>,
    seq: Option<u32>,
) -> Result<(), String> {
    let scroll = match to.as_deref() {
        Some("top") => Scroll::Top,
        Some("bottom") => Scroll::Bottom,
        Some("page-up") => Scroll::PageUp,
        Some("page-down") => Scroll::PageDown,
        Some(other) => return Err(format!("can’t scroll to {other}")),
        None if to_bottom == Some(true) => Scroll::Bottom,
        None => Scroll::Delta(delta),
    };
    sessions.scroll(id, scroll, seq)
}

#[tauri::command]
pub fn session_set_visible(sessions: State<'_, Sessions>, id: u64, visible: bool) -> Result<(), String> {
    sessions.set_visible(id, visible)
}

/// The page has taken in session `id`'s last frame, so the next may come. Not on the main
/// thread, where typing is handled.
#[tauri::command]
pub async fn session_frame_shown(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.frame_shown(id)
}

/// Tells a program that asked (mode 1004) that its tab gained or lost focus.
#[tauri::command]
pub fn session_focus(sessions: State<'_, Sessions>, id: u64, focused: bool) -> Result<(), String> {
    sessions.focus(id, focused)
}

/// Starts a selection at a viewport cell. `right`: the pointer is in the cell's right half.
#[tauri::command]
pub fn session_select(
    sessions: State<'_, Sessions>,
    id: u64,
    kind: SelectionKind,
    row: usize,
    col: usize,
    right: bool,
) -> Result<(), String> {
    sessions.select(id, kind, (row, col), right)
}

#[tauri::command]
pub fn session_select_extend(
    sessions: State<'_, Sessions>,
    id: u64,
    row: usize,
    col: usize,
    right: bool,
) -> Result<(), String> {
    sessions.extend_selection(id, (row, col), right)
}

#[tauri::command]
pub fn session_select_clear(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.clear_selection(id)
}

#[tauri::command]
pub fn session_select_all(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.select_all(id)
}

/// Copies the selection as plain text. Returns whether there was anything to copy.
#[tauri::command]
pub async fn session_copy(app: AppHandle, id: u64) -> Result<bool, String> {
    match blocking(move || app.state::<Sessions>().selected_text(id)).await?? {
        Some(text) if platform::clipboard::write_text(&text) => Ok(true),
        Some(_) => Err("Couldn’t write to the clipboard.".into()),
        None => Ok(false),
    }
}

/// Hands copy mode a key's meaning. Like typing, it is not waited for, so commands stay in order.
#[tauri::command]
pub fn session_copy_mode(
    sessions: State<'_, Sessions>,
    id: u64,
    command: CopyCommand,
) -> Result<(), String> {
    sessions.call(id, move |hook, ctx| tab(hook).copy_mode(ctx, command))
}

/// Opens Find with `query`, or updates it as the query changes.
#[tauri::command]
pub async fn session_find(
    app: AppHandle,
    id: u64,
    query: String,
    case_sensitive: bool,
) -> Result<FindStatus, String> {
    blocking(move || app.state::<Sessions>().find(id, query, case_sensitive)).await?
}

/// Focuses the next match up (older) or down (newer).
#[tauri::command]
pub async fn session_find_step(app: AppHandle, id: u64, up: bool) -> Result<FindStatus, String> {
    blocking(move || app.state::<Sessions>().find_step(id, up)).await?
}

#[tauri::command]
pub fn session_find_close(sessions: State<'_, Sessions>, id: u64) -> Result<(), String> {
    sessions.find_close(id)
}

/// The link or existing file path at a viewport cell, for ⌘-hover (TERM-11), with what opening
/// it would do (SEC-06).
#[tauri::command]
pub async fn session_link_at(
    app: AppHandle,
    id: u64,
    row: usize,
    col: usize,
) -> Result<Option<Link>, String> {
    blocking(move || {
        let sessions = app.state::<Sessions>();
        let Some(found) = sessions.link_at(id, row, col)? else {
            return Ok(None);
        };
        Ok(check_link(found, sessions.cwd(id), platform::home_dir()))
    })
    .await?
}

/// Opens the link at a viewport cell on ⌘-click, if it is the one shown there: `shown` is the
/// target its bubble shows (SEC-06). A link that changed since, as the screen or the directory
/// did, isn't opened; it comes back to be shown instead.
#[tauri::command]
pub async fn session_open_link(
    app: AppHandle,
    id: u64,
    row: usize,
    col: usize,
    shown: String,
) -> Result<Option<Link>, String> {
    blocking(move || {
        let sessions = app.state::<Sessions>();
        let gone = || "The link is no longer there.".to_owned();
        let found = sessions.link_at(id, row, col)?.ok_or_else(gone)?;
        let home = platform::home_dir();
        let cwd = sessions.cwd(id);
        let link = check_link(found, cwd.clone(), home.clone()).ok_or_else(gone)?;
        match click(link, &shown)? {
            Click::Show(link) => Ok(Some(*link)),
            Click::Open(target) => {
                platform::open::open(&target, &cwd.unwrap_or_else(|| home.clone()), &home)?;
                Ok(None)
            }
        }
    })
    .await?
}

/// The program running in the session, if any, so closing it can ask first (TERM-13).
#[tauri::command]
pub async fn session_busy_program(
    sessions: State<'_, Sessions>,
    id: u64,
) -> Result<Option<String>, String> {
    Ok(sessions.busy_program(id))
}

#[tauri::command]
pub fn session_close(sessions: State<'_, Sessions>, id: u64) {
    sessions.close(id);
}
