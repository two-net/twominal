//! Files and directories (SCL-30), from the directory the typed path names. When that directory
//! does not exist, the path may be abbreviated: each of its parts is the start of a directory's
//! name, so `/u/l/b` completes to `/usr/local/bin/` (SCL-35).

use std::io;
use std::path::Path;
use std::time::Duration;

use crate::command_line::matching::{Matcher, Tier};
use super::{Item, Kind, MAX_ENTRIES};
use crate::platform::paths::resolve;
use crate::platform::fs::{
    is_dir, list_dir_cached, list_dir_cached_blocking, with_deadline, Entry, Kind as FileKind,
};

/// At most this many directories an abbreviated path may stand for.
const MAX_EXPANSIONS: usize = 32;

/// Which entries count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Directories,
    /// Directories, and files that can run: a command given by its path.
    Runnable,
}

/// Paths found for a typed path.
pub struct Found {
    /// The part of the typed path they complete: its last part.
    pub typed: String,
    pub items: Vec<Item>,
    /// The typed directory did not exist and was read as an abbreviation.
    pub abbreviated: bool,
}

/// The entries of the directory that `typed` names, from `cwd`, as items whose values carry
/// that directory as typed. Hidden entries count only when the typed name starts with a dot.
/// `None` if the directory could not be read in time, or holds too many entries to read them
/// all. With `abbreviate`, a directory that does not exist is read as an abbreviation.
pub fn paths(
    typed: &str,
    cwd: &Path,
    home: &Path,
    filter: Filter,
    abbreviate: bool,
    timeout: Duration,
) -> Option<Found> {
    let (dir, base) = match typed.rfind('/') {
        Some(slash) => typed.split_at(slash + 1),
        None => ("", typed),
    };
    let found = |items, abbreviated| Found {
        typed: base.to_owned(),
        items,
        abbreviated,
    };
    match list_dir_cached(resolve(dir, cwd, home), MAX_ENTRIES, timeout) {
        Ok(listing) if !listing.truncated => Some(found(
            items(dir, base, &listing.entries, filter, false),
            false,
        )),
        Ok(_) => None,
        Err(err) if abbreviate && !dir.is_empty() && err.kind() == io::ErrorKind::NotFound => {
            let (dir, base) = (dir.to_owned(), base.to_owned());
            let (cwd, home) = (cwd.to_owned(), home.to_owned());
            let items = with_deadline(timeout, move || {
                let mut items = Vec::new();
                for dir in expand(&dir, &cwd, &home) {
                    let path = resolve(&dir, &cwd, &home);
                    if let Ok(listing) = list_dir_cached_blocking(&path, MAX_ENTRIES) {
                        items.extend(self::items(&dir, &base, &listing.entries, filter, true));
                    }
                }
                items
            })?;
            Some(found(items, true))
        }
        Err(_) => None,
    }
}

fn items(dir: &str, base: &str, entries: &[Entry], filter: Filter, whole: bool) -> Vec<Item> {
    let hidden = base.starts_with('.');
    entries
        .iter()
        .filter(|entry| hidden || !entry.name.starts_with('.'))
        .filter(|entry| match filter {
            Filter::All => true,
            Filter::Directories => entry.kind == FileKind::Dir,
            Filter::Runnable => entry.kind == FileKind::Dir || entry.executable,
        })
        .map(|entry| {
            let is_dir = entry.kind == FileKind::Dir;
            let slash = if is_dir { "/" } else { "" };
            let value = format!("{dir}{}{slash}", entry.name);
            // Paths in different directories show whole.
            let display = if whole {
                value.clone()
            } else {
                format!("{}{slash}", entry.name)
            };
            let description = match entry.kind {
                FileKind::Dir => "Directory",
                _ if entry.symlink => "Symbolic link",
                FileKind::File if entry.executable => "Executable",
                _ => "File",
            };
            let kind = if is_dir { Kind::Directory } else { Kind::File };
            Item {
                key: entry.name.clone(),
                value,
                display,
                description: description.to_owned(),
                kind,
                finished: !is_dir,
                verbatim: false,
            }
        })
        .collect()
}

/// The directories an abbreviated `dir` (ending with `/`) may stand for, as typed paths ending
/// with `/`: each part that names no directory is matched as the start of one, in the best way
/// any matches (SCL-34), so `/u/l/` gives `/usr/lib/`, `/usr/libexec/` and `/usr/local/`.
fn expand(dir: &str, cwd: &Path, home: &Path) -> Vec<String> {
    let (root, rest) = if let Some(rest) = dir.strip_prefix('/') {
        ("/", rest)
    } else if let Some(rest) = dir.strip_prefix("~/") {
        ("~/", rest)
    } else {
        ("", dir)
    };
    let mut paths = vec![root.to_owned()];
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        let mut next = Vec::new();
        for path in &paths {
            let literal = format!("{path}{part}/");
            if matches!(part, "." | "..") || is_dir(&resolve(&literal, cwd, home)) {
                next.push(literal);
                continue;
            }
            let Ok(listing) = list_dir_cached_blocking(&resolve(path, cwd, home), MAX_ENTRIES)
            else {
                continue;
            };
            let dirs: Vec<String> = listing
                .entries
                .iter()
                .filter(|entry| entry.kind == FileKind::Dir)
                .filter(|entry| part.starts_with('.') || !entry.name.starts_with('.'))
                .map(|entry| entry.name.clone())
                .collect();
            let (_, names) =
                Matcher::new(part).best(dirs, String::as_str, Tier::PrefixIgnoringCase);
            next.extend(names.into_iter().map(|name| format!("{path}{name}/")));
        }
        next.truncate(MAX_EXPANSIONS);
        paths = next;
        if paths.is_empty() {
            break;
        }
    }
    paths
}
