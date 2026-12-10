//! macOS process queries for window titles (UI-03) and close confirmations (TERM-13), whether
//! the shell waits at its prompt (SPL-03), when the app was launched (PERF-01), the user's locale
//! (SI-02), the system beep (TERM-16) and the quit guard (TERM-13).

use std::cell::RefCell;
use std::ffi::{c_void, CStr};
use std::mem;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::NSApplication;
use objc2_foundation::NSLocale;

/// The user's language and region as a locale identifier, e.g. `en_GB` or `zh-Hans_CN`.
pub fn locale_identifier() -> String {
    NSLocale::currentLocale().localeIdentifier().to_string()
}

/// The foreground process group of the terminal whose master side is `fd`.
pub fn foreground_pgid(fd: RawFd) -> Option<i32> {
    let pgid = unsafe { libc::tcgetpgrp(fd) };
    (pgid > 0).then_some(pgid)
}

/// Whether a line editor is reading the terminal whose master side is `fd`: canonical mode is
/// off, as zsh's ZLE, readline and fish leave it while they wait at a prompt. The master side
/// reports the terminal's own settings.
pub fn line_editing(fd: RawFd) -> bool {
    let mut termios: libc::termios = unsafe { mem::zeroed() };
    unsafe { libc::tcgetattr(fd, &mut termios) == 0 && termios.c_lflag & libc::ICANON == 0 }
}

