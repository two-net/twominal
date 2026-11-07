//! File system access (SI-10): private files for settings, history and state (SEC-02), and
//! directory reads for completion and path highlighting that never block typing (SCL-09).

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;

/// Replaces `path` with `bytes` atomically. The file is readable by the owner only, and so is
/// its directory when this creates it (SEC-02). A crash leaves the old file or the new one,
/// never a mix (REL-03).
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    // `mode` only applies when the file is created; a leftover from a crash keeps its own.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

/// Runs `work` on its own thread and gives up waiting after `timeout`. A thread stuck on a slow
/// file system is left to finish on its own.
#[cfg_attr(not(test), allow(dead_code))] // Used by completion and highlighting (#10, #11).
pub fn with_deadline<T: Send + 'static>(
    timeout: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("fs-deadline".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Dir,
    File,
    /// Sockets, pipes, devices, and links that lead nowhere.
    Other,
}

/// One directory entry. Symbolic links report the kind of their target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub symlink: bool,
    pub executable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// Sorted by name.
    pub entries: Vec<Entry>,
    /// The directory has more entries than were read.
    pub truncated: bool,
}

/// Reads up to `max_entries` entries of `dir`, giving up after `timeout` with
/// [`io::ErrorKind::TimedOut`]. Names that are not valid UTF-8 are skipped, since they cannot be
/// typed on the command line.
#[cfg_attr(not(test), allow(dead_code))] // Used by completion (#11).
pub fn list_dir(dir: PathBuf, max_entries: usize, timeout: Duration) -> io::Result<Listing> {
    with_deadline(timeout, move || read_dir(&dir, max_entries))
        .unwrap_or_else(|| Err(io::ErrorKind::TimedOut.into()))
}

fn read_dir(dir: &Path, max_entries: usize) -> io::Result<Listing> {
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if entries.len() == max_entries {
            truncated = true;
            break;
        }
        let symlink = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        let (kind, executable) = describe(&entry.path());
        entries.push(Entry {
            name,
            kind,
            symlink,
            executable,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Listing { entries, truncated })
}

/// What `path` is, following links, or `None` if it does not exist or the file system did not
/// answer within `timeout`.
#[cfg_attr(not(test), allow(dead_code))] // Used by path highlighting (#10).
pub fn path_kind(path: PathBuf, timeout: Duration) -> Option<Kind> {
    with_deadline(timeout, move || {
        path.try_exists()
            .unwrap_or(false)
            .then(|| describe(&path).0)
    })
    .flatten()
}

fn describe(path: &Path) -> (Kind, bool) {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => (Kind::Dir, false),
        Ok(meta) if meta.is_file() => (Kind::File, meta.permissions().mode() & 0o111 != 0),
        _ => (Kind::Other, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fresh directory under the system temp directory, unique to this test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twominal-fs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn private_files_are_owner_only_and_replaced_whole() {
        let dir = temp_dir("private").join("nested");
        let path = dir.join("settings.toml");
        write_private_atomic(&path, b"one").unwrap();
        write_private_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        assert!(!dir.join("settings.toml.tmp").exists());
    }

    #[test]
    fn leftover_temp_files_do_not_leak_their_mode() {
        let dir = temp_dir("leftover");
        let path = dir.join("history");
        let tmp = dir.join("history.tmp");
        fs::write(&tmp, b"stale").unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).unwrap();
        write_private_atomic(&path, b"fresh").unwrap();
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn listing_reports_kinds_links_and_executables() {
        let dir = temp_dir("list");
        fs::create_dir(dir.join("src")).unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        fs::write(dir.join("run.sh"), b"").unwrap();
        fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink(dir.join("src"), dir.join("link")).unwrap();
        symlink(dir.join("missing"), dir.join("dangling")).unwrap();

        let listing = list_dir(dir, 100, Duration::from_secs(5)).unwrap();
        assert!(!listing.truncated);
        let entry = |name, kind, symlink, executable| Entry {
            name: String::from(name),
            kind,
            symlink,
            executable,
        };
        assert_eq!(
            listing.entries,
            [
                entry("dangling", Kind::Other, true, false),
                entry("link", Kind::Dir, true, false),
                entry("notes.txt", Kind::File, false, false),
                entry("run.sh", Kind::File, false, true),
                entry("src", Kind::Dir, false, false),
            ]
        );
    }

    #[test]
    fn listing_stops_at_the_limit() {
        let dir = temp_dir("limit");
        for n in 0..5 {
            fs::write(dir.join(format!("f{n}")), b"").unwrap();
        }
        let listing = list_dir(dir, 3, Duration::from_secs(5)).unwrap();
        assert_eq!(listing.entries.len(), 3);
        assert!(listing.truncated);
    }

    #[test]
    fn missing_directories_are_errors() {
        let err = list_dir(temp_dir("gone").join("nope"), 10, Duration::from_secs(5)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn path_kinds() {
        let dir = temp_dir("kinds");
        fs::write(dir.join("file"), b"").unwrap();
        let timeout = Duration::from_secs(5);
        assert_eq!(path_kind(dir.clone(), timeout), Some(Kind::Dir));
        assert_eq!(path_kind(dir.join("file"), timeout), Some(Kind::File));
        assert_eq!(path_kind(dir.join("nope"), timeout), None);
    }

    #[test]
    fn slow_work_times_out() {
        let slow = with_deadline(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_secs(2));
            1
        });
        assert_eq!(slow, None);
        assert_eq!(with_deadline(Duration::from_secs(5), || 2), Some(2));
    }
}
