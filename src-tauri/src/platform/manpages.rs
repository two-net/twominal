//! Finding and reading installed manual pages (SI-07). Parsing them is `crate::manpage`'s job.
//!
//! Every step has a time limit, since `man` may search slow file systems (SCL-09).
#![cfg_attr(not(test), allow(dead_code))] // Used by completion descriptions (#11).

use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The source of `command`'s manual page, or `None` if there is none or finding and reading it
/// took longer than `timeout` per step.
///
/// `path_env` should be the shell's `PATH`: `man` derives its search path from it, so this is how
/// it finds pages installed with Homebrew and the like.
pub fn source(command: &str, path_env: Option<&OsStr>, timeout: Duration) -> Option<String> {
    let page = locate(command, path_env, timeout)?;
    let text = read(&page, timeout).ok()?;
    match so_target(&text) {
        // `.so man1/other.1` includes another page; follow it once.
        Some(target) => {
            let root = page.parent()?.parent()?;
            let target = root.join(target);
            let found = [target.clone(), with_gz(&target)]
                .into_iter()
                .find(|path| path.is_file())?;
            read(&found, timeout).ok()
        }
        None => Some(text),
    }
}

/// Asks `man` where the page for `command` is.
fn locate(command: &str, path_env: Option<&OsStr>, timeout: Duration) -> Option<PathBuf> {
    // Only plain command names: nothing `man` could take as an option or a path.
    let plain = !command.is_empty()
        && !command.starts_with(['-', '.'])
        && command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'));
    if !plain {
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

/// Runs `command` and returns its standard output, killing it if it outlasts `timeout`.
fn output_with_timeout(mut command: Command, timeout: Duration) -> io::Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    // Read on another thread so a large output cannot fill the pipe and stall the child.
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = tx.send(stdout.read_to_end(&mut out).map(|_| out));
    });
    match rx.recv_timeout(timeout) {
        Ok(out) => {
            let status = child.wait()?;
            if status.success() {
                out
            } else {
                Err(io::Error::other(format!("exited with {status}")))
            }
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(io::ErrorKind::TimedOut.into())
        }
    }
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
    fn slow_commands_are_killed() {
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("5");
        let err = output_with_timeout(sleep, Duration::from_millis(50)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
