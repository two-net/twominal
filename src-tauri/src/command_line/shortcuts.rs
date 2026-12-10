//! The smart command line's shortcuts that run a program beside the line or look something up for
//! it, and leave the line as it is: the user's editor (⌥E, SCL-63, SI-08), the manual page and the
//! description of the command at the cursor (⌥H or F1, and ⌥W, SCL-64), the directory at the
//! cursor (⌥L, SCL-65), and the directories the prompt was in (⌥← and ⌥→ on an empty line,
//! SCL-66). The page asks; the editor and `man` run at the shell's prompt, in the terminal, and
//! the rest comes back for the page to show under the line.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;
use tauri::State;

use super::completion::{command_at, word_at, CommandAt, Commands, ManPages};
use super::history::resolve;
use super::{byte_offset, syntax, utf16_offsets};
use crate::platform;
use crate::platform::fs::{list_dir, with_deadline, Entry};
use crate::platform::paths::shorten_home;
use crate::session::{Program, Sessions};
use crate::settings::{Abbreviation, SettingsStore};
use crate::shell::names::ShellNames;
use crate::shell::{self, words::Syntax};

/// How long each step of finding and reading a manual page may take.
const PAGE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long looking at a directory that ⌥L or ⌥← might go to may take (SCL-09).
const DIRECTORY_TIMEOUT: Duration = Duration::from_millis(500);
/// The most entries ⌥L lists.
const MAX_LISTED: usize = 2_000;

/// ⌥E: edits `text`, the command line, in the editor the shell's `VISUAL` or `EDITOR` names, run
/// at its prompt (SCL-63). Once the editor exits, returns the text as it left it, for the page to
/// put in the line's place without running it. `None` when the shell's prompt went first.
#[tauri::command]
pub async fn command_line_edit(
    sessions: State<'_, Sessions>,
    session: u64,
    text: String,
) -> Result<Option<String>, String> {
    let (done, edited) = mpsc::channel();
    sessions
        .program(session, Program::Edit { text, done })
        .await?;
    let edited = tauri::async_runtime::spawn_blocking(move || edited.recv())
        .await
        .map_err(|err| err.to_string())?;
    match edited {
        Ok(Ok(text)) => Ok(Some(text)),
        Ok(Err(err)) => Err(format!("The edited command could not be read: {err}")),
        Err(_) => Ok(None),
    }
}

/// What ⌥H did.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum Manual {
    /// `man` shows the page of the command called `name`, in the terminal.
    Opened { name: String },
    /// The command called `name` has no page.
    NotFound { name: String },
    /// The cursor is in no command.
    NoCommand,
}

/// ⌥H or F1: shows the manual page of the command at `cursor` (UTF-16 code units) in `text` with
/// `man`, run at the shell's prompt, after which the line is as it was (SCL-64).
#[tauri::command]
pub async fn command_line_manual(
    sessions: State<'_, Sessions>,
    man_pages: State<'_, ManPages>,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<Manual, String> {
    let Some(found) = command_at_cursor(&sessions, session, &text, cursor) else {
        return Ok(Manual::NoCommand);
    };
    let path_env = sessions.shell_path(session);
    let (man_pages, page) = (man_pages.inner().clone(), found.page.clone());
    let exists = tauri::async_runtime::spawn_blocking(move || {
        man_pages
            .page(&page, path_env.as_deref(), true, PAGE_TIMEOUT)
            .is_some()
    })
    .await
    .map_err(|err| err.to_string())?;
    if !exists {
        return Ok(Manual::NotFound { name: found.name });
    }
    let command = format!("man {}", shell::quote(&found.page));
    sessions.program(session, Program::Run(command)).await?;
    Ok(Manual::Opened { name: found.name })
}

/// The command ⌥W describes, and what it is.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Description {
    pub name: String,
    /// `None` when nothing says.
    pub description: Option<String>,
}

