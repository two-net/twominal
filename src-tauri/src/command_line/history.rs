//! Command history (SCL-40 – SCL-47): each command run from the smart command line, with where
//! and when it ran. It is shared live by every tab and window, since they all run in this one
//! process. Autosuggestions draw on it (SCL-10, SCL-13), ↑ and ↓ step through the commands that
//! hold the typed text, those of the tab's own session first (SCL-41), and ⌃R searches it
//! (SCL-42).
//!
//! The history is kept in memory and saved to a file only the user can read (SEC-02), replaced
//! whole and atomically, so a crash or a second tab never leaves it corrupt or cut short
//! (REL-03). One thread loads it, takes changes in order and saves them, so neither startup nor
//! running a command waits on the disk. After each save it says so, for lists showing the history.
//!
//! Another Twominal may share the file, such as a build being developed beside the installed app.
//! Saves take turns under a lock on a file beside it, and each first takes in what the other
//! saved since: the thread keeps its changes until they are saved, and makes them again over the
//! file as the other left it. A line that can't be read costs only itself, and a file that can't
//! be read at all is never written over.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::command_line::matching::{Matcher, Tier};
use crate::platform::paths::resolve;
use crate::platform;
use crate::platform::fs::Stamp;
use crate::session::shell::words::{words, Role};

/// How many arguments of a command are checked for naming paths as it is recorded.
const MAX_PATHS: usize = 8;
/// How long checking them may take before the command is kept without them (SCL-09).
const PATHS_TIMEOUT: Duration = Duration::from_millis(200);
/// How long a save waits for another Twominal to finish its own.
const LOCK_TIMEOUT: Duration = Duration::from_secs(1);
/// How soon a save that couldn't be made is tried again.
const SAVE_RETRY: Duration = Duration::from_secs(5);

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
    /// The sessions of this launch that ran it, each with the number its latest use there was
    /// given: ↑ goes through a session's own commands in the order it ran them, whatever the
    /// other tabs ran since (SCL-41).
    #[serde(skip)]
    pub uses: BTreeMap<u64, u64>,
}

/// A place in a session's walk back through the history (SCL-41): among the commands it ran
/// itself, which come first, or among the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    own: bool,
    seq: u64,
}

/// A step back through the history (SCL-41): a command, and its place for the next step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub cmd: String,
    pub place: Place,
}

/// A command `History::search` found, with the byte ranges of it that matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub entry: Entry,
    pub ranges: Vec<Range<usize>>,
}

/// Told after each change to the history is saved.
pub type OnChange = Box<dyn Fn() + Send>;

/// What the history thread is asked to do. Deleting and clearing say when they were asked, so
/// that made again over another process's save, they spare what it ran since.
enum Job {
    Record {
        session: u64,
        cmd: String,
        cwd: Option<PathBuf>,
        time: u64,
    },
    Delete {
        cmd: String,
        at: u64,
    },
    Clear {
        at: u64,
    },
    Import(Vec<(String, u64)>),
    Resize(usize),
    /// Answers once everything asked before is saved, or couldn't be.
    Flush(Sender<()>),
}

