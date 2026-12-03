//! Command history (SCL-40 – SCL-47): each command run from the smart command line, with where
//! and when it ran. It is shared live by every tab and window, since they all run in this one
//! process. Autosuggestions draw on it (SCL-10, SCL-13), ↑ and ↓ step through the commands that
//! hold the typed text (SCL-41), and ⌃R searches it (SCL-42).
//!
//! The history is kept in memory and saved to a file only the user can read (SEC-02), replaced
//! whole and atomically, so a crash or a second tab never leaves it corrupt or cut short
//! (REL-03). One thread loads it, takes changes in order and saves them, so neither startup nor
//! running a command waits on the disk. After each save it says so, for lists showing the history.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::command_line::completion::matching::{Matcher, Tier};
use crate::platform;
use crate::shell::words::{words, Role};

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
    /// When it last ran, in seconds since 1970; 0 when unknown, as for some imported commands.
    #[serde(default)]
    pub time: u64,
    /// Its arguments that named existing files or directories when it ran, as typed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Its place in the history, higher for newer commands. A number is never given twice while
    /// the app runs, so it keeps a place in the history while other tabs add to it.
    #[serde(skip)]
    pub seq: u64,
}

/// A step back through the history (SCL-41): a command, and its place for the next step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub cmd: String,
    pub seq: u64,
}

/// A command `History::search` found, with the byte ranges of it that matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub entry: Entry,
    pub ranges: Vec<Range<usize>>,
}

/// Told after each change to the history is saved.
pub type OnChange = Box<dyn Fn() + Send>;

/// What the history thread is asked to do.
enum Job {
    Record {
        cmd: String,
        cwd: Option<PathBuf>,
        time: u64,
    },
    Delete(String),
    Clear,
    Import(Vec<(String, u64)>),
    Resize(usize),
    /// Answers once everything asked before is saved.
    #[cfg(test)]
    Flush(Sender<()>),
}

/// The history's entries, oldest first, and the last number given to one.
#[derive(Default)]
struct Entries {
    list: Vec<Entry>,
    last: u64,
}

impl Entries {
    /// Adds `entry` as the newest.
    fn push(&mut self, mut entry: Entry) {
        self.last += 1;
        entry.seq = self.last;
        self.list.push(entry);
    }
}

/// The command history. Clones share it.
#[derive(Clone)]
pub struct History {
    entries: Arc<RwLock<Entries>>,
    jobs: Sender<Job>,
}

impl History {
    /// Opens the history saved at `path`, keeping at most `capacity` commands (SCL-47). It loads
    /// in the background and is empty until then. `on_change` hears of every change once it is
    /// saved, loading included.
    pub fn open(path: PathBuf, capacity: usize, on_change: OnChange) -> Self {
        let (jobs, rx) = mpsc::channel();
        let entries = Arc::new(RwLock::new(Entries::default()));
        let shared = entries.clone();
        let started = std::thread::Builder::new()
            .name("history".into())
            .spawn(move || keep(&path, &shared, &rx, capacity, &on_change));
        if let Err(err) = started {
            eprintln!("The history couldn’t start: {err}");
        }
        Self { entries, jobs }
    }