/// ⌥W: what the command at `cursor` (UTF-16 code units) in `text` is, in a line, as the
/// completion menu describes it (SCL-64). `None` when the cursor is in no command.
#[tauri::command]
pub async fn command_line_describe(
    sessions: State<'_, Sessions>,
    man_pages: State<'_, ManPages>,
    commands: State<'_, Commands>,
    settings: State<'_, SettingsStore>,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<Option<Description>, String> {
    let Some(found) = command_at_cursor(&sessions, session, &text, cursor) else {
        return Ok(None);
    };
    let names = sessions.shell_names(session);
    let path_env = sessions.shell_path(session);
    let abbreviations = settings.abbreviations();
    let (man_pages, commands) = (man_pages.inner().clone(), commands.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let path_env = path_env.as_deref();
        let summary = |page: &str| {
            man_pages
                .page(page, path_env, true, PAGE_TIMEOUT)
                .and_then(|page| page.summary.clone())
        };
        let program = |name: &str| path_env.is_some_and(|path| commands.find(path, name));
        let description = describe(&found, names.as_deref(), &abbreviations, summary, program);
        Some(Description {
            name: found.name,
            description,
        })
    })
    .await
    .map_err(|err| err.to_string())
}

/// What `found` is, as the completion menu says: the user's abbreviation (SCL-52), the shell's
/// alias, function or builtin, in the order the shell looks, else what its manual page's
/// `summary` says, else that it is a `program` on the shell's `PATH`.
fn describe(
    found: &CommandAt,
    names: Option<&ShellNames>,
    abbreviations: &[Abbreviation],
    summary: impl FnOnce(&str) -> Option<String>,
    program: impl FnOnce(&str) -> bool,
) -> Option<String> {
    let name = found.command.as_str();
    // A git subcommand has its own page.
    if found.page == found.command {
        if let Some(abbreviation) = abbreviations.iter().find(|a| a.name == name) {
            return Some(if abbreviation.description.is_empty() {
                abbreviation.expansion.clone()
            } else {
                abbreviation.description.clone()
            });
        }
        if let Some(names) = names {
            for (set, what) in [
                (&names.aliases, "Alias"),
                (&names.functions, "Function"),
                (&names.builtins, "Builtin"),
            ] {
                if set.contains(name) {
                    return Some(what.into());
                }
            }
        }
    }
    let own_page = found.page == found.command;
    summary(&found.page).or_else(|| (own_page && program(name)).then(|| "Command".into()))
}

/// The command at `cursor`, in UTF-16 code units, in `text` typed at the session's prompt.
fn command_at_cursor(
    sessions: &Sessions,
    session: u64,
    text: &str,
    cursor: usize,
) -> Option<CommandAt> {
    let syntax = session_syntax(sessions, session);
    let utf16 = utf16_offsets(text);
    command_at(text, byte_offset(text, &utf16, cursor), &syntax)
}

fn session_syntax(sessions: &Sessions, session: u64) -> Syntax {
    syntax(
        sessions.adapter(session),
        sessions.shell_names(session).as_deref(),
    )
}