/// A change to the history as the thread made it, kept until it is saved, so that it can be made
/// again over what another process saved meanwhile.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    /// A command `session` ran, with the paths it named as they were then.
    Add { entry: Entry, session: u64 },
    /// Every use of `cmd` up to `at`.
    Delete { cmd: String, at: u64 },
    /// Every command up to `at`.
    Clear { at: u64 },
    /// Commands from a shell's own history.
    Import(Vec<Entry>),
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

    /// Puts `list` in place of the entries, numbered anew, higher than before, so a place kept
    /// from before goes nowhere wrong. Commands still there keep the sessions that ran them.
    fn replace(&mut self, list: Vec<Entry>) {
        let mut uses: HashMap<String, BTreeMap<u64, u64>> = self
            .list
            .drain(..)
            .filter(|entry| !entry.uses.is_empty())
            .map(|entry| (entry.cmd, entry.uses))
            .collect();
        for mut entry in list {
            entry.uses = uses.remove(&entry.cmd).unwrap_or_default();
            self.push(entry);
        }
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

    /// Adds `cmd`, which `session` ran in `cwd`, as the newest command. Blank commands and those
    /// starting with a space are never stored (SCL-45). A command already in the history moves
    /// to the end, so it is stored once with its latest use (SCL-43).
    pub fn record(&self, session: u64, cmd: &str, cwd: Option<PathBuf>) {
        if !kept(cmd) {
            return;
        }
        let _ = self.jobs.send(Job::Record {
            session,
            cmd: cmd.to_owned(),
            cwd,
            time: now(),
        });
    }

    /// Removes `cmd` from the history (SCL-44).
    pub fn delete(&self, cmd: &str) {
        let _ = self.jobs.send(Job::Delete {
            cmd: cmd.to_owned(),
            at: now(),
        });
    }

    /// Removes every command (SCL-44).
    pub fn clear(&self) {
        let _ = self.jobs.send(Job::Clear { at: now() });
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
        let entries = read(&self.entries);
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

    /// The next command back from ↑ in `session` (SCL-41): the one after `before`, or the first
    /// when `None`, that contains `query`. The commands the session ran itself come first, then
    /// the others, each newest first, so what other tabs run never comes between a tab and its
    /// own last command. Every command contains an empty query. A command that is just the query
    /// is passed over, since showing it would change nothing.
    pub fn step(&self, session: u64, query: &str, before: Option<Place>) -> Option<Step> {
        let entries = read(&self.entries);
        let matches = |entry: &Entry| entry.cmd != query && entry.cmd.contains(query);
        let found = |entry: &Entry, own, seq| Step {
            cmd: entry.cmd.clone(),
            place: Place { own, seq },
        };
        if before.is_none_or(|place| place.own) {
            let own = entries
                .list
                .iter()
                .filter_map(|entry| Some((entry, *entry.uses.get(&session)?)))
                .filter(|(_, seq)| before.is_none_or(|place| *seq < place.seq))
                .filter(|(entry, _)| matches(entry))
                .max_by_key(|(_, seq)| *seq);
            if let Some((entry, seq)) = own {
                return Some(found(entry, true, seq));
            }
        }
        let end = match before {
            Some(Place { own: false, seq }) => {
                entries.list.partition_point(|entry| entry.seq < seq)
            }
            _ => entries.list.len(),
        };
        entries.list[..end]
            .iter()
            .rev()
            .find(|entry| !entry.uses.contains_key(&session) && matches(entry))
            .map(|entry| found(entry, false, entry.seq))
    }

    /// Up to `limit` commands that match `query` as completion candidates do (SCL-34), and how
    /// many match in all, for history search (SCL-42). Those holding the typed text whole come
    /// first, then those holding its characters in order, each newest first. Every command
    /// matches an empty query.
    pub fn search(&self, query: &str, limit: usize) -> (Vec<Found>, usize) {
        let matcher = Matcher::new(query);
        let entries = read(&self.entries);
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

    /// Waits up to `timeout` until everything asked so far is saved, or couldn't be, as before
    /// quitting (REL-03). Whether that happened in time.
    pub fn flush(&self, timeout: Duration) -> bool {
        let (tx, rx) = mpsc::channel();
        self.jobs.send(Job::Flush(tx)).is_ok() && rx.recv_timeout(timeout).is_ok()
    }
}

/// Whether `cmd` may be stored: not blank, and not starting with a space (SCL-45).
fn kept(cmd: &str) -> bool {
    !cmd.trim().is_empty() && !cmd.starts_with(' ')
}

/// Seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The entries, read. A thread that panicked while changing them left them whole, if not as
/// meant: they stay in use (REL-02).
fn read(entries: &RwLock<Entries>) -> RwLockReadGuard<'_, Entries> {
    entries.read().unwrap_or_else(PoisonError::into_inner)
}

/// The entries, to change.
fn write(entries: &RwLock<Entries>) -> RwLockWriteGuard<'_, Entries> {
    entries.write().unwrap_or_else(PoisonError::into_inner)
}

