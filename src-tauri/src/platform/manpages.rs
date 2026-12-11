//! Finding and reading installed manual pages (SI-07). Parsing them is `crate::command_line::manpage`'s job.
//!
//! Every step has a time limit, since `man` may search slow file systems (SCL-09). `man -w`
//! itself takes a tenth of a second on macOS, too slow to ask about every command in a
//! completion menu, so callers can also find pages themselves: in the directories `manpath`
//! names, by file name (`page_name`). Windows has no manual pages, so nothing is found there.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::process::output_with_timeout;

/// Where pages are looked for when `manpath` gives no answer.
const DEFAULT_SEARCH_PATH: &[&str] = &["/usr/share/man", "/usr/local/share/man"];

/// The source of `command`'s manual page, or `None` if there is none or finding and reading it
/// took longer than `timeout` per step.
///
/// `path_env` should be the shell's `PATH`: `man` derives its search path from it, so this is how
/// it finds pages installed with Homebrew and the like.
#[cfg_attr(not(test), allow(dead_code))]
pub fn source(command: &str, path_env: Option<&OsStr>, timeout: Duration) -> Option<String> {
    let page = locate(command, path_env, timeout)?;
    read_page(&page, timeout).map(|(_, text)| text)
}

/// Asks `man` where the page for `command` is.
pub fn locate(command: &str, path_env: Option<&OsStr>, timeout: Duration) -> Option<PathBuf> {
    // Only plain command names: nothing `man` could take as an option or a path.
    let plain = !command.is_empty()
        && !command.starts_with(['-', '.'])
        && command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'));
    if !plain || cfg!(windows) {
        return None;
    }
    let mut man = Command::new("/usr/bin/man");
    man.arg("-w").arg(command);
    if let Some(path) = path_env {
        man.env("PATH", path);
    }
    let output = output_with_timeout(man, timeout).ok()?;
    let first = String::from_utf8(output)
        .ok()?
        .lines()
        .next()?
        .trim()
        .to_owned();
    let path = PathBuf::from(first);
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// The directories `man` searches, in order, as `manpath` derives them from `path_env`.
pub fn search_path(path_env: Option<&OsStr>, timeout: Duration) -> Vec<PathBuf> {
    if cfg!(windows) {
        return Vec::new();
    }
    let mut manpath = Command::new("/usr/bin/manpath");
    if let Some(path) = path_env {
        manpath.env("PATH", path);
    }
    let found: Vec<PathBuf> = output_with_timeout(manpath, timeout)
        .ok()
        .and_then(|out| String::from_utf8(out).ok())
        .map(|out| {
            std::env::split_paths(out.trim())
                .filter(|dir| dir.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if found.is_empty() {
        DEFAULT_SEARCH_PATH.iter().map(PathBuf::from).collect()
    } else {
        found
    }
}

/// The name a page file in section `section` documents: `ls` for `ls.1`, `ls.1.gz` or
/// `openssl.1ssl`, or `None` for a file of another section.
pub fn page_name<'a>(file: &'a str, section: &str) -> Option<&'a str> {
    let file = file.strip_suffix(".gz").unwrap_or(file);
    let (name, suffix) = file.rsplit_once('.')?;
    (!name.is_empty() && suffix.starts_with(section)).then_some(name)
}

/// Reads a page's roff source, following a `.so` stub that includes another page once. Returns
/// the file the text came from, and the text.
pub fn read_page(page: &Path, timeout: Duration) -> Option<(PathBuf, String)> {
    let text = read(page, timeout).ok()?;
    match so_target(&text) {
        // `.so man1/other.1` includes another page; follow it once.
        Some(target) => {
            let root = page.parent()?.parent()?;
            let target = root.join(target);
            let found = [target.clone(), with_gz(&target)]
                .into_iter()
                .find(|path| path.is_file())?;
            let text = read(&found, timeout).ok()?;
            Some((found, text))
        }
        None => Some((page.to_owned(), text)),
    }
}

/// Reads a page's roff source, decompressing `.gz` pages.
fn read(page: &Path, timeout: Duration) -> io::Result<String> {
    let bytes = if page.extension() == Some(OsStr::new("gz")) {
        let mut gzip = Command::new("/usr/bin/gzip");
        gzip.arg("-dc").arg(page);
        output_with_timeout(gzip, timeout)?
    } else {
        std::fs::read(page)?
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The page a `.so` stub includes, e.g. `man1/bzip2.1`.
fn so_target(text: &str) -> Option<&str> {
    let line = text.lines().map(str::trim).find(|line| {
        !line.is_empty() && !line.starts_with(".\\\"") && !line.starts_with("'\\\"")
    })?;
    let target = line.strip_prefix(".so")?.trim();
    // Only relative names inside the manual tree.
    (!target.is_empty() && !target.starts_with('/') && !target.split('/').any(|part| part == ".."))
        .then_some(target)
}

fn with_gz(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".gz");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(10);

    #[test]
    fn finds_and_reads_an_installed_page() {
        let Some(text) = source("ls", None, TIMEOUT) else {
            eprintln!("skipped: no manual page for ls on this system");
            return;
        };
        assert!(
            text.contains(".TH") || text.contains(".Dt"),
            "not roff: {text:.200}"
        );
    }

    #[test]
    fn unsafe_or_unknown_names_find_nothing() {
        for name in ["", "-w", "../etc/passwd", "/bin/ls", "a b", ".hidden"] {
            assert_eq!(locate(name, None, TIMEOUT), None, "{name:?}");
        }
        assert_eq!(locate("no-such-command-twominal", None, TIMEOUT), None);
    }

    #[test]
    fn so_stubs_name_relative_pages_only() {
        assert_eq!(
            so_target(".\\\" comment\n.so man1/bzip2.1\n"),
            Some("man1/bzip2.1")
        );
        assert_eq!(so_target(".so /etc/passwd"), None);
        assert_eq!(so_target(".so ../../x.1"), None);
        assert_eq!(so_target(".TH LS 1\n.so man1/x.1"), None);
    }

    #[test]
    #[cfg(unix)]
    fn gzipped_pages_are_decompressed() {
        let dir = std::env::temp_dir().join(format!("twominal-man-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("demo.1");
        std::fs::write(&page, ".TH DEMO 1\n").unwrap();
        let status = Command::new("/usr/bin/gzip")
            .arg("-f")
            .arg(&page)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(read(&with_gz(&page), TIMEOUT).unwrap(), ".TH DEMO 1\n");
    }

    #[test]
    fn page_files_name_their_page() {
        assert_eq!(page_name("ls.1", "1"), Some("ls"));
        assert_eq!(page_name("less.1.gz", "1"), Some("less"));
        assert_eq!(page_name("openssl.1ssl", "1"), Some("openssl"));
        assert_eq!(page_name("git-commit.1", "1"), Some("git-commit"));
        assert_eq!(page_name("bootpd.8", "1"), None);
        assert_eq!(page_name("README", "1"), None);
        assert_eq!(page_name(".1", "1"), None);
    }

    #[test]
    fn search_path_lists_directories() {
        let dirs = search_path(None, TIMEOUT);
        if cfg!(windows) {
            assert_eq!(dirs, Vec::<PathBuf>::new());
        } else {
            assert!(!dirs.is_empty() && dirs.iter().all(|dir| dir.is_absolute()));
        }
    }

    #[test]
    fn so_stubs_are_followed_to_the_page_they_include() {
        let Some(cd) = locate("cd", None, TIMEOUT) else {
            eprintln!("skipped: no manual page for cd on this system");
            return;
        };
        let (file, text) = read_page(&cd, TIMEOUT).unwrap();
        assert!(so_target(&text).is_none(), "{file:?}");
    }
}
