//! Options and what they do (SCL-33): from Twominal's built-in definitions, or else from the
//! command's installed manual page (A-03, SI-07). The same pages say what a command is, for the
//! commands the completion menu shows.
//!
//! Pages are found among the files of `man`'s search path, since asking `man` takes a tenth of
//! a second each time; only a page found nowhere else is asked for. Each is read and parsed
//! once, and every lookup has a time limit (SCL-09).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use super::commands::COMMAND;
use super::{builtin, Item, Kind};
use crate::session::shell::words::Dialect;
use crate::command_line::manpage::{parse_options, parse_summary, OptionDoc};
use crate::platform::fs::{list_dir_blocking, with_deadline};
use crate::platform::manpages;

/// The sections of commands, in the order they are searched.
const SECTIONS: &[&str] = &["1", "8", "6"];
/// Pages kept parsed; past this, the cache starts again.
const MAX_PAGES: usize = 512;
/// Most entries read of a section directory.
const MAX_SECTION_ENTRIES: usize = 50_000;

/// A manual page, as completion uses it.
#[derive(Debug, Default)]
pub struct Page {
    pub summary: Option<String>,
    pub options: Vec<OptionDoc>,
}

/// Manual pages found and parsed, shared by clones.
#[derive(Clone, Default)]
pub struct ManPages(Arc<Inner>);

#[derive(Default)]
struct Inner {
    /// The directories `manpath` gives for each `PATH`.
    search_paths: Mutex<HashMap<String, Arc<[PathBuf]>>>,
    /// The pages in each section directory, by name, while the directory is unchanged.
    sections: Mutex<HashMap<PathBuf, Section>>,
    /// The pages `man -w` found, or didn't, by name and `PATH`.
    located: Mutex<HashMap<(String, String), Option<PathBuf>>>,
    /// Pages read and parsed, by file.
    pages: Mutex<HashMap<PathBuf, PageCell>>,
}

/// A page read and parsed once; `None` if it could not be read.
type PageCell = Arc<OnceLock<Option<Arc<Page>>>>;

struct Section {
    modified: SystemTime,
    pages: Arc<HashMap<String, PathBuf>>,
}

impl ManPages {
    /// The page of command `name` on `path_env`, from the search path's files, or failing that
    /// (when `thorough`) from `man`. Each step of finding and reading it may take `timeout`.
    /// The one page for all of the shell's builtins documents none of them, so it counts as no
    /// page.
    pub fn page(
        &self,
        name: &str,
        path_env: Option<&str>,
        thorough: bool,
        timeout: Duration,
    ) -> Option<Arc<Page>> {
        let file = match self.find(name, path_env, timeout) {
            Some(file) => file,
            None if thorough => self.locate(name, path_env, timeout)?,
            None => return None,
        };
        self.read(&file, timeout)
    }

    /// The file of `name`'s page among the files of the search path.
    fn find(&self, name: &str, path_env: Option<&str>, timeout: Duration) -> Option<PathBuf> {
        let dirs = self.search_path(path_env, timeout);
        SECTIONS.iter().find_map(|section| {
            dirs.iter().find_map(|dir| {
                let dir = dir.join(format!("man{section}"));
                self.section(&dir, section).get(name).cloned()
            })
        })
    }

    fn search_path(&self, path_env: Option<&str>, timeout: Duration) -> Arc<[PathBuf]> {
        let key = path_env.unwrap_or_default().to_owned();
        if let Some(dirs) = self.0.search_paths.lock().unwrap().get(&key) {
            return dirs.clone();
        }
        let dirs: Arc<[PathBuf]> = manpages::search_path(path_env.map(OsStr::new), timeout).into();
        self.0
            .search_paths
            .lock()
            .unwrap()
            .insert(key, dirs.clone());
        dirs
    }

    /// The pages of section directory `dir`, by name, read again when it changes.
    fn section(&self, dir: &Path, section: &str) -> Arc<HashMap<String, PathBuf>> {
        let Some(modified) = crate::platform::fs::modified(dir) else {
            return Arc::default();
        };
        if let Some(cached) = self.0.sections.lock().unwrap().get(dir) {
            if cached.modified == modified {
                return cached.pages.clone();
            }
        }
        let mut pages = HashMap::new();
        if let Ok(listing) = list_dir_blocking(dir, MAX_SECTION_ENTRIES) {
            for entry in listing.entries {
                if let Some(name) = manpages::page_name(&entry.name, section) {
                    pages
                        .entry(name.to_owned())
                        .or_insert_with(|| dir.join(&entry.name));
                }
            }
        }
        let pages = Arc::new(pages);
        let cached = Section {
            modified,
            pages: pages.clone(),
        };
        self.0
            .sections
            .lock()
            .unwrap()
            .insert(dir.to_owned(), cached);
        pages
    }

