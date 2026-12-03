//! The smart command line's providers (§6) that need the file system, the history or the shell:
//! for now, autosuggestions (SCL-10 – SCL-14), highlighting (SCL-20 – SCL-24, `highlight`) and
//! Tab completion (SCL-30 – SCL-36, `completion`). The editing itself happens in the page
//! (`src/js/command-line.js`), which asks for a suggestion and the highlighting after each
//! change, and for completions on Tab, and never waits on them (SCL-09).

pub mod completion;
pub mod highlight;
pub mod history;

use std::path::Path;
use std::time::Duration;

use tauri::State;

use crate::platform;
use crate::session::Sessions;
use crate::shell::names::ShellNames;
use crate::shell::words::Syntax;
use crate::shell::Adapter;
use completion::{Commands, Completion, ManPages, Request, Sources};
use history::{resolve, Entry, History};

/// How many history entries are weighed for one suggestion.
const CANDIDATES: usize = 16;
/// How long checking that their paths still exist may take (SCL-09). Together with completing,
/// this keeps suggestions within 50 ms of the keystroke (PERF-04).
const PATHS_TIMEOUT: Duration = Duration::from_millis(20);
/// How long completing may take.
const COMPLETION_TIMEOUT: Duration = Duration::from_millis(20);

/// The whole command to suggest for `text` typed at the session's prompt, or `None`.
#[tauri::command]
pub async fn command_line_suggest(
    sessions: State<'_, Sessions>,
    history: State<'_, History>,
    commands: State<'_, Commands>,
    session: u64,
    text: String,
) -> Result<Option<String>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let cwd = sessions.cwd(session);
    let path_env = sessions.shell_path(session);
    let names = sessions.shell_names(session);
    let syntax = syntax(sessions.adapter(session), names.as_deref());
    let (history, commands) = (history.inner().clone(), commands.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let home = platform::home_dir();
        let shell = Shell {
            syntax: &syntax,
            cwd: cwd.as_deref(),
            home: &home,
            path_env: path_env.as_deref(),
            names: names.as_deref(),
        };
        suggest(&history, &commands, &text, &shell)
    })
    .await
    .map_err(|err| err.to_string())
}

/// The completion of the word before the cursor in `text` typed at the session's prompt
/// (SCL-30 – SCL-36). `cursor` and the offsets returned count UTF-16 code units, as the page's
/// strings do. `None` where there is nothing to complete.
#[tauri::command]
pub async fn command_line_complete(
    sessions: State<'_, Sessions>,
    commands: State<'_, Commands>,
    man_pages: State<'_, ManPages>,
    session: u64,
    text: String,
    cursor: usize,
) -> Result<Option<Completion>, String> {
    let cwd = sessions.cwd(session);
    let path_env = sessions.shell_path(session);
    let names = sessions.shell_names(session);
    let syntax = syntax(sessions.adapter(session), names.as_deref());
    let (commands, man_pages) = (commands.inner().clone(), man_pages.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let home = platform::home_dir();
        let utf16 = utf16_offsets(&text);
        let request = Request {
            line: &text,
            cursor: byte_offset(&text, &utf16, cursor),
            syntax: &syntax,
            cwd: cwd.as_deref()?,
            home: &home,
            path_env: path_env.as_deref(),
            names: names.as_deref(),
        };
        let sources = Sources {
            commands: &commands,
            man_pages: &man_pages,
        };
        let mut completion = completion::complete(&request, &sources)?;
        completion.start = utf16[completion.start];
        completion.end = utf16[completion.end];
        Some(completion)
    })
    .await
    .map_err(|err| err.to_string())
}

/// For each byte of `line`, and its end, how many UTF-16 code units come before it. The bytes
/// inside a character map to the character's end, so a range always covers whole characters.
pub fn utf16_offsets(line: &str) -> Vec<usize> {
    let mut offsets = vec![0; line.len() + 1];
    let mut units = 0;
    for (at, c) in line.char_indices() {
        offsets[at] = units;
        units += c.len_utf16();
        offsets[at + 1..at + c.len_utf8()].fill(units);
    }
    offsets[line.len()] = units;
    offsets
}

/// The byte of `line` at UTF-16 offset `units`, given its `utf16_offsets`: the start of the
/// character there, or of the next one inside a character, or the end of the line.
fn byte_offset(line: &str, utf16: &[usize], units: usize) -> usize {
    (0..=line.len())
        .find(|&at| line.is_char_boundary(at) && utf16[at] >= units)
        .unwrap_or(line.len())
}

/// How a session's shell reads a line: as its adapter does, with the options it reported. A
/// shell without integration has no smart command line; bash's syntax stands in.
fn syntax(adapter: Option<Adapter>, names: Option<&ShellNames>) -> Syntax {
    let mut syntax = Syntax::of(adapter.unwrap_or(Adapter::Bash));
    if let Some(names) = names {
        syntax.comments = names.comments;
    }
    syntax
}

