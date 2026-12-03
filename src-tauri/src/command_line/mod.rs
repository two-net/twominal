//! The smart command line's providers (§6) that need the file system, the history or the shell:
//! for now, autosuggestions (SCL-10 – SCL-14) and highlighting (SCL-20 – SCL-24, `highlight`).
//! The editing itself happens in the page (`src/js/command-line.js`), which asks for a
//! suggestion and the highlighting after each change and never waits on them (SCL-09).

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
use completion::Commands;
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
    let syntax = syntax(
        sessions.adapter(session),
        sessions.shell_names(session).as_deref(),
    );
    let (history, commands) = (history.inner().clone(), commands.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let home = platform::home_dir();
        suggest(
            &history,
            &commands,
            &text,
            &syntax,
            cwd.as_deref(),
            path_env.as_deref(),
            &home,
        )
    })
    .await
    .map_err(|err| err.to_string())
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

/// The most likely whole command for `text` typed in `cwd` (SCL-10): a command from the history
/// that starts with it, favoring those run in `cwd`, then the newest, and passing over those
/// whose paths are gone (SCL-13). Failing that, `text` completed as `syntax` reads it. A
/// multi-line command is suggested whole (SCL-14).
pub fn suggest(
    history: &History,
    commands: &Commands,
    text: &str,
    syntax: &Syntax,
    cwd: Option<&Path>,
    path_env: Option<&str>,
    home: &Path,
) -> Option<String> {
    let candidates = history.candidates(text, cwd.and_then(Path::to_str), CANDIDATES);
    if !candidates.is_empty() {
        return Some(pick(candidates, cwd, home));
    }
    completion::complete(
        text,
        syntax,
        cwd?,
        home,
        path_env,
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
        let here = Some(dir.as_path());
        let syntax = Syntax::default();
        let suggest = |text: &str| suggest(&history, &commands, text, &syntax, here, None, &dir);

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
}
