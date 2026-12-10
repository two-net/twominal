//! Commands for the word in command position (SCL-30): what the shell runs besides the programs
//! on its `PATH` (aliases, functions, builtins), then the executables in the directories of its
//! `PATH`, read again only when a directory changes.
//!
//! The same cache of the commands on `PATH` tells highlighting which command names exist
//! (SCL-21).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use super::{Item, Kind, MAX_ENTRIES};
use crate::platform::fs::{self as platform_fs, list_dir_blocking, path_kind, with_deadline, Kind as FileKind};
use crate::platform::paths::split_paths;
use crate::session::shell::names::ShellNames;

/// The description of a program on `PATH` until its manual page says what it is.
pub const COMMAND: &str = "Command";

/// The executables in each directory of `PATH`, read again only when a directory changes.
/// Clones share them.
#[derive(Clone, Default)]
pub struct Commands(Arc<Mutex<HashMap<PathBuf, Cached>>>);

struct Cached {
    modified: SystemTime,
    /// Whether the directory last changed well before it was read: until then, a program added
    /// a moment later could leave its time unchanged, and it is read again each time.
    settled: bool,
    names: Arc<[String]>,
}

impl Commands {
    /// The executables in the directories of `path_env` whose names start with `prefix`,
    /// sorted, each once. `None` if they were not all read within `timeout`; a slow directory
    /// is still cached once read, for the next keystroke (SCL-09).
    pub fn starting_with(
        &self,
        path_env: &str,
        prefix: &str,
        timeout: Duration,
    ) -> Option<Vec<String>> {
        let commands = self.clone();
        let (path_env, prefix) = (path_env.to_owned(), prefix.to_owned());
        with_deadline(timeout, move || {
            let mut found = BTreeSet::new();
            for dir in search_path(&path_env) {
                let names = commands.names(&dir);
                found.extend(
                    names
                        .iter()
                        .filter(|name| name.starts_with(&prefix))
                        .cloned(),
                );
            }
            found.into_iter().collect()
        })
    }

    /// Whether `name` is an executable in a directory of `path_env`, as the shell would find it.
    /// A name the cache lacks is looked for in each directory too: a file system that ignores
    /// case finds `LS`, and a directory too big to list holds more than the cache. It has no
    /// time limit of its own: it is for work already running under one.
    pub fn find(&self, path_env: &str, name: &str) -> bool {
        which(path_env, name, self).is_some()
    }

    /// The executables in `dir`, from the cache while `dir` is unchanged.
    fn names(&self, dir: &Path) -> Arc<[String]> {
        let Some(modified) = platform_fs::modified(dir) else {
            return Arc::from([]);
        };
        if let Some(cached) = self.0.lock().unwrap().get(dir) {
            if cached.settled && cached.modified == modified {
                return cached.names.clone();
            }
        }
        let read = SystemTime::now();
        let names: Arc<[String]> = match list_dir_blocking(dir, MAX_ENTRIES) {
            Ok(listing) => listing
                .entries
                .into_iter()
                .filter(|entry| entry.kind == FileKind::File && entry.executable)
                .map(|entry| entry.name)
                .collect(),
            Err(_) => Arc::from([]),
        };
        let cached = Cached {
            modified,
            settled: platform_fs::settled(modified, read),
            names: names.clone(),
        };
        self.0.lock().unwrap().insert(dir.to_owned(), cached);
        names
    }
}

/// Where the shell would find program `name` on `path_env`, or `None`. It has no time limit of
/// its own.
pub fn which(path_env: &str, name: &str, commands: &Commands) -> Option<PathBuf> {
    let dirs = search_path(path_env);
    dirs.iter()
        .find(|dir| commands.names(dir).iter().any(|known| known == name))
        .or_else(|| {
            dirs.iter()
                .find(|dir| path_kind(&dir.join(name)) == Some((FileKind::File, true)))
        })
        .map(|dir| dir.join(name))
}

/// The directories of `path_env` in order, each once. Relative entries depend on the shell's
/// directory; they are left out.
fn search_path(path_env: &str) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    split_paths(path_env)
        .into_iter()
        .filter(|dir| dir.is_absolute() && seen.insert(dir.clone()))
        .collect()
}

/// Every command the shell would run by name, sorted: its aliases, functions and builtins, as it
/// reported them, then the programs on `path_env` (those starting with `prefix`, when given). A
/// name the shell would take as an alias is described as one, and so on, in the order the shell
/// looks.
pub fn items(
    names: Option<&ShellNames>,
    path_env: Option<&str>,
    prefix: &str,
    commands: &Commands,
    timeout: Duration,
) -> Vec<Item> {
    let mut found: BTreeMap<String, &'static str> = BTreeMap::new();
    if let Some(names) = names {
        for (set, description) in [
            (&names.aliases, "Alias"),
            (&names.functions, "Function"),
            (&names.builtins, "Builtin"),
        ] {
            for name in set.iter().filter(|name| name.starts_with(prefix)) {
                found.entry(name.clone()).or_insert(description);
            }
        }
    }
    let programs = path_env
        .and_then(|path_env| commands.starting_with(path_env, prefix, timeout))
        .unwrap_or_default();
    for name in programs {
        found.entry(name).or_insert(COMMAND);
    }
    found
        .into_iter()
        .map(|(name, description)| Item::new(name, description, Kind::Command, true))
        .collect()
}