/// Whether a program reads a line the terminal doesn't echo, such as a password (SEC-03): echo
/// off with canonical mode on, as sudo, ssh and `read -s` leave it. Line editors at a prompt
/// turn off echo too, but read key by key, with canonical mode off.
pub fn hidden_input(fd: RawFd) -> bool {
    let mut termios: libc::termios = unsafe { mem::zeroed() };
    unsafe {
        libc::tcgetattr(fd, &mut termios) == 0
            && termios.c_lflag & libc::ICANON != 0
            && termios.c_lflag & libc::ECHO == 0
    }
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
    let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let pid = std::process::id() as libc::c_int;
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info`, which outlives the call.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    };
    if written != size {
        return None;
    }
    let micros = u32::try_from(info.pbi_start_tvusec).ok()?;
    Some(UNIX_EPOCH + Duration::new(info.pbi_start_tvsec, micros * 1_000))
}

fn name_of(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    let len = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast::<c_void>(), buf.len() as u32) };
    if len <= 0 {
        // Processes of other users, such as `login` and `sudo`, which run as root, refuse their
        // name; their executable's path is still readable.
        return executable_name(pid);
    }
    let name = String::from_utf8_lossy(&buf[..len as usize]);
    // Login shells run as `-zsh`.
    Some(name.trim_start_matches('-').to_owned()).filter(|name| !name.is_empty())
}

/// The file name of `pid`'s executable.
fn executable_name(pid: i32) -> Option<String> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len =
        unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast::<c_void>(), buf.len() as u32) };
    if len <= 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&buf[..len as usize]).into_owned());
    Some(path.file_name()?.to_string_lossy().into_owned())
}

fn cwd_of(pid: i32) -> Option<PathBuf> {
    let mut info: libc::proc_vnodepathinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // `vip_path` is a NUL-terminated MAXPATHLEN buffer split into 32-byte chunks.
    let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
    let path = path.to_str().ok()?;
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn group_member(pgid: i32) -> Option<i32> {
    list_pids(|buffer, size| unsafe { libc::proc_listpgrppids(pgid, buffer, size) })
        .into_iter()
        .find(|&pid| pid != pgid)
}

/// The direct children of `pid`.
fn child_pids(pid: i32) -> Vec<i32> {
    list_pids(|buffer, size| unsafe { libc::proc_listchildpids(pid, buffer, size) })
}

/// Runs a libproc listing into a zeroed buffer and returns the pids it wrote. The listings
/// disagree on whether they return a count or a byte size, so the buffer itself is read.
fn list_pids(list: impl FnOnce(*mut c_void, libc::c_int) -> libc::c_int) -> Vec<i32> {
    let mut pids = [0 as libc::pid_t; 64];
    let result = list(
        pids.as_mut_ptr().cast::<c_void>(),
        mem::size_of_val(&pids) as libc::c_int,
    );
    if result < 0 {
        return Vec::new();
    }
    pids.into_iter().filter(|&pid| pid > 0).collect()
}

/// The shell under a terminal's first process. macOS starts it through `login`, which runs the
/// shell as its child; anything else is the shell itself.
pub fn shell_pid(child: i32) -> i32 {
    if name_of(child).as_deref() == Some("login") {
        child_pids(child).into_iter().min().unwrap_or(child)
    } else {
        child
    }
}

/// The process group of `pid`.
pub fn process_group(pid: i32) -> Option<i32> {
    let pgid = unsafe { libc::getpgid(pid) };
    (pgid > 0).then_some(pgid)
}

/// Plays the system alert sound.
pub fn beep() {
    objc2_app_kit::NSBeep();
}

thread_local! {
    /// Decides whether the app may quit. Main thread only, like AppKit's delegate calls.
    static QUIT_GUARD: RefCell<Option<Box<dyn Fn() -> bool>>> = const { RefCell::new(None) };
}

/// `-[NSApplicationDelegate applicationShouldTerminate:]`.
extern "C-unwind" fn should_terminate(
    _this: *mut AnyObject,
    _cmd: Sel,
    _sender: *mut AnyObject,
) -> usize {
    const TERMINATE_CANCEL: usize = 0;
    const TERMINATE_NOW: usize = 1;
    let quit = QUIT_GUARD.with(|guard| guard.borrow().as_ref().is_none_or(|allow| allow()));
    if quit {
        TERMINATE_NOW
    } else {
        TERMINATE_CANCEL
    }
}

/// Asks `allow` before the app quits by any route: the Quit menu item, the Dock, or logging
/// out. When it returns false the quit is cancelled; the caller quits later by other means, such
/// as `AppHandle::exit`, which does not ask again.
///
/// The windowing library's app delegate does not implement `applicationShouldTerminate:`, so
/// the method is added to its class. Returns false if that was not possible.
/// Must be called on the main thread, after the windowing library set up the app; elsewhere it
/// does nothing and returns false.
pub fn install_quit_guard(allow: impl Fn() -> bool + 'static) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    QUIT_GUARD.with(|guard| *guard.borrow_mut() = Some(Box::new(allow)));
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else {
        return false;
    };
    let object: &AnyObject = (*delegate).as_ref();
    let class: *const AnyClass = object.class();
    // SAFETY: the function has the signature of the selector, described by the type encoding
    // (`NSUInteger` result, receiver, selector, sender). Adding a method fails, rather than
    // replacing anything, if the class already has one.
    unsafe {
        let imp: Imp = mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        objc2::ffi::class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        )
        .as_bool()
    }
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
    fn processes_of_other_users_have_names() {
        // launchd runs as root, like `login` above every shell.
        assert_eq!(process_name(1).as_deref(), Some("launchd"));
    }

    #[test]
    fn line_editing_follows_canonical_mode() {
        let (mut master, mut slave) = (0, 0);
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        assert!(!line_editing(master), "a new terminal is canonical");
        let mut termios: libc::termios = unsafe { mem::zeroed() };
        unsafe {
            assert_eq!(libc::tcgetattr(slave, &mut termios), 0);
            termios.c_lflag &= !(libc::ICANON | libc::ECHO);
            assert_eq!(libc::tcsetattr(slave, libc::TCSANOW, &termios), 0);
        }
        assert!(line_editing(master));
        unsafe {
            libc::close(slave);
            libc::close(master);
        }
        assert!(!line_editing(-1), "a closed descriptor reads nothing");
    }

    #[test]
    fn hidden_input_is_a_line_read_without_echo() {
        let (mut master, mut slave) = (0, 0);
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        let set = |off: libc::tcflag_t, on: libc::tcflag_t| {
            let mut termios: libc::termios = unsafe { mem::zeroed() };
            unsafe {
                assert_eq!(libc::tcgetattr(slave, &mut termios), 0);
                termios.c_lflag &= !off;
                termios.c_lflag |= on;
                assert_eq!(libc::tcsetattr(slave, libc::TCSANOW, &termios), 0);
            }
        };
        assert!(!hidden_input(master), "a new terminal echoes");
        // As sudo and ssh read a password (SEC-03).
        set(libc::ECHO, libc::ICANON);
        assert!(hidden_input(master));
        // As a line editor waits at a prompt.
        set(libc::ICANON, 0);
        assert!(!hidden_input(master));
        set(0, libc::ICANON | libc::ECHO);
        assert!(!hidden_input(master));
        unsafe {
            libc::close(slave);
            libc::close(master);
        }
        assert!(!hidden_input(-1));
    }

    #[test]
    fn unknown_process_has_no_name() {
        assert_eq!(process_name(i32::MAX), None);
    }

    #[test]
    fn lists_children_and_groups() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let own = std::process::id() as i32;
        assert!(child_pids(own).contains(&pid), "{:?}", child_pids(own));
        assert_eq!(
            process_group(pid),
            process_group(own),
            "children share the group"
        );
        assert!(group_member(process_group(own).unwrap()).is_some());
        assert_eq!(shell_pid(pid), pid, "only login has a shell under it");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