/// How the session's shell reads a line, where it runs, and what it would run.
pub struct Shell<'a> {
    pub syntax: &'a Syntax,
    pub cwd: Option<&'a Path>,
    pub home: &'a Path,
    pub path_env: Option<&'a str>,
    pub names: Option<&'a ShellNames>,
}

/// The most likely whole command for `text` typed in the shell's directory (SCL-10): a command
/// from the history that starts with it, favoring those run in that directory, then the newest,
/// and passing over those whose paths are gone (SCL-13). Failing that, `text` completed as Tab
/// would complete it. A multi-line command is suggested whole (SCL-14).
pub fn suggest(
    history: &History,
    commands: &Commands,
    text: &str,
    shell: &Shell,
) -> Option<String> {
    let Shell { cwd, home, .. } = *shell;
    let candidates = history.candidates(text, cwd.and_then(Path::to_str), CANDIDATES);
    if !candidates.is_empty() {
        return Some(pick(candidates, cwd, home));
    }
    completion::complete_line(
        text,
        shell.syntax,
        cwd?,
        home,
        shell.path_env,
        shell.names,
        commands,
        COMPLETION_TIMEOUT,
    )
}

/// The first of `candidates` whose recorded paths all still exist from `cwd`, or else the first
/// of them: a missing path ranks a command lower, but does not rule it out (SCL-13).
fn pick(mut candidates: Vec<Entry>, cwd: Option<&Path>, home: &Path) -> String {
    let checks: Vec<Vec<_>> = match cwd {
        Some(cwd) if candidates.iter().any(|entry| !entry.paths.is_empty()) => candidates
            .iter()
            .map(|entry| {
                entry
                    .paths
                    .iter()
                    .map(|path| resolve(path, cwd, home))
                    .collect()
            })
            .collect(),
        _ => return candidates.swap_remove(0).cmd,
    };
    let valid = platform::fs::with_deadline(PATHS_TIMEOUT, move || {
        checks
            .iter()
            .position(|paths| paths.iter().all(|path| path.exists()))
    });
    let best = valid.flatten().unwrap_or(0);
    candidates.swap_remove(best).cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-suggest-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn history_comes_first_then_completion() {
        let dir = temp_dir("sources");
        fs::create_dir_all(dir.join("gone")).unwrap();
        fs::write(dir.join("kept.txt"), b"").unwrap();
        fs::write(dir.join("other.txt"), b"").unwrap();
        let history = History::open(dir.join("history.jsonl"));
        let commands = Commands::default();
        let syntax = Syntax::default();
        let shell = Shell {
            syntax: &syntax,
            cwd: Some(&dir),
            home: &dir,
            path_env: None,
            names: None,
        };
        let suggest = |text: &str| suggest(&history, &commands, text, &shell);

        history.record("git checkout main", None);
        history.record("cat kept.txt", Some(dir.clone()));
        history.record("cat gone", Some(dir.clone()));
        history.record("for x in a b\ndo echo $x\ndone", Some(dir.clone()));
        history.flush();
        fs::remove_dir(dir.join("gone")).unwrap();

        // AT-05: the rest of the command from the history.
        assert_eq!(suggest("git ch").as_deref(), Some("git checkout main"));
        // The newest goes first, unless the files it names are gone (SCL-13).
        assert_eq!(suggest("cat ").as_deref(), Some("cat kept.txt"));
        assert_eq!(
            suggest("cat g").as_deref(),
            Some("cat gone"),
            "still suggested"
        );
        // Multi-line commands whole (SCL-14).
        assert_eq!(
            suggest("for x").as_deref(),
            Some("for x in a b\ndo echo $x\ndone")
        );
        // With no history to go on, the word is completed.
        assert_eq!(suggest("cat ot").as_deref(), Some("cat other.txt"));
        assert_eq!(suggest("echo nothing"), None);
    }

    #[test]
    fn offsets_count_utf16_code_units_both_ways() {
        let line = "é😀a";
        let utf16 = utf16_offsets(line);
        assert_eq!(utf16, [0, 1, 1, 3, 3, 3, 3, 4]);
        assert_eq!(byte_offset(line, &utf16, 0), 0);
        assert_eq!(byte_offset(line, &utf16, 1), 2);
        assert_eq!(
            byte_offset(line, &utf16, 2),
            6,
            "inside a character: the next one"
        );
        assert_eq!(byte_offset(line, &utf16, 3), 6);
        assert_eq!(byte_offset(line, &utf16, 4), 7);
        assert_eq!(byte_offset(line, &utf16, 9), 7);
    }
}
