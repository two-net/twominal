//! Crash reports, kept on this Mac and never sent (REL-05).
//!
//! A panic anywhere in the app, and a failure the page reports, such as the smart command line
//! falling back to plain input (REL-04), leaves a text file in the logs folder: what failed,
//! where, and in which version. Twominal never sends one anywhere (C-04); the folder is the
//! user's to read, delete, or send with a bug report. Crashes of native code are kept by macOS
//! itself, in `~/Library/Logs/DiagnosticReports`.

use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;

/// How many reports the folder keeps, the oldest removed first.
const KEPT: usize = 20;
/// How many reports of each kind one run writes at most, so a failure that repeats doesn't fill
/// the disk or churn the folder.
const MAX_PER_RUN: usize = 10;
/// The most bytes of one piece of text a page report keeps.
const MAX_PAGE_TEXT: usize = 16 * 1024;

/// The folder reports go to, from `install`.
static DIR: OnceLock<PathBuf> = OnceLock::new();
static PANICS: AtomicUsize = AtomicUsize::new(0);
static PAGE_REPORTS: AtomicUsize = AtomicUsize::new(0);

/// What a report is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A panic in the app's own code.
    Crash,
    /// A failure the page caught.
    Page,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::Crash => "crash",
            Kind::Page => "page",
        }
    }
}

/// Keeps a report for every panic from now on, in `dir`, before the panic is printed as before.
/// The first thing the app does, so no panic goes unreported. The hook takes no lock the app
/// uses, so it can't wait on the code that panicked.
pub fn install(dir: PathBuf) {
    let _ = DIR.set(dir);
    let print = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if PANICS.fetch_add(1, Ordering::Relaxed) < MAX_PER_RUN {
            if let Some(dir) = DIR.get() {
                let _ = write(dir, Kind::Crash, &panic_text(info));
            }
        }
        print(info);
    }));
}

/// The folder reports go to.
pub fn dir() -> PathBuf {
    DIR.get().cloned().unwrap_or_else(super::paths::logs_dir)
}

/// Keeps a report of a failure the page caught: what kind (such as `fallback`), its message and
/// its stack, cut to a few KiB each. Never the text typed: the page sends none.
pub fn page_failure(what: &str, message: &str, stack: &str) -> io::Result<Option<PathBuf>> {
    if PAGE_REPORTS.fetch_add(1, Ordering::Relaxed) >= MAX_PER_RUN {
        return Ok(None);
    }
    let mut text = header("A problem in a window’s page", Kind::Page);
    let _ = writeln!(text, "What: {}", cut(what, 64));
    let _ = writeln!(text, "Message: {}", cut(message, MAX_PAGE_TEXT));
    let _ = writeln!(text, "\nStack:\n{}", cut(stack, MAX_PAGE_TEXT));
    write(&dir(), Kind::Page, &text).map(Some)
}

/// The newest report kept, if any.
pub fn newest(dir: &Path) -> Option<PathBuf> {
    reports(dir).into_iter().last().map(|(path, _)| path)
}

/// The report for a panic.
fn panic_text(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)");
    let mut text = header("A crash", Kind::Crash);
    let thread = std::thread::current();
    let _ = writeln!(text, "Thread: {}", thread.name().unwrap_or("(unnamed)"));
    let _ = writeln!(text, "Message: {message}");
    if let Some(location) = info.location() {
        let _ = writeln!(text, "Location: {location}");
    }
    let _ = writeln!(
        text,
        "\nBacktrace:\n{}",
        std::backtrace::Backtrace::force_capture()
    );
    text
}

/// What every report starts with.
fn header(title: &str, kind: Kind) -> String {
    let mut text = format!(
        "Twominal: {title}\n\
         Kept on this computer only. Twominal never sends it anywhere: it is yours to read, \
         delete, or attach to a bug report. It may hold text from the moment of the failure.\n\n"
    );
    let _ = writeln!(text, "Kind: {}", kind.prefix());
    let _ = writeln!(text, "Time: {}", local_time(SystemTime::now(), true));
    let _ = writeln!(text, "Version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(text, "System: {}", system_version());
    let _ = writeln!(text, "Process: {}", std::process::id());
    text
}

/// Writes `text` as a new report in `dir`, readable by the owner only, and keeps the newest
/// [`KEPT`].
fn write(dir: &Path, kind: Kind, text: &str) -> io::Result<PathBuf> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // A folder made before, by hand or another version, becomes private too.
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let stem = format!(
        "{}-{}-{}",
        kind.prefix(),
        local_time(SystemTime::now(), false),
        std::process::id()
    );
    let mut n = 1;
    let (path, mut file) = loop {
        let name = if n == 1 {
            format!("{stem}.txt")
        } else {
            format!("{stem}-{n}.txt")
        };
        let path = dir.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => break (path, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(err) => return Err(err),
        }
    };
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    prune(dir);
    Ok(path)
}

