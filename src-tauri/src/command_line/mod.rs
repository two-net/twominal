//! The Smart Command Line (§6): what the page's line editor asks of the file system, the history
//! and the shell. Autosuggestions (SCL-10 – SCL-14), highlighting (SCL-20 – SCL-24, `highlight`), Tab
//! completion (SCL-30 – SCL-36, `completion`), the history (SCL-40 – SCL-47, `history`) and
//! abbreviations (SCL-50 – SCL-52, `abbreviations`). The editing itself happens in the page
//! (`src/js/command-line.js`), which asks for a suggestion and the highlighting after each change,
//! for completions on Tab, for history on ↑, ↓ and ⌃R, and for an abbreviation's expansion on
//! Space, and never waits on them (SCL-09). ↩ runs the command through here, so the abbreviation
//! it ends with expands on the way to the shell, an unfinished command gets a new line instead
//! (SCL-61), and a lone directory becomes `cd` to it (SCL-67). The shortcuts that run a program
//! beside the line or look something up for it are in `shortcuts` (SCL-63 – SCL-66).
//!
//! Its interface is plain functions of the line, over what the session's shell reported
//! (`ShellContext`), the history (`History`), the commands on the shell's path (`Commands`), the
//! manual pages (`ManPages`) and the abbreviations (`Abbreviations`): `suggestion`, `completion`,
//! `expand_at`, `entered`, `search_history`, `shell_history_files`, `import_shell_histories`,
//! `highlight::highlight_line`, and the shortcuts' `manual`, `description`, `listing` and
//! `cd_command`. Offsets in the line count UTF-16 code units, as the page's strings do. App and
//! UI carries them to and from the page, and keeps the abbreviations as the settings say.

pub mod abbreviations;
pub mod completion;
pub mod directories;
pub mod editor;
pub mod highlight;
pub mod history;
pub mod line;
pub mod manpage;
pub mod matching;
pub mod shortcuts;

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use serde::Serialize;

use crate::platform;
use crate::platform::fs::{path_kind, with_deadline, Kind};
use crate::platform::paths::{resolve, shorten_home};
use crate::session::shell::names::ShellNames;
use crate::session::shell::words::{self, Role, Syntax};
use crate::session::shell::{self, ShellHistory};
use crate::session::Sessions;
use crate::settings::Abbreviation;
use completion::{Commands, Completion, ManPages, Request, Sources};
use history::{Entry, History};

/// How long checking whether a lone path on ↩ is a directory may take (SCL-09, SCL-67).
const CD_TIMEOUT: Duration = Duration::from_millis(100);
/// How many history entries are weighed for one suggestion.
const CANDIDATES: usize = 16;
/// How long checking that their paths still exist may take (SCL-09). Together with completing,
/// this keeps suggestions within 50 ms of the keystroke (PERF-04).
const PATHS_TIMEOUT: Duration = Duration::from_millis(20);
/// How long completing may take.
const COMPLETION_TIMEOUT: Duration = Duration::from_millis(20);
/// The most commands one history search sends to the page.
const MAX_SEARCH: usize = 2_000;
/// How long importing waits for the imported commands to be saved.
const IMPORT_SAVE_TIMEOUT: Duration = Duration::from_secs(5);

/// What a session's shell has told the smart command line: how it reads a line, the directory
/// it is in, where it looks for commands, and its own names. Gathered from the session at once,
/// then read on any thread.
pub struct ShellContext {
    pub syntax: Syntax,
    pub cwd: Option<PathBuf>,
    pub path_env: Option<String>,
    pub names: Option<Arc<ShellNames>>,
    pub home: PathBuf,
}

impl ShellContext {
    /// What session `id`'s shell has reported.
    pub fn of(sessions: &Sessions, id: u64) -> Self {
        let names = sessions.shell_names(id);
        Self {
            syntax: Syntax::reported(sessions.dialect(id), names.as_deref()),
            cwd: sessions.cwd(id),
            path_env: sessions.shell_path(id),
            names,
            home: platform::home_dir(),
        }
    }