    /// Where `man` says `name`'s page is, asked once.
    fn locate(&self, name: &str, path_env: Option<&str>, timeout: Duration) -> Option<PathBuf> {
        let key = (name.to_owned(), path_env.unwrap_or_default().to_owned());
        if let Some(found) = self.0.located.lock().unwrap().get(&key) {
            return found.clone();
        }
        let found = manpages::locate(name, path_env.map(OsStr::new), timeout);
        let mut located = self.0.located.lock().unwrap();
        if located.len() >= MAX_PAGES {
            located.clear();
        }
        located.insert(key, found.clone());
        found
    }

    /// The page in `file`, read and parsed once: callers asking meanwhile wait for it.
    fn read(&self, file: &Path, timeout: Duration) -> Option<Arc<Page>> {
        let cell = {
            let mut pages = self.0.pages.lock().unwrap();
            if pages.len() >= MAX_PAGES && !pages.contains_key(file) {
                pages.clear();
            }
            pages.entry(file.to_owned()).or_default().clone()
        };
        cell.get_or_init(|| {
            let (source, text) = manpages::read_page(file, timeout)?;
            if source.file_name()?.to_str()?.starts_with("builtin.") {
                return None;
            }
            Some(Arc::new(Page {
                summary: parse_summary(&text),
                options: parse_options(&text),
            }))
        })
        .clone()
    }
}

/// The options of `command`, which reads its manual page `page` (`git-commit` for `git
/// commit`), each spelling a candidate of its own, sorted.
pub fn items(
    command: &str,
    page: &str,
    dialect: &Dialect,
    man_pages: &ManPages,
    path_env: Option<&str>,
    timeout: Duration,
) -> Vec<Item> {
    let mut options: Vec<(String, String)> = match builtin::options(command, dialect) {
        Some(defined) => defined
            .iter()
            .flat_map(|(flags, description)| {
                flags
                    .iter()
                    .map(|flag| (flag.to_string(), description.to_string()))
            })
            .collect(),
        None => {
            let (pages, page, path_env) = (
                man_pages.clone(),
                page.to_owned(),
                path_env.map(str::to_owned),
            );
            let found = with_deadline(timeout, move || {
                pages.page(&page, path_env.as_deref(), true, timeout)
            });
            found
                .flatten()
                .map(|page| {
                    page.options
                        .iter()
                        .flat_map(|option| {
                            option
                                .flags
                                .iter()
                                .map(|flag| (flag.clone(), option.description.clone()))
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
    };
    options.sort_by(|(a, _), (b, _)| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    options.dedup_by(|(a, _), (b, _)| a == b);
    options
        .into_iter()
        .map(|(flag, description)| Item::new(flag, &description, Kind::Option, true))
        .collect()
}

/// Gives the programs among `items` the description their manual pages give, as far as the
/// pages can be found among the files of the search path within `budget`. Lookups that take
/// longer go on, so their pages are ready for the next keystroke.
pub fn describe(
    items: &mut [Item],
    man_pages: &ManPages,
    path_env: Option<&str>,
    budget: Duration,
    timeout: Duration,
) {
    let names: Vec<String> = items
        .iter()
        .filter(|item| item.kind == Kind::Command && item.description == COMMAND)
        .map(|item| item.key.clone())
        .collect();
    if names.is_empty() {
        return;
    }
    let found = Arc::new(Mutex::new(HashMap::new()));
    let (pages, path_env, results) = (
        man_pages.clone(),
        path_env.map(str::to_owned),
        found.clone(),
    );
    with_deadline(budget, move || {
        for name in names {
            let summary = pages
                .page(&name, path_env.as_deref(), false, timeout)
                .and_then(|page| page.summary.clone());
            if let Some(summary) = summary {
                results.lock().unwrap().insert(name, summary);
            }
        }
    });
    let found = found.lock().unwrap();
    for item in items {
        if let Some(summary) = found.get(&item.key) {
            item.description = summary.clone();
        }
    }
}