/// A directory ⌥L lists: its name, short for the page to show, and what it holds.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryListing {
    pub dir: String,
    pub entries: Vec<Entry>,
    /// It holds more than these.
    pub truncated: bool,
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
    let cwd = sessions
        .cwd(session)
        .ok_or("The shell’s directory isn’t known.")?;
    let syntax = session_syntax(&sessions, session);
    let utf16 = utf16_offsets(&text);
    let word = word_at(&text, byte_offset(&text, &utf16, cursor), &syntax)
        .filter(|word| !word.expands)
        .map(|word| word.text);
    tauri::async_runtime::spawn_blocking(move || {
        let home = platform::home_dir();
        let dir = with_deadline(DIRECTORY_TIMEOUT, {
            let (cwd, home) = (cwd.clone(), home.clone());
            move || {
                let dir = directory_to_list(word.as_deref(), &cwd, &home, Path::is_dir);
                dir.canonicalize().unwrap_or(dir)
            }
        })
        .unwrap_or(cwd);
        let listing = list_dir(dir.clone(), MAX_LISTED, DIRECTORY_TIMEOUT)
            .map_err(|err| format!("{}: {err}", shorten_home(&dir, &home)))?;
        Ok(DirectoryListing {
            dir: shorten_home(&dir, &home),
            entries: listing.entries,
            truncated: listing.truncated,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

/// The directory ⌥L lists for `word`, the one at the cursor, as fish chooses it: the directory
/// the word names; else the one it would be in, if that is another than `cwd`; else `cwd`.
fn directory_to_list(
    word: Option<&str>,
    cwd: &Path,
    home: &Path,
    is_dir: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(word) = word.filter(|word| !word.is_empty()) {
        let path = resolve(word, cwd, home);
        if is_dir(&path) {
            return path;
        }
        if let Some(parent) = path.parent().filter(|parent| *parent != cwd) {
            if is_dir(parent) {
                return parent.to_owned();
            }
        }
    }
    cwd.to_owned()
}

/// ⌥← (`back`) or ⌥→ on an empty line: the command that goes to the directory before or after
/// the one the prompt is in, among those it was in, for the page to show and run; `None` when
/// there is none (SCL-66).
#[tauri::command]
pub async fn command_line_directory(
    sessions: State<'_, Sessions>,
    session: u64,
    back: bool,
) -> Result<Option<String>, String> {
    let dir = sessions.directory_step(session, back).await?;
    Ok(dir.map(|dir| format!("cd {}", cd_target(&dir, &platform::home_dir()))))
}

/// `dir` as `cd` is to be given it: from `~` when it is in `home`, and quoted where it must be.
fn cd_target(dir: &Path, home: &Path) -> String {
    match dir.strip_prefix(home) {
        Ok(rest) if home != Path::new("/") => {
            if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", shell::quote(&rest.to_string_lossy()))
            }
        }
        _ => shell::quote(&dir.to_string_lossy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn found(command: &str, name: &str, page: &str) -> CommandAt {
        CommandAt {
            command: command.into(),
            name: name.into(),
            page: page.into(),
        }
    }

    #[test]
    fn commands_are_described_as_the_completion_menu_describes_them() {
        let names = ShellNames {
            aliases: HashSet::from(["ll".to_owned()]),
            builtins: HashSet::from(["cd".to_owned()]),
            ..ShellNames::default()
        };
        let abbreviations = [Abbreviation {
            name: "gco".into(),
            expansion: "git checkout".into(),
            description: String::new(),
            anywhere: false,
        }];
        let page = |page: &str| (page == "ls" || page == "git-log").then(|| format!("{page} page"));
        let describe = |found: CommandAt| {
            describe(&found, Some(&names), &abbreviations, page, |name| {
                name == "tool"
            })
        };
        assert_eq!(
            describe(found("ls", "ls", "ls")).as_deref(),
            Some("ls page")
        );
        assert_eq!(describe(found("ll", "ll", "ll")).as_deref(), Some("Alias"));
        assert_eq!(
            describe(found("cd", "cd", "cd")).as_deref(),
            Some("Builtin")
        );
        assert_eq!(
            describe(found("gco", "gco", "gco")).as_deref(),
            Some("git checkout")
        );
        assert_eq!(
            describe(found("git", "git log", "git-log")).as_deref(),
            Some("git-log page")
        );
        assert_eq!(
            describe(found("tool", "tool", "tool")).as_deref(),
            Some("Command")
        );
        assert_eq!(describe(found("nope", "nope", "nope")), None);
        // A subcommand with no page of its own is not described as the command it belongs to.
        assert_eq!(describe(found("tool", "tool sub", "tool-sub")), None);
    }

    #[test]
    fn the_directory_listed_is_the_words_its_own_or_the_shells() {
        let (cwd, home) = (Path::new("/w"), Path::new("/h"));
        let dirs = ["/w", "/w/src", "/h", "/h/docs", "/"];
        let list = |word: Option<&str>| {
            directory_to_list(word, cwd, home, |path| {
                dirs.iter().any(|dir| path == Path::new(dir))
            })
        };
        assert_eq!(list(Some("src")), Path::new("/w/src"));
        assert_eq!(
            list(Some("src/ma")),
            Path::new("/w/src"),
            "the one it would be in"
        );
        assert_eq!(list(Some("~/docs")), Path::new("/h/docs"));
        assert_eq!(list(Some("~")), Path::new("/h"));
        assert_eq!(list(Some("/")), Path::new("/"));
        assert_eq!(
            list(Some("README")),
            cwd,
            "a file here: the shell's directory"
        );
        assert_eq!(list(Some("-la")), cwd);
        assert_eq!(list(Some("nope/x")), cwd, "nowhere: the shell's directory");
        assert_eq!(list(None), cwd);
    }

    #[test]
    fn cd_goes_to_a_directory_by_its_short_name_quoted() {
        let home = Path::new("/Users/me");
        assert_eq!(cd_target(Path::new("/Users/me"), home), "~");
        assert_eq!(cd_target(Path::new("/Users/me/src/app"), home), "~/src/app");
        assert_eq!(cd_target(Path::new("/Users/me/my dir"), home), "~/'my dir'");
        assert_eq!(cd_target(Path::new("/tmp"), home), "/tmp");
        assert_eq!(cd_target(Path::new("/Users/mexico"), home), "/Users/mexico");
        assert_eq!(cd_target(Path::new("/x"), Path::new("/")), "/x");
    }
}