    fn shell(&self) -> Shell<'_> {
        Shell {
            syntax: &self.syntax,
            cwd: self.cwd.as_deref(),
            home: &self.home,
            path_env: self.path_env.as_deref(),
            names: self.names.as_deref(),
        }
    }
}

/// The abbreviations (SCL-50), as the settings last said, for the lookups made as the user types.
#[derive(Default)]
pub struct Abbreviations(RwLock<Arc<Vec<Abbreviation>>>);

impl Abbreviations {
    pub fn get(&self) -> Arc<Vec<Abbreviation>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn set(&self, abbreviations: Vec<Abbreviation>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(abbreviations);
    }
}

/// The whole command to suggest for `text` typed at the prompt (SCL-10), or `None`.
pub fn suggestion(
    history: &History,
    commands: &Commands,
    text: &str,
    context: &ShellContext,
) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    suggest(history, commands, text, &context.shell())
}

/// The completion of the word before `cursor` in `text` (SCL-30 – SCL-36). `None` where there is
/// nothing to complete.
pub fn completion(
    text: &str,
    cursor: usize,
    context: &ShellContext,
    commands: &Commands,
    man_pages: &ManPages,
    abbreviations: &[Abbreviation],
) -> Option<Completion> {
    let utf16 = utf16_offsets(text);
    let request = Request {
        line: text,
        cursor: byte_offset(text, &utf16, cursor),
        syntax: &context.syntax,
        cwd: context.cwd.as_deref()?,
        home: &context.home,
        path_env: context.path_env.as_deref(),
        names: context.names.as_deref(),
    };
    let sources = Sources {
        commands,
        man_pages,
        abbreviations,
    };
    let mut completion = completion::complete(&request, &sources)?;
    completion.start = utf16[completion.start];
    completion.end = utf16[completion.end];
    Some(completion)
}

/// The abbreviation to expand in `text` where a word ends at `end`, as when a Space has just
/// been typed after it (SCL-50). `None` when that word doesn't expand. Reading the line takes no
/// lookups, so the answer comes at once; a bug in reading it expands nothing (REL-04).
pub fn expand_at(
    text: &str,
    end: usize,
    syntax: &Syntax,
    abbreviations: &[Abbreviation],
) -> Option<Expansion> {
    if abbreviations.is_empty() {
        return None;
    }
    std::panic::catch_unwind(|| expansion(text, end, syntax, abbreviations))
        .ok()
        .flatten()
}

/// What ↩ on `text` runs, with the abbreviations that end at `expand` expanded first (SCL-50,
/// SCL-51): `None` for an unfinished command, such as one with a quote still open or ending in a
/// pipe, which gets a new line instead (SCL-61); a lone directory path with a `/` in it as `cd`
/// to it (SCL-67); else the command as it is (SCL-04).
pub fn entered(
    text: String,
    expand: &[usize],
    context: &ShellContext,
    abbreviations: &[Abbreviation],
) -> Option<String> {
    let syntax = &context.syntax;
    let text = if abbreviations.is_empty() || expand.is_empty() {
        text
    } else {
        expanded(&text, expand, syntax, abbreviations)
    };
    if words::incomplete(&text, syntax) {
        return None;
    }
    let is_dir = |path: PathBuf| {
        with_deadline(CD_TIMEOUT, move || path_kind(&path))
            .is_some_and(|kind| matches!(kind, Some((Kind::Dir, _))))
    };
    Some(with_cd(
        text,
        syntax,
        context.cwd.as_deref(),
        &context.home,
        is_dir,
    ))
}

/// Where an abbreviation expands (SCL-50): `text` takes the place of `start` to `end`, in UTF-16
/// code units.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Expansion {
    start: usize,
    end: usize,
    text: String,
}

