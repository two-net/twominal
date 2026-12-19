//! The Smart Command Line's commands: suggestions, completion, highlighting, history, and the
//! shortcuts that run a program at the prompt. Each gathers what the session's shell reported,
//! then calls the smart command line off the main thread where it may look at files.

use std::sync::mpsc;

use tauri::{AppHandle, Manager, State};

use super::blocking;
use crate::app::state::StateStore;
use crate::command_line::completion::{Commands, Completion, ManPages};
use crate::command_line::highlight::{self, Highlight};
use crate::command_line::history::{History, Place, Step};
use crate::command_line::shortcuts::{self, Description, DirectoryListing, Manual};
use crate::command_line::{
    self, Abbreviations, Entered, Expansion, HistoryFile, HistorySearch, ShellContext,
};
use crate::platform;
use crate::app::tab::tab;
use crate::session::{LineAction, Sessions};

/// The whole command to suggest for `text` typed at the session's prompt, or `None`.
#[tauri::command]
pub async fn command_line_suggest(
    app: AppHandle,
    session: u64,
    text: String,
) -> Result<Option<String>, String> {
    let context = ShellContext::of(&app.state::<Sessions>(), session);
    blocking(move || {
        command_line::suggestion(
            &app.state::<History>(),
            &app.state::<Commands>(),
            &text,
            &context,
        )
    })
    .await
}