    /// Adds `cmd`, run in `cwd`, as the newest command. Blank commands and those starting with a
    /// space are never stored (SCL-45). A command already in the history moves to the end, so
    /// it is stored once with its latest use (SCL-43).
    pub fn record(&self, cmd: &str, cwd: Option<PathBuf>) {
        if !kept(cmd) {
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

    /// Removes `cmd` from the history (SCL-44).
    pub fn delete(&self, cmd: &str) {
        let _ = self.jobs.send(Job::Delete(cmd.to_owned()));
    }

    /// Removes every command (SCL-44).
    pub fn clear(&self) {
        let _ = self.jobs.send(Job::Clear);
    }

    /// Adds commands from a shell's own history, oldest first, each with when it ran, or 0 when
    /// that isn't known (SCL-46). They take their places among the others by time, a command
    /// already there is kept once with its latest use, and the newest are kept up to the
    /// capacity. Those that `record` would turn away are left out, as are those holding control
    /// characters other than tab and newline.
    pub fn import(&self, commands: Vec<(String, u64)>) {
        let _ = self.jobs.send(Job::Import(commands));
    }

    /// Keeps at most `capacity` commands from now on, dropping the oldest beyond it (SCL-47).
    pub fn resize(&self, capacity: usize) {
        let _ = self.jobs.send(Job::Resize(capacity));
    }

    /// Up to `limit` commands that start with `prefix` and go on past it, most likely first:
    /// those run in `cwd` before the others, then the newest first (SCL-10).
    pub fn candidates(&self, prefix: &str, cwd: Option<&str>, limit: usize) -> Vec<Entry> {
        let entries = self.entries.read().unwrap();
        let mut here = Vec::new();
        let mut elsewhere = Vec::new();
        let matching = entries
            .list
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

    /// The next command back from ↑ (SCL-41): the newest one older than `before`, or of all when
    /// `None`, that contains `query`. Every command contains an empty query. A command that is
    /// just the query is passed over, since showing it would change nothing.
    pub fn step(&self, query: &str, before: Option<u64>) -> Option<Step> {
        let entries = self.entries.read().unwrap();
        let end = before.map_or(entries.list.len(), |before| {
            entries.list.partition_point(|entry| entry.seq < before)
        });
        entries.list[..end]
            .iter()
            .rev()
            .find(|entry| entry.cmd != query && entry.cmd.contains(query))
            .map(|entry| Step {
                cmd: entry.cmd.clone(),
                seq: entry.seq,
            })
    }

    /// Up to `limit` commands that match `query` as completion candidates do (SCL-34), and how
    /// many match in all, for history search (SCL-42). Those holding the typed text whole come
    /// first, then those holding its characters in order, each newest first. Every command
    /// matches an empty query.
    pub fn search(&self, query: &str, limit: usize) -> (Vec<Found>, usize) {
        let matcher = Matcher::new(query);
        let entries = self.entries.read().unwrap();
        let (mut whole, mut scattered, mut total) = (Vec::new(), Vec::new(), 0);
        for entry in entries.list.iter().rev() {
            let Some(tier) = matcher.tier(&entry.cmd) else {
                continue;
            };
            total += 1;
            let group = if tier == Tier::Fuzzy {
                &mut scattered
            } else {
                &mut whole
            };
            if group.len() < limit {
                group.push(entry);
            }
        }
        let found = whole
            .into_iter()
            .chain(scattered)
            .take(limit)
            .map(|entry| Found {
                ranges: matcher.positions(&entry.cmd),
                entry: entry.clone(),
            })
            .collect();
        (found, total)
    }

    /// Waits until everything asked so far is saved.
    #[cfg(test)]
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        self.jobs.send(Job::Flush(tx)).unwrap();
        rx.recv().unwrap();
    }
}

/// Whether `cmd` may be stored: not blank, and not starting with a space (SCL-45).
fn kept(cmd: &str) -> bool {
    !cmd.trim().is_empty() && !cmd.starts_with(' ')
}

/// Where `path`, an argument as typed, leads from `cwd`.
pub fn resolve(path: &str, cwd: &Path, home: &Path) -> PathBuf {
    cwd.join(platform::paths::expand_tilde(path, home))
}

/// The history thread: loads the file, then makes changes as they come and saves them, several
/// at once when they come together, until the history is dropped.
fn keep(
    path: &Path,
    entries: &RwLock<Entries>,
    jobs: &Receiver<Job>,
    mut capacity: usize,
    on_change: &OnChange,
) {
    let loaded = load(path, capacity);
    if !loaded.is_empty() {
        let mut entries = entries.write().unwrap();
        for entry in loaded {
            entries.push(entry);
        }
        drop(entries);
        on_change();
    }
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
                        seq: 0,
                    };
                    insert(&mut entries.write().unwrap(), entry, capacity);
                    changed = true;
                }
                Job::Delete(cmd) => {
                    let list = &mut entries.write().unwrap().list;
                    let before = list.len();
                    list.retain(|entry| entry.cmd != cmd);
                    changed |= list.len() != before;
                }
                Job::Clear => {
                    let list = &mut entries.write().unwrap().list;
                    changed |= !list.is_empty();
                    list.clear();
                }
                Job::Import(commands) => {
                    import(&mut entries.write().unwrap(), commands, capacity);
                    changed = true;
                }
                Job::Resize(size) => {
                    capacity = size;
                    changed |= trim(&mut entries.write().unwrap().list, capacity);
                }
                #[cfg(test)]
                Job::Flush(done) => flushes.push(done),
            }
        }
        if changed {
            if let Err(err) = save(path, &entries.read().unwrap().list) {
                eprintln!("The history couldn’t be saved: {err}");
            }
            on_change();
        }
        #[cfg(test)]
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Adds `entry` as the newest, dropping an older copy of its command and the oldest entries
/// beyond `capacity`.
fn insert(entries: &mut Entries, entry: Entry, capacity: usize) {
    if let Some(older) = entries.list.iter().rposition(|old| old.cmd == entry.cmd) {
        entries.list.remove(older);
    }
    entries.push(entry);
    trim(&mut entries.list, capacity);
}

