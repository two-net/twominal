//! Windows process queries for window titles (UI-03) and close confirmations (TERM-13), whether
//! the shell waits at its prompt (SPL-03), when the app was launched (PERF-01), the user's locale
//! (SI-02), the system beep (TERM-16) and the quit guard (TERM-13).
//!
//! A console has no process groups, and ConPTY reports neither which program reads it nor how.
//! Each process stands for a group of its own, and the program in front of a shell is the newest
//! of its descendants: what the shell started last and waits for.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::MB_OK;

/// The console hosts ConPTY starts beside a shell, which are never the program in front.
const CONSOLE_HOSTS: &[&str] = &["conhost", "openconsole"];

/// The user's language and region as a locale identifier. Windows programs don't read `LANG`,
/// and those that do, such as Git's, take the UTF-8 fallback.
pub fn locale_identifier() -> String {
    String::new()
}

/// The executable name of `pid`, without `.exe`.
pub fn process_name(pid: i32) -> Option<String> {
    let process = Process::open(pid)?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: the buffer and its length outlive the call, which writes at most `len` units.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    Some(path.file_stem()?.to_string_lossy().into_owned())
}

/// The current working directory of another process is in its own memory, which Windows doesn't
/// offer to read: the session keeps what the shell last reported instead.
pub fn process_cwd(_pid: i32) -> Option<PathBuf> {
    None
}

/// When this process started: the moment of launch, which the performance targets count from
/// (PERF-01, PERF-02).
pub fn process_started() -> Option<SystemTime> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    // SAFETY: the four times outlive the call, and the pseudo handle needs no closing.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    system_time(created)
}

/// The shell under a terminal's first process: the program itself.
pub fn shell_pid(child: i32) -> i32 {
    child
}

/// The process group of `pid`: on Windows, every process is a group of its own.
pub fn process_group(pid: i32) -> Option<i32> {
    (pid > 0).then_some(pid)
}

/// Plays the system alert sound.
pub fn beep() {
    // SAFETY: MessageBeep only plays a sound.
    let _ = unsafe { MessageBeep(MB_OK) };
}

/// Windows has no quit that bypasses the app's own menu and windows, which ask before closing
/// anything that runs: there is nothing to guard, and quitting asks first all the same.
pub fn install_quit_guard(_allow: impl Fn() -> bool + 'static) -> bool {
    true
}

/// The program in front of the shell `shell`: its newest descendant other than a console host,
/// else the shell itself, or `None` once the shell has gone.
pub fn foreground_process(shell: u32) -> Option<i32> {
    let processes = snapshot()?;
    if !processes.iter().any(|process| process.pid == shell) {
        return None;
    }
    let mut children: HashMap<u32, Vec<&Entry>> = HashMap::new();
    for process in &processes {
        if process.pid != process.parent {
            children.entry(process.parent).or_default().push(process);
        }
    }
    // Down the tree, the newest child at each level, as a shell runs one program at a time and a
    // program the one it started last.
    let mut front = shell;
    while let Some(next) = children.get(&front).and_then(|kids| {
        kids.iter()
            .filter(|kid| !CONSOLE_HOSTS.contains(&kid.name.as_str()))
            .max_by_key(|kid| started(kid.pid))
    }) {
        front = next.pid;
    }
    i32::try_from(front).ok()
}

/// A process in a snapshot of all of them.
struct Entry {
    pid: u32,
    parent: u32,
    /// The executable's name in lower case, without `.exe`.
    name: String,
}

fn snapshot() -> Option<Vec<Entry>> {
    // SAFETY: the snapshot is closed once, below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry` outlives each call, and says how big it is.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while more {
        let len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
        found.push(Entry {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: name.strip_suffix(".exe").unwrap_or(&name).to_owned(),
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    // SAFETY: the snapshot was opened above.
    let _ = unsafe { CloseHandle(snapshot) };
    Some(found)
}

/// When `pid` started, or the earliest time for a process that can't be asked.
fn started(pid: u32) -> SystemTime {
    let time = || -> Option<SystemTime> {
        let process = Process::open(pid as i32)?;
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        // SAFETY: the four times outlive the call, and the handle is open.
        unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) }
            .ok()?;
        system_time(created)
    };
    time().unwrap_or(UNIX_EPOCH)
}

/// A FILETIME, in 100 ns since 1601, as a `SystemTime`.
fn system_time(time: FILETIME) -> Option<SystemTime> {
    const SINCE_1601: u64 = 11_644_473_600;
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let since = Duration::from_nanos(ticks.checked_mul(100)?)
        .checked_sub(Duration::from_secs(SINCE_1601))?;
    Some(UNIX_EPOCH + since)
}

/// A process opened to ask about it, closed when dropped.
struct Process(HANDLE);

impl Process {
    fn open(pid: i32) -> Option<Self> {
        let pid = u32::try_from(pid).ok().filter(|&pid| pid > 0)?;
        // SAFETY: the handle is closed once, when dropped.
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .ok()
            .map(Self)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `open` and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_own_name_and_start() {
        let pid = std::process::id() as i32;
        assert!(process_name(pid).is_some());
        let started = process_started().unwrap();
        assert!(started <= SystemTime::now());
        assert_eq!(process_name(i32::MAX), None);
    }

    #[test]
    fn the_newest_descendant_is_in_front() {
        let own = std::process::id();
        assert_eq!(
            foreground_process(own),
            Some(own as i32),
            "nothing started yet"
        );
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "ping", "-n", "5", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let front = foreground_process(own).unwrap();
        assert_ne!(front, own as i32);
        let name = process_name(front).map(|name| name.to_lowercase());
        assert_eq!(name.as_deref(), Some("ping"));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(foreground_process(u32::MAX), None);
    }
}
