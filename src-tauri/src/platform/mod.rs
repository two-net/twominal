//! Thin platform layer: the only place that talks to the OS directly (POR-02).
//!
//! One module per software interface of SRS §3.3. Callers get plain Rust types; nothing outside
//! this module touches Objective-C, CoreFoundation, libc or file descriptors, or has code for one
//! OS. Each function with macOS code has a stand-in for other systems, which does nothing.
//!
//! The interface (ARC-01): pseudo-terminals and shells (`spawn_pty`, which gives a `Spawned`
//! with the terminal's `Tty`; `wake_pipe`; `login_shell`, `available_shells`, `home_dir`,
//! `random_token`, and the process queries such as `process_name` and `process_cwd`); files,
//! processes and their locations (`fs`, `process`, `paths`, `env_var`, `manpages`); and the
//! desktop (`appearance`, `clipboard`, `dialogs`, `fonts`, `keyboard`, `open`, `screen`,
//! `secure_input`, `window`, `beep`, `install_quit_guard`), which takes a window as its
//! `window::WindowHandle`. `reports` writes what `TWOMINAL_PERF` asks for.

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
mod pty;
pub mod reports;
pub mod screen;
pub mod secure_input;
mod shell;
pub mod window;

pub use pty::{terminal_closed, wake_pipe, PtyFile, Spawned, Tty, Wake, Waker};
pub use shell::{
    account_shell, available_shells, home_dir, login_shell, random_token, spawn_pty, Command,
    PtySpec, ShellCommand,
};

/// A variable of Twominal's own environment, which programs started from it inherit.
pub fn env_var(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::{foreground_pgid, hidden_input, line_editing};
#[cfg(target_os = "macos")]
pub use macos::{
    beep, install_quit_guard, locale_identifier, process_cwd, process_group, process_name,
    process_started, shell_pid,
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
use fallback::{foreground_pgid, hidden_input, line_editing};
#[cfg(not(target_os = "macos"))]
pub use fallback::{
    beep, install_quit_guard, locale_identifier, process_cwd, process_group, process_name,
    process_started, shell_pid,
};
