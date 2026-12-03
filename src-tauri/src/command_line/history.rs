//! Command history, as far as autosuggestions need it (SCL-10, SCL-13): each command run from the
//! smart command line, with where and when it ran. It is shared live by every tab and window,
//! since they all run in this one process.
//!
//! The history is kept in memory and saved to a file only the user can read (SEC-02), replaced
//! whole and atomically, so a crash or a second tab never leaves it corrupt or cut short
//! (REL-03). One thread loads it, takes new commands in order and saves them, so neither
//! startup nor running a command waits on the disk.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::platform;
use crate::shell::words::{words, Role};

/// How many commands the history keeps (Appendix C).
pub const HISTORY_SIZE: usize = 50_000;
/// How many arguments of a command are checked for naming paths as it is recorded.
const MAX_PATHS: usize = 8;
/// How long checking them may take before the command is kept without them (SCL-09).
const PATHS_TIMEOUT: Duration = Duration::from_millis(200);

/// One command in the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The command, exactly as it ran; it may span several lines.
    pub cmd: String,
    /// The shell's directory when it ran, if known and valid UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// When it last ran, in seconds since 1970.
    #[serde(default)]
    pub time: u64,
    /// Its arguments that named existing files or directories when it ran, as typed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

/// What the history thread is asked to do.
enum Job {
    Record {
        cmd: String,
        cwd: Option<PathBuf>,
        time: u64,
    },
    /// Answers once everything asked before is saved.
    #[cfg(test)]
    Flush(Sender<()>),
}

/// The command history. Clones share it.
#[derive(Clone)]
pub struct History {
    entries: Arc<RwLock<Vec<Entry>>>,
    jobs: Sender<Job>,
}

impl History {
    /// Opens the history saved at `path`. It loads in the background and is empty until then.
    pub fn open(path: PathBuf) -> Self {
        Self::with_capacity(path, HISTORY_SIZE)
    }

    fn with_capacity(path: PathBuf, capacity: usize) -> Self {
        let (jobs, rx) = mpsc::channel();
        let entries = Arc::new(RwLock::new(Vec::new()));
        let shared = entries.clone();
        let started = std::thread::Builder::new()
            .name("history".into())
            .spawn(move || keep(&path, &shared, &rx, capacity));
        if let Err(err) = started {
            eprintln!("The history couldn’t start: {err}");
        }
        Self { entries, jobs }
    }

    /// Adds `cmd`, run in `cwd`, as the newest command. Blank commands and those starting with a
    /// space are never stored (SCL-45). A command already in the history moves to the end, so
    /// it is stored once with its latest use (SCL-43).
    pub fn record(&self, cmd: &str, cwd: Option<PathBuf>) {
        if cmd.trim().is_empty() || cmd.starts_with(' ') {
            return;
        }
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let _ = self.jobs.send(Job::Record {
            cmd: cmd.to_owned(),
            cwd,
            time,
        });
    }

    /// Up to `limit` commands that start with `prefix` and go on past it, most likely first:
    /// those run in `cwd` before the others, then the newest first (SCL-10).
    pub fn candidates(&self, prefix: &str, cwd: Option<&str>, limit: usize) -> Vec<Entry> {
        let entries = self.entries.read().unwrap();
        let mut here = Vec::new();
        let mut elsewhere = Vec::new();
        let matching = entries
            .iter()
            .rev()
            .filter(|entry| entry.cmd.len() > prefix.len() && entry.cmd.starts_with(prefix));
        for entry in matching {
            if cwd.is_some() && entry.cwd.as_deref() == cwd {
                here.push(entry.clone());
                if here.len() == limit {
                    break;
                }
            } else if elsewhere.len() < limit {
                elsewhere.push(entry.clone());
            }
        }
        here.extend(elsewhere);
        here.truncate(limit);
        here
    }

    /// Waits until everything recorded so far is saved.
    #[cfg(test)]
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        self.jobs.send(Job::Flush(tx)).unwrap();
        rx.recv().unwrap();
    }
}

/// Where `path`, an argument as typed, leads from `cwd`.
pub fn resolve(path: &str, cwd: &Path, home: &Path) -> PathBuf {
    cwd.join(platform::paths::expand_tilde(path, home))
}