fn expansion(
    text: &str,
    end: usize,
    syntax: &Syntax,
    abbreviations: &[Abbreviation],
) -> Option<Expansion> {
    let utf16 = utf16_offsets(text);
    let end = exact_byte(text, &utf16, end)?;
    let (range, expansion) = abbreviations::expansion_at(text, end, syntax, abbreviations)?;
    Some(Expansion {
        start: utf16[range.start],
        end: utf16[range.end],
        text: expansion.to_owned(),
    })
}

/// What ↩ did with the line.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Entered {
    /// The shell got the command to run.
    Ran,
    /// The command is unfinished, so ↩ starts a new line of it instead, and nothing ran (SCL-61).
    Newline,
}

/// `text` as the shell is to run it: a lone directory path with a `/` in it, such as `../src/`,
/// becomes `cd` to it (SCL-67), shown so as the shell runs it (SCL-04). `is_dir` says whether a
/// path in `cwd` is a directory.
fn with_cd(
    text: String,
    syntax: &Syntax,
    cwd: Option<&Path>,
    home: &Path,
    is_dir: impl FnOnce(PathBuf) -> bool,
) -> String {
    let lexed = words::lex(&text, syntax);
    let [word] = &lexed.words[..] else {
        return text;
    };
    let alone = text.trim() == &text[word.start..word.end];
    let path = word.role == Role::Command && alone && !word.expands && word.text.contains('/');
    match cwd {
        Some(cwd) if path && is_dir(resolve(&word.text, cwd, home)) => {
            format!("{}cd {}", &text[..word.start], &text[word.start..])
        }
        _ => text,
    }
}

fn expanded(text: &str, ends: &[usize], syntax: &Syntax, abbreviations: &[Abbreviation]) -> String {
    let utf16 = utf16_offsets(text);
    let ends: Vec<usize> = ends
        .iter()
        .filter_map(|&end| exact_byte(text, &utf16, end))
        .collect();
    abbreviations::expand_all(text, &ends, syntax, abbreviations)
}

/// A command a history search found (SCL-42): where it ran, home shortened to `~`, when, in
/// seconds since 1970 (0 when unknown), and the parts that matched, in UTF-16 code units.
#[derive(Debug, Serialize)]
pub struct HistoryItem {
    cmd: String,
    dir: Option<String>,
    time: u64,
    ranges: Vec<[usize; 2]>,
}

/// Up to `limit` of the commands that match, best first, and how many match in all.
#[derive(Debug, Serialize)]
pub struct HistorySearch {
    items: Vec<HistoryItem>,
    total: usize,
}

pub fn search_history(history: &History, query: &str, limit: usize, home: &Path) -> HistorySearch {
    let (found, total) = history.search(query, limit.min(MAX_SEARCH));
    let items = found
        .into_iter()
        .map(|found| {
            let utf16 = utf16_offsets(&found.entry.cmd);
            HistoryItem {
                ranges: found
                    .ranges
                    .iter()
                    .map(|range| [utf16[range.start], utf16[range.end]])
                    .collect(),
                dir: found
                    .entry
                    .cwd
                    .as_deref()
                    .map(|cwd| shorten_home(Path::new(cwd), home)),
                time: found.entry.time,
                cmd: found.entry.cmd,
            }
        })
        .collect();
    HistorySearch { items, total }
}

/// A shell's history file offered for importing, home shortened to `~`, and how many commands
/// it holds.
#[derive(Debug, Serialize)]
pub struct HistoryFile {
    shell: &'static str,
    path: String,
    count: usize,
}

/// The history files of the user's shells.
fn shell_histories() -> Vec<ShellHistory> {
    shell::histories(&platform::home_dir())
}

/// The shells' history files to offer importing (SCL-46).
pub fn shell_history_files() -> Vec<HistoryFile> {
    let home = platform::home_dir();
    shell_histories()
        .iter()
        .map(|file| HistoryFile {
            shell: file.shell,
            path: shorten_home(&file.path, &home),
            count: file.commands.len(),
        })
        .collect()
}

