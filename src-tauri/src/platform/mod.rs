//! Thin platform layer: the only place that talks to the OS directly (POR-02).
//!
//! One module per software interface of SRS §3.3. Callers get plain Rust types; nothing outside
//! this module touches Objective-C, CoreFoundation or libc process APIs.
//!
//! The interface (ARC-01): pseudo-terminals and shells (`spawn_pty`, `login_shell`,
//! `available_shells`, `home_dir`, `random_token`, and the process queries such as
//! `foreground_pgid`, `process_name` and `process_cwd`); files, processes and their locations
//! (`fs`, `process`, `paths`, `env_var`, `manpages`); and the desktop (`appearance`, `clipboard`,
//! `dialogs`, `fonts`, `keyboard`, `open`, `screen`, `secure_input`, `window`, `beep`,
//! `install_quit_guard`). `reports` writes what `TWOMINAL_PERF` asks for.

pub mod appearance;
pub mod clipboard;
pub mod dialogs;
pub mod fonts;
pub mod fs;
pub mod keyboard;
pub mod manpages;
pub mod open;
pub mod paths;
pub mod process;
pub mod reports;
pub mod screen;
pub mod secure_input;
mod shell;
pub mod window;

pub use shell::{
    account_shell, available_shells, home_dir, login_shell, random_token, spawn_pty, Command,
    PtySpec, ShellCommand,
};

/// A pseudo-terminal's master side, as the Session reads and writes it.
pub type PtyFile = std::fs::File;

/// A variable of Twominal's own environment, which programs started from it inherit.
pub fn env_var(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

/// Makes reads of `fd` return `WouldBlock` rather than wait.
pub fn set_nonblocking(fd: std::os::fd::RawFd) -> std::io::Result<()> {
    // SAFETY: fcntl only reads and sets the descriptor's status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Whether a write to a pseudo-terminal's master side failed because no program has the terminal
/// open any more.
pub fn terminal_closed(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(libc::EIO)
}

/// Waits until `fd` is readable, for at most `limit`. Whether it is.
pub fn wait_readable(fd: std::os::fd::RawFd, limit: std::time::Duration) -> bool {
    let mut pending = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = limit.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: poll reads and writes only the one pollfd, which outlives the call.
    unsafe { libc::poll(&mut pending, 1, ms) > 0 }
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    beep, foreground_pgid, hidden_input, install_quit_guard, line_editing, locale_identifier,
    process_cwd, process_group, process_name, process_started, shell_pid,
};

#[cfg(not(target_os = "macos"))]
mod fallback {
    use std::os::fd::RawFd;
    use std::path::PathBuf;

    pub fn foreground_pgid(_fd: RawFd) -> Option<i32> {
        None
    }

    pub fn line_editing(_fd: RawFd) -> bool {
        false
    }

    pub fn hidden_input(_fd: RawFd) -> bool {
        false
    }

    pub fn process_name(_pid: i32) -> Option<String> {
        None
    }

    pub fn process_cwd(_pid: i32) -> Option<PathBuf> {
        None
    }

    pub fn locale_identifier() -> String {
        String::new()
    }

    pub fn shell_pid(child: i32) -> i32 {
        child
    }

    pub fn process_group(_pid: i32) -> Option<i32> {
        None
    }

    pub fn process_started() -> Option<std::time::SystemTime> {
        None
    }

    pub fn beep() {}

    pub fn install_quit_guard(_allow: impl Fn() -> bool + 'static) -> bool {
        false
    }
}
#[cfg(not(target_os = "macos"))]
pub use fallback::{
    beep, foreground_pgid, hidden_input, install_quit_guard, line_editing, locale_identifier,
    process_cwd, process_group, process_name, process_started, shell_pid,
};