/// The reports in `dir`, oldest first.
fn reports(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            (name.starts_with("crash-") || name.starts_with("page-")) && name.ends_with(".txt")
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path(), modified))
        })
        .collect();
    found.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    found
}

/// Removes all but the newest [`KEPT`] reports.
fn prune(dir: &Path) {
    let found = reports(dir);
    for (path, _) in &found[..found.len().saturating_sub(KEPT)] {
        let _ = fs::remove_file(path);
    }
}

/// At most `max` bytes of `text`, cut at a character.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `time` in the local time zone: `2026-12-10 14:03:22 +0100` to read, or `2026-12-10-140322`
/// for a file name.
fn local_time(time: SystemTime, readable: bool) -> String {
    let secs = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs()) as libc::time_t;
    // SAFETY: `tm` is plain data, for which all zeroes is a valid value; `localtime_r` fills it
    // from `secs`, and both outlive the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return secs.to_string();
    }
    let (year, month, day) = (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
    let (hour, min, sec) = (tm.tm_hour, tm.tm_min, tm.tm_sec);
    if readable {
        let offset = tm.tm_gmtoff / 60;
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.abs();
        format!(
            "{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} {sign}{:02}{:02}",
            offset / 60,
            offset % 60
        )
    } else {
        format!("{year:04}-{month:02}-{day:02}-{hour:02}{min:02}{sec:02}")
    }
}

/// The operating system and its version, such as `macOS 27.2`.
fn system_version() -> String {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        // SAFETY: the name is a valid C string; the buffer and its length outlive the call, and
        // `len` says how much of it may be written.
        let found = unsafe {
            libc::sysctlbyname(
                c"kern.osproductversion".as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        if found {
            let version = String::from_utf8_lossy(&buf[..len]);
            return format!("macOS {}", version.trim_end_matches('\0'));
        }
        "macOS".into()
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::consts::OS.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-reports-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn reports_are_private_and_only_the_newest_are_kept() {
        let dir = temp_dir("kept").join("Twominal");
        let first = write(&dir, Kind::Page, "first").unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&first), 0o600);
        assert_eq!(fs::read_to_string(&first).unwrap(), "first");
        let name = first.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(
            name.starts_with("page-") && name.ends_with(".txt"),
            "{name}"
        );
        let mut last = first.clone();
        for n in 0..KEPT + 5 {
            // Apart in time, so the order by time is the order written.
            std::thread::sleep(Duration::from_millis(2));
            last = write(&dir, Kind::Crash, &format!("crash {n}")).unwrap();
        }
        let kept = reports(&dir);
        assert_eq!(kept.len(), KEPT);
        assert!(!first.exists(), "the oldest went first");
        assert_eq!(newest(&dir), Some(last.clone()));
        assert_eq!(
            fs::read_to_string(&last).unwrap(),
            format!("crash {}", KEPT + 4)
        );
        // Other files in the folder are left alone.
        fs::write(dir.join("notes.txt"), "mine").unwrap();
        write(&dir, Kind::Crash, "one more").unwrap();
        assert!(dir.join("notes.txt").exists());
    }

    #[test]
    fn a_report_says_what_and_where() {
        let text = header("A crash", Kind::Crash);
        assert!(text.contains("never sends it"), "{text}");
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains("Kind: crash"));
        #[cfg(target_os = "macos")]
        assert!(
            text.contains("System: macOS 2") || text.contains("System: macOS 1"),
            "{text}"
        );
        let time = local_time(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            false,
        );
        assert_eq!(time.len(), "2027-01-15-080000".len(), "{time}");
        assert_eq!(cut("café", 4), "caf");
    }

    /// The child of `a_panic_anywhere_leaves_a_report`: installs the hook and panics in a thread.
    /// Does nothing as an ordinary test.
    #[test]
    fn panics_with_the_hook() {
        let Some(dir) = std::env::var_os("TWOMINAL_REPORTS_CHILD") else {
            return;
        };
        install(PathBuf::from(dir));
        let thread = std::thread::Builder::new()
            .name("session-7".into())
            .spawn(|| panic!("a bug in session {}", 7))
            .unwrap();
        assert!(thread.join().is_err());
    }

    #[test]
    fn a_panic_anywhere_leaves_a_report() {
        let dir = temp_dir("hook");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::reports::tests::panics_with_the_hook",
                "--test-threads=1",
            ])
            .env("TWOMINAL_REPORTS_CHILD", &dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let report = newest(&dir).expect("a report");
        let text = fs::read_to_string(&report).unwrap();
        assert!(text.contains("Thread: session-7"), "{text}");
        assert!(text.contains("Message: a bug in session 7"), "{text}");
        assert!(
            text.contains("Location: src/platform/reports.rs:"),
            "{text}"
        );
        assert!(text.contains("Backtrace:"), "{text}");
        assert_eq!(reports(&dir).len(), 1);
    }
}