/// Imports the commands of the shells' history files into `history` (SCL-46). Returns how many
/// commands the files held, and whether they are saved.
pub fn import_shell_histories(history: &History) -> (usize, bool) {
    let commands: Vec<(String, u64)> = shell_histories()
        .into_iter()
        .flat_map(|file| file.commands)
        .collect();
    let count = commands.len();
    history.import(commands);
    (count, history.flush(IMPORT_SAVE_TIMEOUT))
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
pub fn byte_offset(line: &str, utf16: &[usize], units: usize) -> usize {
    (0..=line.len())
        .find(|&at| line.is_char_boundary(at) && utf16[at] >= units)
        .unwrap_or(line.len())
}

/// The byte of `line` at exactly UTF-16 offset `units`, given its `utf16_offsets`: where a
/// character starts, or the end of the line. `None` inside a character or past the end.
fn exact_byte(line: &str, utf16: &[usize], units: usize) -> Option<usize> {
    (0..=line.len()).find(|&at| line.is_char_boundary(at) && utf16[at] == units)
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
            .position(|paths| paths.iter().all(|path| platform::fs::exists(path)))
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
        let history = History::open(dir.join("history.jsonl"), 100, Box::new(|| ()));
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

        history.record(1, "git checkout main", None);
        history.record(1, "cat kept.txt", Some(dir.clone()));
        history.record(1, "cat gone", Some(dir.clone()));
        history.record(1, "for x in a b\ndo echo $x\ndone", Some(dir.clone()));
        assert!(history.flush(std::time::Duration::from_secs(10)));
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
    fn history_search_counts_in_utf16_and_shortens_home() {
        let dir = temp_dir("search");
        let history = History::open(dir.join("history.jsonl"), 100, Box::new(|| ()));
        history.record(1, "echo 😀 main", Some(dir.join("src")));
        history.record(1, "ls", Some(PathBuf::from("/tmp")));
        history.record(1, "make", None);
        assert!(history.flush(std::time::Duration::from_secs(10)));
        let found = search_history(&history, "main", 10, &dir);
        assert_eq!(found.total, 1);
        let item = &found.items[0];
        assert_eq!(item.cmd, "echo 😀 main");
        assert_eq!(item.ranges, [[8, 12]], "the emoji is two code units");
        assert_eq!(item.dir.as_deref(), Some("~/src"));
        let found = search_history(&history, "", 10, &dir);
        let dirs: Vec<Option<&str>> = found.items.iter().map(|item| item.dir.as_deref()).collect();
        assert_eq!(dirs, [None, Some("/tmp"), Some("~/src")]);
    }

    #[test]
    fn a_lone_directory_path_runs_as_cd_to_it() {
        let dir = temp_dir("cd");
        fs::create_dir_all(dir.join("src/app")).unwrap();
        fs::write(dir.join("src/run.sh"), b"").unwrap();
        let syntax = shell::testing::zsh();
        let home = dir.join("src");
        let run = |text: &str| {
            with_cd(text.to_owned(), &syntax, Some(&dir), &home, |path| {
                path.is_dir()
            })
        };
        assert_eq!(run("src/"), "cd src/");
        assert_eq!(run("./src/app"), "cd ./src/app");
        assert_eq!(run("~/app/"), "cd ~/app/");
        assert_eq!(run("/"), "cd /");
        assert_eq!(
            run(" src/"),
            " cd src/",
            "a command kept from the history stays so"
        );
        // Not a directory alone, or without a `/`: as typed.
        assert_eq!(run("src"), "src");
        assert_eq!(run("src/run.sh"), "src/run.sh");
        assert_eq!(run("src/nope/"), "src/nope/");
        assert_eq!(run("src/ &"), "src/ &");
        assert_eq!(run("ls src/"), "ls src/");
        assert_eq!(run("$HOME/"), "$HOME/");
        assert_eq!(run("'src/'"), "cd 'src/'", "quoted, as the shell reads it");
        assert_eq!(
            with_cd("src/".into(), &syntax, None, &home, |_| true),
            "src/",
            "nowhere to look"
        );
    }

    #[test]
    fn expansions_count_utf16_code_units() {
        let syntax = Syntax::default();
        let abbreviations = [Abbreviation {
            name: "gco".into(),
            expansion: "git checkout".into(),
            ..Abbreviation::default()
        }];
        // The emoji is two code units and four bytes.
        let text = "😀; gco ";
        assert_eq!(
            expansion(text, 7, &syntax, &abbreviations),
            Some(Expansion {
                start: 4,
                end: 7,
                text: "git checkout".into()
            })
        );
        assert_eq!(
            expansion(text, 1, &syntax, &abbreviations),
            None,
            "inside the emoji"
        );
        assert_eq!(
            expansion(text, 6, &syntax, &abbreviations),
            None,
            "inside the word"
        );
        assert_eq!(
            expansion(text, 40, &syntax, &abbreviations),
            None,
            "past the end"
        );
        assert_eq!(
            expanded(
                "😀; gco main; gco",
                &[7, 17, 1, 99],
                &syntax,
                &abbreviations
            ),
            "😀; git checkout main; git checkout",
            "ends that aren't word ends are passed over"
        );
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

    /// A history of `size` different commands run in 100 directories, loaded.
    fn large_history(dir: &Path, size: usize) -> History {
        let verbs = [
            "git checkout",
            "git commit -m",
            "cargo test",
            "npm run",
            "ls -la",
            "cd",
            "vim",
            "make",
            "docker run",
            "kubectl get",
        ];
        let mut text = String::new();
        for n in 0..size {
            let entry = Entry {
                cmd: format!("{} item-{n}", verbs[n % verbs.len()]),
                cwd: Some(format!("/work/project-{}", n % 100)),
                time: 1_700_000_000 + n as u64,
                paths: Vec::new(),
                seq: 0,
                uses: Default::default(),
            };
            text.push_str(&serde_json::to_string(&entry).unwrap());
            text.push('\n');
        }
        let path = dir.join("history.jsonl");
        fs::write(&path, text).unwrap();
        let history = History::open(path, size, Box::new(|| ()));
        assert!(history.flush(std::time::Duration::from_secs(10)));
        history
    }

    /// PERF-04: autosuggestions from the history within 50 ms of the keystroke, at the 95th
    /// percentile, typing in a directory where none of the history ran, at the default history
    /// size and at the largest allowed. Suggesting may take half; the rest is for the page.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_suggestions_from_a_large_history() {
        use crate::perf::bench::{report, Stats};
        use std::time::Instant;

        let mut misses = Vec::new();
        for size in [50_000, 1_000_000] {
            let dir = temp_dir(&format!("perf-{size}"));
            let history = large_history(&dir, size);
            let here = dir.join("here");
            fs::create_dir_all(&here).unwrap();
            let commands = Commands::default();
            let syntax = Syntax::default();
            let shell = Shell {
                syntax: &syntax,
                cwd: Some(&here),
                home: &dir,
                path_env: None,
                names: None,
            };
            let mut samples = Vec::new();
            for typed in ["git checkout item-40", "kubectl get pods", "zz top"] {
                for end in 1..=typed.len() {
                    let started = Instant::now();
                    suggest(&history, &commands, &typed[..end], &shell);
                    samples.push(started.elapsed());
                }
            }
            let stats = Stats::of(samples);
            let name = format!("suggest while typing, {size} commands in the history");
            report(&name, &stats);
            if stats.p95 >= Duration::from_millis(25) {
                misses.push(name);
            }
        }
        assert!(misses.is_empty(), "too slow: {misses:?}");
    }
}