/// The history thread: loads the file, then makes changes as they come and saves them, several
/// at once when they come together, until the history is dropped. A save that can't be made is
/// tried again with the next change, or after a while.
fn keep(
    path: &Path,
    entries: &RwLock<Entries>,
    jobs: &Receiver<Job>,
    mut capacity: usize,
    on_change: &OnChange,
) {
    let mut store = Store::new(path);
    let loaded = store.load(capacity);
    if !loaded.is_empty() {
        let mut entries = write(entries);
        for entry in loaded {
            entries.push(entry);
        }
        drop(entries);
        on_change();
    }
    let home = platform::home_dir();
    // Something is still to save since a save failed, and when to try again.
    let mut retry: Option<Instant> = None;
    loop {
        let first = match retry {
            None => match jobs.recv() {
                Ok(job) => Some(job),
                Err(_) => break,
            },
            Some(at) => match jobs.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
        };
        let mut made = false;
        let mut flushes = Vec::new();
        for job in first.into_iter().chain(jobs.try_iter()) {
            if let Job::Flush(done) = job {
                flushes.push(done);
                continue;
            }
            // A bug costs the change that met it, not the history: the panic was reported,
            // and the thread goes on (REL-02).
            let changed = panic::catch_unwind(AssertUnwindSafe(|| {
                apply(job, &mut store, entries, &mut capacity, &home)
            }));
            made |= changed.unwrap_or(false);
        }
        if made || retry.is_some() {
            let saved = panic::catch_unwind(AssertUnwindSafe(|| store.save(entries, capacity)))
                .unwrap_or_else(|_| Err(io::Error::other("a bug stopped the save")));
            let merged = match saved {
                Ok(merged) => {
                    retry = None;
                    merged
                }
                Err(err) => {
                    eprintln!("The history couldn’t be saved yet: {err}");
                    retry = Some(Instant::now() + SAVE_RETRY);
                    false
                }
            };
            if made || merged {
                on_change();
            }
        }
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Makes the change `job` asks for. Whether the history changed.
fn apply(
    job: Job,
    store: &mut Store,
    entries: &RwLock<Entries>,
    capacity: &mut usize,
    home: &Path,
) -> bool {
    let change = match job {
        Job::Record {
            session,
            cmd,
            cwd,
            time,
        } => {
            let paths = cwd
                .clone()
                .map(|cwd| existing_paths(&cmd, cwd, home.to_owned()))
                .unwrap_or_default();
            let entry = Entry {
                cmd,
                cwd: cwd.and_then(|cwd| cwd.to_str().map(str::to_owned)),
                time,
                paths,
                seq: 0,
                uses: BTreeMap::new(),
            };
            Change::Add { entry, session }
        }
        Job::Delete { cmd, at } => Change::Delete { cmd, at },
        Job::Clear { at } => Change::Clear { at },
        Job::Import(commands) => Change::Import(imported(commands)),
        Job::Resize(size) => {
            *capacity = size;
            return trim(&mut write(entries).list, size);
        }
        Job::Flush(_) => return false,
    };
    let changed = make(&mut write(entries), &change, *capacity);
    if changed {
        store.unsaved.push(change);
    }
    changed
}

/// Makes `change` to `entries`, all of which the user has seen: deleting and clearing take
/// every one, whatever its time. Whether they changed.
fn make(entries: &mut Entries, change: &Change, capacity: usize) -> bool {
    let before = entries.list.len();
    match change {
        Change::Add { entry, session } => {
            insert(entries, entry.clone(), *session, capacity);
            return true;
        }
        Change::Delete { cmd, .. } => entries.list.retain(|entry| entry.cmd != *cmd),
        Change::Clear { .. } => entries.list.clear(),
        Change::Import(imported) => {
            import(entries, imported.clone(), capacity);
            return true;
        }
    }
    entries.list.len() != before
}

/// `saved`, as another process left the file, with `changes` made again over it, oldest first,
/// then each command once with its latest use, up to `capacity`.
fn replay(saved: Vec<Entry>, changes: &[Change], capacity: usize) -> Vec<Entry> {
    let mut list = saved;
    for change in changes {
        match change {
            Change::Add { entry, .. } => list.push(entry.clone()),
            Change::Delete { cmd, at } => {
                list.retain(|entry| entry.cmd != *cmd || entry.time > *at)
            }
            Change::Clear { at } => list.retain(|entry| entry.time > *at),
            Change::Import(imported) => list.extend(imported.iter().cloned()),
        }
    }
    // A stable sort: commands run in the same second keep their order.
    list.sort_by_key(|entry| entry.time);
    newest_once(list, capacity)
}

/// The history file, and what this process has yet to save to it.
struct Store {
    path: PathBuf,
    /// Saves take turns under a lock on this file, among processes.
    lock: PathBuf,
    /// The file as this process last read or wrote it; `None` when there was none.
    stamp: Option<Stamp>,
    /// The file is there but couldn't be read: it is never written over (REL-03).
    unreadable: bool,
    /// Changes since the last save, oldest first.
    unsaved: Vec<Change>,
}

impl Store {
    fn new(path: &Path) -> Self {
        let mut lock = path.as_os_str().to_owned();
        lock.push(".lock");
        Self {
            path: path.to_owned(),
            lock: PathBuf::from(lock),
            stamp: None,
            unreadable: false,
            unsaved: Vec::new(),
        }
    }

    /// The history saved in the file, oldest first. A missing file is an empty history; a
    /// file that can't be read is one too, which is left alone.
    fn load(&mut self, capacity: usize) -> Vec<Entry> {
        // However the file came to be, it is the user's alone (SEC-02).
        platform::fs::keep_private(&self.path);
        platform::fs::keep_private(&self.lock);
        match platform::fs::read_stamped(&self.path) {
            Ok((bytes, stamp)) => {
                self.stamp = Some(stamp);
                parse(&bytes, capacity)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(err) => {
                eprintln!("The history couldn’t be read, and is left as it is: {err}");
                self.unreadable = true;
                Vec::new()
            }
        }
    }

    /// Saves `entries`, first taking in what another process saved since this one last read or
    /// wrote the file: its version, with this one's unsaved changes made over it. Nothing is
    /// written while another save holds the lock, or over a file that can't be read. Whether
    /// another's save was taken in.
    fn save(&mut self, entries: &RwLock<Entries>, capacity: usize) -> io::Result<bool> {
        let _lock = match platform::fs::lock_file(&self.lock, LOCK_TIMEOUT) {
            Ok(lock) => lock,
            Err(err) if err.kind() == io::ErrorKind::TimedOut => return Err(err),
            // Without a lock to take, saves go on as they would alone.
            Err(_) => None,
        };
        let now = platform::fs::stamp(&self.path)?;
        let merge = self.unreadable || now != self.stamp;
        if merge {
            let saved = match now {
                Some(_) => {
                    let (bytes, stamp) = platform::fs::read_stamped(&self.path)?;
                    self.stamp = Some(stamp);
                    parse(&bytes, capacity)
                }
                None => Vec::new(),
            };
            self.unreadable = false;
            let merged = replay(saved, &self.unsaved, capacity);
            write(entries).replace(merged);
        }
        let text = to_jsonl(&read(entries).list)?;
        platform::fs::write_private_atomic(&self.path, text.as_bytes())?;
        self.stamp = platform::fs::stamp(&self.path)?;
        self.unsaved.clear();
        Ok(merge)
    }
}

/// Adds `entry`, which `session` ran, as the newest, dropping an older copy of its command, whose
/// sessions it keeps, and the oldest entries beyond `capacity`.
fn insert(entries: &mut Entries, mut entry: Entry, session: u64, capacity: usize) {
    if let Some(older) = entries.list.iter().rposition(|old| old.cmd == entry.cmd) {
        entry.uses = entries.list.remove(older).uses;
    }
    entry.uses.insert(session, entries.last + 1);
    entries.push(entry);
    trim(&mut entries.list, capacity);
}

/// Drops the oldest entries beyond `capacity`; says whether there were any.
fn trim(list: &mut Vec<Entry>, capacity: usize) -> bool {
    let over = list.len().saturating_sub(capacity);
    list.drain(..over);
    over > 0
}

/// The entries `commands` from a shell's history make (see `History::import`).
fn imported(commands: Vec<(String, u64)>) -> Vec<Entry> {
    commands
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
            uses: BTreeMap::new(),
        })
        .collect()
}

/// Merges `imported` into the entries. Every entry is numbered anew, newer ones higher.
fn import(entries: &mut Entries, imported: Vec<Entry>, capacity: usize) {
    let ours = entries.list.iter().cloned();
    let mut all: Vec<Entry> = imported.into_iter().chain(ours).collect();
    // A stable sort: imported commands stay in their order, and before ours run the same second.
    all.sort_by_key(|entry| entry.time);
    entries.replace(newest_once(all, capacity));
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
            .filter(|path| platform::fs::exists(&resolve(path, &cwd, &home)))
            .collect()
    })
    .unwrap_or_default()
}