/// The history thread: loads the file, then records commands as they come and saves them,
/// several at once when they come together, until the history is dropped.
fn keep(path: &Path, entries: &RwLock<Vec<Entry>>, jobs: &Receiver<Job>, capacity: usize) {
    let loaded = load(path, capacity);
    *entries.write().unwrap() = loaded;
    let home = platform::home_dir();
    while let Ok(first) = jobs.recv() {
        let mut changed = false;
        #[cfg(test)]
        let mut flushes = Vec::new();
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            match job {
                Job::Record { cmd, cwd, time } => {
                    let paths = cwd
                        .clone()
                        .map(|cwd| existing_paths(&cmd, cwd, home.clone()))
                        .unwrap_or_default();
                    let entry = Entry {
                        cmd,
                        cwd: cwd.and_then(|cwd| cwd.to_str().map(str::to_owned)),
                        time,
                        paths,
                    };
                    insert(&mut entries.write().unwrap(), entry, capacity);
                    changed = true;
                }
                #[cfg(test)]
                Job::Flush(done) => flushes.push(done),
            }
        }
        if changed {
            if let Err(err) = save(path, &entries.read().unwrap()) {
                eprintln!("The history couldn’t be saved: {err}");
            }
        }
        #[cfg(test)]
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Adds `entry` as the newest, dropping an older copy of its command and the oldest entries
/// beyond `capacity`.
fn insert(entries: &mut Vec<Entry>, entry: Entry, capacity: usize) {
    if let Some(older) = entries.iter().rposition(|old| old.cmd == entry.cmd) {
        entries.remove(older);
    }
    entries.push(entry);
    if entries.len() > capacity {
        entries.drain(..entries.len() - capacity);
    }
}

/// The arguments of `cmd` that name existing files or directories from `cwd`, as typed: those
/// whose paths must still exist for it to rank high as a suggestion (SCL-13). Options and words
/// the shell would expand are left out.
fn existing_paths(cmd: &str, cwd: PathBuf, home: PathBuf) -> Vec<String> {
    let arguments: Vec<String> = words(cmd)
        .into_iter()
        .filter(|word| matches!(word.role, Role::Argument | Role::Redirect))
        .filter(|word| !word.expands && !word.text.starts_with('-'))
        .filter(|word| !word.text.is_empty() && !word.text.contains('\n'))
        .map(|word| word.text)
        .take(MAX_PATHS)
        .collect();
    if arguments.is_empty() {
        return Vec::new();
    }
    platform::fs::with_deadline(PATHS_TIMEOUT, move || {
        arguments
            .into_iter()
            .filter(|path| resolve(path, &cwd, &home).exists())
            .collect()
    })
    .unwrap_or_default()
}

/// The history saved at `path`, one JSON entry per line, oldest first. A missing file is an
/// empty history; lines that cannot be read are skipped.
fn load(path: &Path, capacity: usize) -> Vec<Entry> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            eprintln!("The history couldn’t be read: {err}");
            return Vec::new();
        }
    };
    // Newest first, so a repeated command keeps its latest use.
    let mut seen = HashSet::new();
    let mut entries: Vec<Entry> = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Entry>(line).ok())
        .filter(|entry| seen.insert(entry.cmd.clone()))
        .take(capacity)
        .collect();
    entries.reverse();
    entries
}

fn save(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&serde_json::to_string(entry).map_err(io::Error::other)?);
        text.push('\n');
    }
    platform::fs::write_private_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-history-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn commands(history: &History) -> Vec<String> {
        let entries = history.entries.read().unwrap();
        entries.iter().map(|entry| entry.cmd.clone()).collect()
    }

    #[test]
    fn commands_are_stored_once_with_their_latest_use() {
        let dir = temp_dir("record");
        let file = dir.join("history.jsonl");
        let history = History::with_capacity(file.clone(), 3);
        for cmd in [
            "ls",
            "make",
            " secret",
            "",
            "  \n",
            "ls",
            "git status",
            "cd /",
        ] {
            history.record(cmd, Some(dir.clone()));
        }
        history.flush();
        // A space in front keeps a command out (SCL-45); a repeat moves to the end (SCL-43);
        // the oldest go past the capacity.
        assert_eq!(commands(&history), ["ls", "git status", "cd /"]);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "SEC-02");

        // Saved, it comes back the same, without lines that cannot be read.
        let mut text = fs::read_to_string(&file).unwrap();
        text.insert_str(0, "{not json\n{\"cmd\":\"ls\"}\n");
        fs::write(&file, text).unwrap();
        let again = History::with_capacity(file, 3);
        again.flush();
        assert_eq!(commands(&again), ["ls", "git status", "cd /"]);
        let entry = &again.entries.read().unwrap()[0];
        assert_eq!(entry.cwd.as_deref(), dir.to_str());
        assert!(entry.time > 0);
    }

    #[test]
    fn candidates_favor_the_directory_then_the_newest() {
        let dir = temp_dir("rank");
        let history = History::with_capacity(dir.join("history.jsonl"), 100);
        let (here, there) = (PathBuf::from("/here"), PathBuf::from("/there"));
        history.record("git checkout old", Some(here.clone()));
        history.record("git checkout main", Some(there.clone()));
        history.record("git commit", Some(there));
        history.record("git checkout", None);
        history.flush();
        let found = |prefix: &str, cwd: Option<&str>| -> Vec<String> {
            history
                .candidates(prefix, cwd, 3)
                .into_iter()
                .map(|entry| entry.cmd)
                .collect()
        };
        assert_eq!(
            found("git ch", Some("/here")),
            ["git checkout old", "git checkout", "git checkout main"]
        );
        assert_eq!(
            found("git c", Some("/there")),
            ["git commit", "git checkout main", "git checkout"]
        );
        assert_eq!(found("git c", None)[0], "git checkout");
        // Only longer commands: nothing to suggest for one typed in full.
        assert_eq!(found("git commit", None), Vec::<String>::new());
    }

    #[test]
    fn arguments_naming_existing_paths_are_noted() {
        let dir = temp_dir("paths");
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        let history = History::with_capacity(dir.join("history.jsonl"), 100);
        history.record(
            "vim -O notes.txt 'src' missing $HOME *.txt | wc -l > notes.txt",
            Some(dir.clone()),
        );
        history.record("cat notes.txt", None);
        history.flush();
        let entries = history.entries.read().unwrap();
        assert_eq!(entries[0].paths, ["notes.txt", "src", "notes.txt"]);
        assert_eq!(
            entries[1].paths,
            Vec::<String>::new(),
            "no directory to look in"
        );
    }
}