/// The completion of the word before the cursor in `text` typed at the session's prompt
/// (SCL-30 – SCL-36). `cursor` and the offsets returned count UTF-16 code units, as the page's
/// strings do. `None` where there is nothing to complete.
#[tauri::command]
pub async fn command_line_complete(
    app: AppHandle,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<Option<Completion>, String> {
    let context = ShellContext::of(&app.state::<Sessions>(), session);
    blocking(move || {
        command_line::completion(
            &text,
            cursor,
            &context,
            &app.state::<Commands>(),
            &app.state::<ManPages>(),
            &app.state::<Abbreviations>().get(),
        )
    })
    .await
}

/// The abbreviation to expand in `text`, typed at the session's prompt, where a word ends at
/// `end` in UTF-16 code units, as when a Space has just been typed after it (SCL-50). `None` when
/// that word doesn't expand. Reading the line takes no lookups, so the answer comes at once.
#[tauri::command]
pub fn command_line_expand(
    sessions: State<'_, Sessions>,
    abbreviations: State<'_, Abbreviations>,
    session: u64,
    text: String,
    end: usize,
) -> Option<Expansion> {
    let abbreviations = abbreviations.get();
    if abbreviations.is_empty() {
        return None;
    }
    let syntax = ShellContext::of(&sessions, session).syntax;
    command_line::expand_at(&text, end, &syntax, &abbreviations)
}

/// ↩ on `text` at the session's prompt (SCL-04, SCL-50, SCL-51, SCL-61, SCL-67): see
/// `command_line::entered`. The shell shows the command it gets in full on its prompt line, then
/// runs it, and the history holds it in full. Offsets count UTF-16 code units; one that no
/// longer marks the end of a word is passed over.
///
/// The page holds back the keys typed after ↩ until this answers, then sends them on, so they
/// stay in order after the command. The line is read on a thread of its own: a bug in reading
/// it fails this, and the page hands the line to the shell's own line editor instead (REL-04).
/// The command is for prompt `seq` only.
#[tauri::command]
pub async fn command_line_run(
    app: AppHandle,
    session: u64,
    seq: u32,
    text: String,
    expand: Vec<usize>,
) -> Result<Entered, String> {
    let context = ShellContext::of(&app.state::<Sessions>(), session);
    let abbreviations = app.state::<Abbreviations>().get();
    let entered =
        blocking(move || command_line::entered(text, &expand, &context, &abbreviations)).await?;
    let Some(text) = entered else {
        return Ok(Entered::Newline);
    };
    app.state::<Sessions>()
        .command_line(session, seq, LineAction::Run { text })?;
    Ok(Entered::Ran)
}

/// The next command back from ↑ with `query` typed at the session's prompt (SCL-41): the next one
/// past `before`, the place the last step returned, that contains it, the session's own commands
/// before the others. `None` when there are no more.
#[tauri::command]
pub async fn command_line_history_step(
    app: AppHandle,
    session: u64,
    query: String,
    before: Option<Place>,
) -> Result<Option<Step>, String> {
    blocking(move || app.state::<History>().step(session, &query, before)).await
}

/// The commands that match `query` for interactive history search (SCL-42).
#[tauri::command]
pub async fn command_line_history_search(
    app: AppHandle,
    query: String,
    limit: usize,
) -> Result<HistorySearch, String> {
    blocking(move || {
        command_line::search_history(&app.state::<History>(), &query, limit, &platform::home_dir())
    })
    .await
}

/// Removes `cmd` from the history (SCL-44).
#[tauri::command]
pub fn command_line_history_delete(history: State<'_, History>, cmd: String) {
    history.delete(&cmd);
}

/// Removes every command from the history (SCL-44).
#[tauri::command]
pub fn command_line_history_clear(history: State<'_, History>) {
    history.clear();
}

/// The shell history files to offer importing on first run (SCL-46). None when the offer was
/// answered, when another window made it this launch, or when there is nothing to import, which
/// counts as answered.
#[tauri::command]
pub async fn history_import_offer(state: State<'_, StateStore>) -> Result<Vec<HistoryFile>, String> {
    if !state.take_import_offer() {
        return Ok(Vec::new());
    }
    let files = blocking(command_line::shell_history_files).await?;
    if files.is_empty() {
        state.mark_import_offered().map_err(|err| err.to_string())?;
    }
    Ok(files)
}

/// Imports the commands of the shell history files, and answers the offer. Returns how many
/// commands the files held.
#[tauri::command]
pub async fn history_import(app: AppHandle) -> Result<usize, String> {
    let history = app.state::<History>().inner().clone();
    let (count, saved) = blocking(move || command_line::import_shell_histories(&history)).await?;
    // The offer is answered once the commands are saved: should the app end first, it is made
    // again, and importing twice keeps each command once.
    if saved {
        app.state::<StateStore>()
            .mark_import_offered()
            .map_err(|err| err.to_string())?;
    }
    Ok(count)
}

/// Answers the offer to import without importing.
#[tauri::command]
pub fn history_import_declined(state: State<'_, StateStore>) -> Result<(), String> {
    state.mark_import_offered().map_err(|err| err.to_string())
}

/// ⌥E: edits `text`, the command line, in the editor the shell's `VISUAL` or `EDITOR` names, run
/// at its prompt (SCL-63). Once the editor exits, returns the text as it left it, for the page to
/// put in the line's place without running it. `None` when the shell's prompt went first.
#[tauri::command]
pub async fn command_line_edit(
    app: AppHandle,
    session: u64,
    text: String,
) -> Result<Option<String>, String> {
    blocking(move || {
        let (done, edited) = mpsc::channel();
        app.state::<Sessions>()
            .ask_hook(session, move |hook, ctx| tab(hook).line.edit(ctx, &text, done))??;
        match edited.recv() {
            Ok(Ok(text)) => Ok(Some(text)),
            Ok(Err(err)) => Err(format!("The edited command could not be read: {err}")),
            Err(_) => Ok(None),
        }
    })
    .await?
}

/// ⌥H or F1: shows the manual page of the command at `cursor` (UTF-16 code units) in `text` with
/// `man`, run at the shell's prompt, after which the line is as it was (SCL-64).
#[tauri::command]
pub async fn command_line_manual(
    app: AppHandle,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<Manual, String> {
    let context = ShellContext::of(&app.state::<Sessions>(), session);
    blocking(move || {
        let (manual, command) = shortcuts::manual(&text, cursor, &context, &app.state::<ManPages>());
        if let Some(command) = command {
            app.state::<Sessions>().run_at_prompt(session, command)?;
        }
        Ok(manual)
    })
    .await?
}

/// ⌥W: what the command at `cursor` (UTF-16 code units) in `text` is, in a line, as the
/// completion menu describes it (SCL-64). `None` when the cursor is in no command.
#[tauri::command]
pub async fn command_line_describe(
    app: AppHandle,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<Option<Description>, String> {
    let context = ShellContext::of(&app.state::<Sessions>(), session);
    blocking(move || {
        shortcuts::description(
            &text,
            cursor,
            &context,
            &app.state::<ManPages>(),
            &app.state::<Commands>(),
            &app.state::<Abbreviations>().get(),
        )
    })
    .await
}

/// ⌥L: what the directory at `cursor` (UTF-16 code units) in `text` holds, or the shell's own
/// directory's, for the page to show under the line, which stays as it is (SCL-65).
#[tauri::command]
pub async fn command_line_list(
    sessions: State<'_, Sessions>,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<DirectoryListing, String> {
    let context = ShellContext::of(&sessions, session);
    blocking(move || shortcuts::listing(&text, cursor, &context)).await?
}

/// ⌥← (`back`) or ⌥→ on an empty line: the command that goes to the directory before or after
/// the one the prompt is in, among those it was in, for the page to show and run; `None` when
/// there is none (SCL-66).
#[tauri::command]
pub async fn command_line_directory(
    app: AppHandle,
    session: u64,
    back: bool,
) -> Result<Option<String>, String> {
    let dir = blocking(move || {
        app.state::<Sessions>()
            .ask_hook(session, move |hook, _| tab(hook).line.directory_step(back))
    })
    .await??;
    Ok(dir.map(|dir| shortcuts::cd_command(&dir, &platform::home_dir())))
}

/// The highlighting of `text` typed at the session's prompt.
#[tauri::command]
pub async fn command_line_highlight(
    app: AppHandle,
    session: u64,
    text: String,
) -> Result<Highlight, String> {
    let context = ShellContext::of(&app.state::<Sessions>(), session);
    blocking(move || {
        highlight::highlight_line(
            &text,
            &context,
            &app.state::<Commands>(),
            &app.state::<Abbreviations>().get(),
        )
    })
    .await
}