/// Drops the oldest entries beyond `capacity`; says whether there were any.
fn trim(list: &mut Vec<Entry>, capacity: usize) -> bool {
    let over = list.len().saturating_sub(capacity);
    list.drain(..over);
    over > 0
}

/// Merges `commands` from a shell's history into the entries (see `History::import`). Every
/// entry is numbered anew, newer ones higher.
fn import(entries: &mut Entries, commands: Vec<(String, u64)>, capacity: usize) {
    let imported = commands
        .into_iter()
        .filter(|(cmd, _)| kept(cmd))
        .filter(|(cmd, _)| {
            !cmd.chars()
                .any(|c| c.is_control() && c != '\t' && c != '\n')
        })
        .map(|(cmd, time)| Entry {
            cmd,
            cwd: None,
            time,
            paths: Vec::new(),
            seq: 0,
        });
    let mut all: Vec<Entry> = imported.chain(entries.list.drain(..)).collect();
    // A stable sort: imported commands stay in their order, and before ours run the same second.
    all.sort_by_key(|entry| entry.time);
    for entry in newest_once(all, capacity) {
        entries.push(entry);
    }
}

/// The newest `capacity` of `entries`, oldest first, each command once with its latest use.
fn newest_once(entries: Vec<Entry>, capacity: usize) -> Vec<Entry> {
    let mut seen = HashSet::new();
    let mut kept: Vec<Entry> = entries
        .into_iter()
        .rev()
        .filter(|entry| seen.insert(entry.cmd.clone()))
        .take(capacity)
        .collect();
    kept.reverse();
    kept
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
    let entries = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Entry>(line).ok())
        .collect();
    newest_once(entries, capacity)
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-history-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open(file: PathBuf, capacity: usize) -> History {
        History::open(file, capacity, Box::new(|| ()))
    }

    fn commands(history: &History) -> Vec<String> {
        let entries = history.entries.read().unwrap();
        entries.list.iter().map(|entry| entry.cmd.clone()).collect()
    }

    #[test]
    fn commands_are_stored_once_with_their_latest_use() {
        let dir = temp_dir("record");
        let file = dir.join("history.jsonl");
        let history = open(file.clone(), 3);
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
        let again = open(file, 3);
        again.flush();
        assert_eq!(commands(&again), ["ls", "git status", "cd /"]);
        let entries = again.entries.read().unwrap();
        assert_eq!(entries.list[0].cwd.as_deref(), dir.to_str());
        assert!(entries.list[0].time > 0);
        let seqs: Vec<u64> = entries.list.iter().map(|entry| entry.seq).collect();
        assert_eq!(seqs, [1, 2, 3], "numbered as loaded");
    }

    #[test]
    fn candidates_favor_the_directory_then_the_newest() {
        let dir = temp_dir("rank");
        let history = open(dir.join("history.jsonl"), 100);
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
        let history = open(dir.join("history.jsonl"), 100);
        history.record(
            "vim -O notes.txt 'src' missing $HOME *.txt | wc -l > notes.txt",
            Some(dir.clone()),
        );
        history.record("cat notes.txt", None);
        history.flush();
        let entries = history.entries.read().unwrap();
        assert_eq!(entries.list[0].paths, ["notes.txt", "src", "notes.txt"]);
        assert_eq!(
            entries.list[1].paths,
            Vec::<String>::new(),
            "no directory to look in"
        );
    }

    #[test]
    fn up_steps_back_through_commands_holding_the_typed_text() {
        let dir = temp_dir("step");
        let history = open(dir.join("history.jsonl"), 100);
        for cmd in ["git checkout main", "make", "main", "vim main.rs", "ls"] {
            history.record(cmd, None);
        }
        history.flush();
        let walk = |query: &str| -> Vec<String> {
            let mut found = Vec::new();
            let mut before = None;
            while let Some(step) = history.step(query, before) {
                before = Some(step.seq);
                found.push(step.cmd);
            }
            found
        };
        // AT-08: `main`, then ↑, gives `git checkout main`, past a newer one and the query itself.
        assert_eq!(walk("main"), ["vim main.rs", "git checkout main"]);
        // Everything for an empty line, newest first (SCL-41); case counts.
        assert_eq!(
            walk(""),
            ["ls", "vim main.rs", "main", "make", "git checkout main"]
        );
        assert_eq!(walk("MAIN"), Vec::<String>::new());

        // A place stays put while other tabs add commands, or run an older one again.
        let first = history.step("main", None).unwrap();
        history.record("echo main", None);
        history.record("git checkout main", None);
        history.flush();
        let next = history.step("main", Some(first.seq));
        assert_eq!(next.map(|step| step.cmd), None, "moved past the place");
        assert_eq!(history.step("main", None).unwrap().cmd, "git checkout main");
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn search_puts_whole_matches_first_then_scattered_ones_each_newest_first() {
        let dir = temp_dir("search");
        let history = open(dir.join("history.jsonl"), 100);
        for cmd in [
            "git commit -m 'fix'",
            "cargo test",
            "go test",
            "git checkout main",
            "ls",
        ] {
            history.record(cmd, Some(PathBuf::from("/src")));
        }
        history.flush();
        type Matches = Vec<(String, Vec<Range<usize>>)>;
        let search = |query: &str, limit: usize| -> (Matches, usize) {
            let (found, total) = history.search(query, limit);
            let found = found
                .into_iter()
                .map(|found| (found.entry.cmd, found.ranges))
                .collect();
            (found, total)
        };
        let (found, total) = search("gco", 10);
        assert_eq!(total, 2);
        assert_eq!(
            found,
            [
                ("git checkout main".to_owned(), vec![0..1, 4..5, 9..10]),
                ("git commit -m 'fix'".to_owned(), vec![0..1, 4..6]),
            ]
        );
        let (found, total) = search("test", 10);
        assert_eq!(total, 2);
        assert_eq!(found[0], ("go test".to_owned(), vec![3..7]));
        // Whole before scattered, however old.
        let (found, _) = search("co", 10);
        let cmds: Vec<&str> = found.iter().map(|(cmd, _)| cmd.as_str()).collect();
        assert_eq!(
            cmds,
            ["git commit -m 'fix'", "git checkout main", "cargo test"]
        );
        // Smartcase, as completion (SCL-34).
        assert_eq!(search("LS", 10).1, 0);
        assert_eq!(search("Ls", 10).1, 0);
        assert_eq!(search("ls", 10).1, 1);
        // Everything for nothing typed, newest first; `total` counts beyond the limit.
        let (found, total) = search("", 2);
        assert_eq!(total, 5);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, "ls");
        assert!(found[0].1.is_empty());
        let (found, _) = history.search("ls", 1);
        assert_eq!(found[0].entry.cwd.as_deref(), Some("/src"));
        assert!(found[0].entry.time > 0);
    }

    #[test]
    fn entries_can_be_deleted_cleared_and_the_size_changed() {
        let dir = temp_dir("change");
        let file = dir.join("history.jsonl");
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = changes.clone();
        let history = History::open(
            file.clone(),
            100,
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        );
        for cmd in ["one", "two", "three", "four"] {
            history.record(cmd, None);
        }
        history.flush();
        let heard = changes.load(Ordering::SeqCst);
        assert!(heard >= 1);

        history.delete("two");
        history.delete("not there");
        history.flush();
        assert_eq!(commands(&history), ["one", "three", "four"]);
        assert_eq!(
            open(file.clone(), 100).tap_flush(),
            ["one", "three", "four"]
        );
        assert!(changes.load(Ordering::SeqCst) > heard, "told of the change");

        history.resize(2);
        history.flush();
        assert_eq!(commands(&history), ["three", "four"]);
        history.record("five", None);
        history.flush();
        assert_eq!(commands(&history), ["four", "five"], "the new size holds");

        history.clear();
        history.flush();
        assert!(commands(&history).is_empty());
        assert!(open(file, 100).tap_flush().is_empty(), "saved empty");
    }

    #[test]
    fn imported_commands_take_their_places_by_time() {
        let dir = temp_dir("import");
        let history = open(dir.join("history.jsonl"), 5);
        history.record("ours", None);
        history.record("shared", None);
        history.flush();
        let now = history.entries.read().unwrap().list[0].time;
        history.import(vec![
            ("untimed".into(), 0),
            ("old".into(), 100),
            ("shared".into(), 200),
            (" private".into(), 300),
            ("bad\u{7}".into(), 300),
            ("newer".into(), now + 10),
            ("".into(), 400),
        ]);
        history.flush();
        // Oldest first; `shared` keeps its latest use, ours; the oldest go past the capacity.
        assert_eq!(
            commands(&history),
            ["untimed", "old", "ours", "shared", "newer"]
        );
        let entries = history.entries.read().unwrap();
        let seqs: Vec<u64> = entries.list.iter().map(|entry| entry.seq).collect();
        assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "{seqs:?}");
        assert!(seqs[0] > 2, "numbered anew: {seqs:?}");
    }

    impl History {
        /// The commands once everything asked is done.
        fn tap_flush(&self) -> Vec<String> {
            self.flush();
            commands(self)
        }
    }
}
