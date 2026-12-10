//! Linux process queries for window titles (UI-03) and close confirmations (TERM-13), whether
//! the shell waits at its prompt (SPL-03), when the app was launched (PERF-01), the user's locale
//! (SI-02), the system beep (TERM-16) and the quit guard (TERM-13), from `/proc` and GDK.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The user's language and region as a locale identifier. Linux sessions set `LANG` themselves,
/// so there is nothing to derive one from: the shell gets the UTF-8 fallback when none is set.
pub fn locale_identifier() -> String {
    String::new()
}

/// The executable name of `pid`, or of another member of its process group when the group
/// leader has already exited (e.g. the first command of a pipeline).
pub fn process_name(pid: i32) -> Option<String> {
    name_of(pid).or_else(|| group_member(pid).and_then(name_of))
}

/// The current working directory of `pid`. Fails for processes owned by other users.
pub fn process_cwd(pid: i32) -> Option<PathBuf> {
    cwd_of(pid).or_else(|| group_member(pid).and_then(cwd_of))
}

/// When this process started, by the kernel's clock: the moment of launch, which the
/// performance targets count from (PERF-01, PERF-02).
pub fn process_started() -> Option<SystemTime> {
    let ticks: u64 = stat_fields(std::process::id() as i32)?
        .get(19)?
        .parse()
        .ok()?;
    // SAFETY: sysconf only reads a configuration value.
    let per_second = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    let boot: u64 = fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    let since_boot = Duration::from_nanos(ticks.checked_mul(1_000_000_000)? / per_second.max(1));
    Some(UNIX_EPOCH + Duration::from_secs(boot) + since_boot)
}

/// The shell under a terminal's first process: the program itself, as Linux runs the shell
/// directly.
pub fn shell_pid(child: i32) -> i32 {
    child
}

/// Plays the system alert sound. GDK is called on its main loop, wherever this is called from.
pub fn beep() {
    glib::MainContext::default().invoke(|| {
        if let Some(display) = gdk::Display::default() {
            display.beep();
        }
    });
}

/// Linux has no quit that bypasses the app's own menu and windows, which ask before closing
/// anything that runs: there is nothing to guard, and quitting asks first all the same.
pub fn install_quit_guard(_allow: impl Fn() -> bool + 'static) -> bool {
    true
}

fn name_of(pid: i32) -> Option<String> {
    // `comm` is what the process runs as: the script, not its interpreter, as on macOS.
    let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    // Login shells run as `-zsh`.
    let name = name.trim_end_matches('\n').trim_start_matches('-');
    if !name.is_empty() {
        return Some(name.to_owned());
    }
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(exe.file_name()?.to_string_lossy().into_owned())
}

fn cwd_of(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The fields of `/proc/<pid>/stat` after the command name, which may hold spaces and
/// parentheses of its own: the state is the first, the parent the second, the group the third.
fn stat_fields(pid: i32) -> Option<Vec<String>> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    Some(rest.split_whitespace().map(str::to_owned).collect())
}

/// Another process in the group `pgid`, whose leader is `pgid` itself.
fn group_member(pgid: i32) -> Option<i32> {
    fs::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| pid != pgid)
        .find(|&pid| {
            stat_fields(pid)
                .and_then(|fields| fields.get(2)?.parse::<i32>().ok())
                .is_some_and(|group| group == pgid)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_own_name_and_cwd() {
        let pid = std::process::id() as i32;
        assert!(process_name(pid).is_some());
        assert_eq!(process_cwd(pid), std::env::current_dir().ok());
    }

    #[test]
    fn unknown_process_has_no_name() {
        assert_eq!(process_name(i32::MAX), None);
    }

    #[test]
    fn group_members_are_found() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let group = super::super::unix::process_group(std::process::id() as i32).unwrap();
        assert!(group_member(group).is_some());
        assert_eq!(process_name(child.id() as i32).as_deref(), Some("sleep"));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn started_before_now() {
        let started = process_started().expect("the kernel says when the test began");
        assert!(started <= SystemTime::now());
        assert!(SystemTime::now().duration_since(started).unwrap() < Duration::from_secs(3600));
    }
}