/// The history in `bytes`, one JSON entry per line, oldest first. A line that can't be read,
/// cut short or not UTF-8, costs only itself.
fn parse(bytes: &[u8], capacity: usize) -> Vec<Entry> {
    let entries = bytes
        .split(|&byte| byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .filter_map(|line| serde_json::from_str::<Entry>(line).ok())
        .filter(|entry| kept(&entry.cmd))
        .collect();
    newest_once(entries, capacity)
}

/// `entries` as the file holds them.
fn to_jsonl(entries: &[Entry]) -> io::Result<String> {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&serde_json::to_string(entry).map_err(io::Error::other)?);
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Long enough for anything a test asks of the history thread.
    const WAIT: Duration = Duration::from_secs(10);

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

    #[cfg(unix)]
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
            history.record(1, cmd, Some(dir.clone()));
        }
        assert!(history.flush(WAIT));
        // A space in front keeps a command out (SCL-45); a repeat moves to the end (SCL-43);
        // the oldest go past the capacity.
        assert_eq!(commands(&history), ["ls", "git status", "cd /"]);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "SEC-02");
        // A history file others could read, from before or by hand, is private once loaded.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        let reopened = open(file.clone(), 3);
        assert!(reopened.flush(WAIT));
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "SEC-02");

        // Saved, it comes back the same, without lines that cannot be read.
        let mut text = fs::read_to_string(&file).unwrap();
        text.insert_str(0, "{not json\n{\"cmd\":\"ls\"}\n");
        fs::write(&file, text).unwrap();
        let again = open(file, 3);
        assert!(again.flush(WAIT));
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
        history.record(1, "git checkout old", Some(here.clone()));
        history.record(1, "git checkout main", Some(there.clone()));
        history.record(1, "git commit", Some(there));
        history.record(1, "git checkout", None);
        assert!(history.flush(WAIT));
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
            1,
            "vim -O notes.txt 'src' missing $HOME *.txt | wc -l > notes.txt",
            Some(dir.clone()),
        );
        history.record(1, "cat notes.txt", None);
        assert!(history.flush(WAIT));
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
            history.record(1, cmd, None);
        }
        assert!(history.flush(WAIT));
        let walk = |query: &str| -> Vec<String> {
            let mut found = Vec::new();
            let mut before = None;
            while let Some(step) = history.step(1, query, before) {
                before = Some(step.place);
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
        let first = history.step(1, "main", None).unwrap();
        history.record(2, "echo main", None);
        history.record(2, "git checkout main", None);
        assert!(history.flush(WAIT));
        let next = history.step(1, "main", Some(first.place)).unwrap();
        assert_eq!(next.cmd, "git checkout main");
        // In a tab that ran none of them, one run again since has moved past the place.
        let first = history.step(3, "main", None).unwrap();
        assert_eq!(first.cmd, "git checkout main");
        let next = history.step(3, "main", Some(first.place)).unwrap();
        assert_eq!(next.cmd, "echo main");
        history.record(2, "vim main.rs", None);
        assert!(history.flush(WAIT));
        let next = history.step(3, "main", Some(next.place));
        assert_eq!(next.map(|step| step.cmd), None, "moved past the place");
    }

    /// Every command ↑ shows in `session` on an empty line, in order.
    fn ups(history: &History, session: u64) -> Vec<String> {
        let first = history.step(session, "", None);
        std::iter::successors(first, |step| history.step(session, "", Some(step.place)))
            .map(|step| step.cmd)
            .collect()
    }

    #[test]
    fn up_goes_through_the_tabs_own_commands_before_the_others() {
        let dir = temp_dir("own");
        let file = dir.join("history.jsonl");
        open(file.clone(), 100).tap_record(9, &["before"]);
        let history = open(file.clone(), 100);
        history.tap_record(1, &["a"]);
        history.tap_record(2, &["b"]);
        assert_eq!(ups(&history, 1), ["a", "b", "before"]);
        assert_eq!(ups(&history, 2), ["b", "a", "before"]);
        assert_eq!(
            ups(&history, 3),
            ["b", "a", "before"],
            "a new tab has them all"
        );

        // The page hands a place back as it got it.
        let step = serde_json::to_value(history.step(1, "", None)).unwrap();
        assert_eq!(step["cmd"], "a");
        let place = serde_json::from_value(step["place"].clone()).unwrap();
        assert_eq!(history.step(1, "", place).unwrap().cmd, "b");

        // Each tab keeps its own order when another runs the same command, stored once (SCL-43).
        history.tap_record(1, &["c"]);
        history.tap_record(2, &["a"]);
        assert_eq!(ups(&history, 1), ["c", "a", "b", "before"]);
        assert_eq!(ups(&history, 2), ["a", "b", "c", "before"]);
        assert_eq!(commands(&history), ["before", "b", "c", "a"]);

        // So it does when another Twominal saved meanwhile, and when commands are imported, even
        // a later use of the tab's own.
        open(file.clone(), 100).tap_record(1, &["theirs"]);
        history.tap_record(2, &["d"]);
        assert_eq!(ups(&history, 1), ["c", "a", "d", "theirs", "b", "before"]);
        history.import(vec![("old".into(), 1), ("a".into(), now() + 10)]);
        assert!(history.flush(WAIT));
        assert_eq!(
            ups(&history, 1),
            ["c", "a", "d", "theirs", "b", "before", "old"]
        );
        assert_eq!(
            ups(&history, 2),
            ["d", "a", "b", "theirs", "c", "before", "old"]
        );

        // Deleted or cleared, a command is gone from its own tab too (SCL-44).
        history.delete("c");
        assert!(history.flush(WAIT));
        assert_eq!(ups(&history, 1)[0], "a");
        history.clear();
        assert!(history.flush(WAIT));
        assert_eq!(ups(&history, 1), Vec::<String>::new());

        // Which tab ran what is this launch's alone: the file doesn't tell.
        history.tap_record(1, &["e"]);
        assert!(!fs::read_to_string(&file).unwrap().contains("uses"));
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
            history.record(1, cmd, Some(PathBuf::from("/src")));
        }
        assert!(history.flush(WAIT));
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
            history.record(1, cmd, None);
        }
        assert!(history.flush(WAIT));
        let heard = changes.load(Ordering::SeqCst);
        assert!(heard >= 1);

        history.delete("two");
        history.delete("not there");
        assert!(history.flush(WAIT));
        assert_eq!(commands(&history), ["one", "three", "four"]);
        assert_eq!(
            open(file.clone(), 100).tap_flush(),
            ["one", "three", "four"]
        );
        assert!(changes.load(Ordering::SeqCst) > heard, "told of the change");

        history.resize(2);
        assert!(history.flush(WAIT));
        assert_eq!(commands(&history), ["three", "four"]);
        history.record(1, "five", None);
        assert!(history.flush(WAIT));
        assert_eq!(commands(&history), ["four", "five"], "the new size holds");

        history.clear();
        assert!(history.flush(WAIT));
        assert!(commands(&history).is_empty());
        assert!(open(file, 100).tap_flush().is_empty(), "saved empty");
    }

    #[test]
    fn imported_commands_take_their_places_by_time() {
        let dir = temp_dir("import");
        let history = open(dir.join("history.jsonl"), 5);
        history.record(1, "ours", None);
        history.record(1, "shared", None);
        assert!(history.flush(WAIT));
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
        assert!(history.flush(WAIT));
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
        /// Records `cmds` as `session`'s, and waits until they are saved.
        fn tap_record(&self, session: u64, cmds: &[&str]) {
            for cmd in cmds {
                self.record(session, cmd, None);
            }
            assert!(self.flush(WAIT));
        }

        /// The commands once everything asked is done.
        fn tap_flush(&self) -> Vec<String> {
            assert!(self.flush(WAIT));
            commands(self)
        }
    }

    fn saved(file: &Path) -> Vec<String> {
        parse(&fs::read(file).unwrap(), usize::MAX)
            .into_iter()
            .map(|entry| entry.cmd)
            .collect()
    }

    #[test]
    fn two_processes_sharing_the_file_keep_each_others_commands() {
        // Each `History` stands for another Twominal: its own thread, file handle and lock.
        let dir = temp_dir("shared");
        let file = dir.join("history.jsonl");
        let one = open(file.clone(), 100);
        one.record(1, "make", None);
        assert!(one.flush(WAIT));
        let two = open(file.clone(), 100);
        assert_eq!(two.tap_flush(), ["make"]);

        one.record(1, "git status", None);
        assert!(one.flush(WAIT));
        two.record(1, "cargo test", None);
        assert!(two.flush(WAIT));
        assert_eq!(saved(&file), ["make", "git status", "cargo test"]);
        assert_eq!(commands(&two), ["make", "git status", "cargo test"]);

        one.record(1, "ls", None);
        one.delete("make");
        assert!(one.flush(WAIT));
        assert_eq!(saved(&file), ["git status", "cargo test", "ls"]);
        assert_eq!(commands(&one), ["git status", "cargo test", "ls"]);

        // Both at once, many times over: nothing is lost.
        let record = |history: History, name: &'static str| {
            std::thread::spawn(move || {
                for n in 0..40 {
                    history.record(1, &format!("{name} {n}"), None);
                    if n % 7 == 0 {
                        assert!(history.flush(WAIT));
                    }
                }
                assert!(history.flush(WAIT));
            })
        };
        let (a, b) = (record(one.clone(), "one"), record(two.clone(), "two"));
        a.join().unwrap();
        b.join().unwrap();
        let file_now = saved(&file);
        assert_eq!(file_now.len(), 3 + 80);
        for n in 0..40 {
            for name in ["one", "two"] {
                assert!(file_now.contains(&format!("{name} {n}")), "{name} {n} lost");
            }
        }
        assert_eq!(names_in(&dir), ["history.jsonl", "history.jsonl.lock"]);
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn changes_made_again_over_another_save_spare_what_it_ran_since() {
        let entry = |cmd: &str, time| Entry {
            cmd: cmd.into(),
            cwd: None,
            time,
            paths: Vec::new(),
            seq: 0,
            uses: BTreeMap::new(),
        };
        let add = |cmd: &str, time| Change::Add {
            entry: entry(cmd, time),
            session: 1,
        };
        // The other process saved this after our changes were made, at 50: `make` again at 60,
        // and `vim` at 70.
        let theirs = vec![
            entry("ls", 10),
            entry("cd /", 20),
            entry("make", 60),
            entry("vim", 70),
        ];
        let ours = [
            Change::Delete {
                cmd: "make".into(),
                at: 50,
            },
            Change::Delete {
                cmd: "cd /".into(),
                at: 50,
            },
            add("git log", 50),
        ];
        let cmds = |list: Vec<Entry>| -> Vec<String> { list.into_iter().map(|e| e.cmd).collect() };
        assert_eq!(
            cmds(replay(theirs.clone(), &ours, 100)),
            ["ls", "git log", "make", "vim"]
        );
        let cleared = [Change::Clear { at: 50 }, add("pwd", 55)];
        assert_eq!(
            cmds(replay(theirs.clone(), &cleared, 100)),
            ["pwd", "make", "vim"]
        );
        let imported = [Change::Import(vec![entry("old", 5), entry("vim", 1)])];
        assert_eq!(
            cmds(replay(theirs, &imported, 3)),
            ["cd /", "make", "vim"],
            "each command once with its latest use, up to the capacity"
        );
    }

    #[test]
    fn lines_cut_short_or_not_utf8_cost_only_themselves() {
        let dir = temp_dir("damaged");
        let file = dir.join("history.jsonl");
        let mut bytes = b"{\"cmd\":\"ls\",\"time\":1}\n".to_vec();
        bytes.extend_from_slice(b"{\"cmd\":\"caf\xe9\",\"time\":2}\n");
        bytes.extend_from_slice(b"{\"cmd\":\"\",\"time\":2}\n");
        bytes.extend_from_slice(b"{\"cmd\":\"make\",\"time\":3}\n");
        bytes.extend_from_slice(b"{\"cmd\":\"git st");
        fs::write(&file, &bytes).unwrap();
        let history = open(file.clone(), 100);
        assert_eq!(history.tap_flush(), ["ls", "make"]);
        history.record(1, "pwd", None);
        assert!(history.flush(WAIT));
        assert_eq!(saved(&file), ["ls", "make", "pwd"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        let dir = temp_dir("unreadable");
        let file = dir.join("history.jsonl");
        fs::write(&file, "{\"cmd\":\"precious\",\"time\":1}\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&file).is_ok() {
            return; // Run as root, which reads it all the same.
        }
        let history = open(file.clone(), 100);
        history.record(1, "ls", None);
        assert!(history.flush(WAIT));
        assert_eq!(commands(&history), ["ls"], "kept in memory meanwhile");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(saved(&file), ["precious"], "left alone");

        // Readable again, the next change takes it in.
        history.record(1, "make", None);
        assert!(history.flush(WAIT));
        assert_eq!(saved(&file), ["precious", "ls", "make"]);
        assert_eq!(commands(&history), ["precious", "ls", "make"]);
    }

    /// The child of `killing_the_app_while_it_saves_never_damages_the_history`: saves commands
    /// one after another until it is killed. Does nothing as an ordinary test.
    #[test]
    fn saves_until_killed() {
        let Some(file) = std::env::var_os("TWOMINAL_HISTORY_CHILD") else {
            return;
        };
        let history = open(PathBuf::from(file), 1_000_000);
        let mut n = history.tap_flush().len();
        loop {
            history.record(1, &format!("cmd {n}"), None);
            history.flush(WAIT);
            n += 1;
        }
    }

    #[cfg(unix)]
    #[test]
    fn killing_the_app_while_it_saves_never_damages_the_history() {
        let dir = temp_dir("killed");
        let file = dir.join("history.jsonl");
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15 ^ u64::from(std::process::id());
        let mut before = 0;
        for _ in 0..6 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "command_line::history::tests::saves_until_killed",
                    "--test-threads=1",
                ])
                .env("TWOMINAL_HISTORY_CHILD", &file)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(150 + seed % 250));
            // SAFETY: kill with a valid signal on the child's own process id.
            unsafe { libc::kill(child.id() as i32, libc::SIGKILL) };
            child.wait().unwrap();

            let bytes = fs::read(&file).unwrap_or_default();
            assert!(bytes.is_empty() || bytes.ends_with(b"\n"), "cut short");
            let lines = bytes.split(|&b| b == b'\n').filter(|line| !line.is_empty());
            let cmds: Vec<String> = lines
                .map(|line| {
                    serde_json::from_slice::<Entry>(line)
                        .expect("a whole line")
                        .cmd
                })
                .collect();
            let expected: Vec<String> = (0..cmds.len()).map(|n| format!("cmd {n}")).collect();
            assert_eq!(cmds, expected, "one whole version");
            assert!(cmds.len() >= before, "nothing saved was lost");
            before = cmds.len();
        }
        assert!(before > 0, "the child saved nothing");
    }

    #[test]
    fn flushing_waits_for_the_save() {
        let dir = temp_dir("flush");
        let file = dir.join("history.jsonl");
        let history = open(file.clone(), 100);
        for n in 0..50 {
            history.record(1, &format!("cmd {n}"), None);
        }
        assert!(history.flush(Duration::from_secs(5)));
        assert_eq!(saved(&file).len(), 50);
    }
}
