//! Thin platform layer: the only place that talks to the OS directly (POR-02).
//!
//! One module per software interface of SRS §3.3. Callers get plain Rust types; nothing outside
//! this module touches Objective-C, CoreFoundation or libc process APIs.

pub mod appearance;
pub mod clipboard;
pub mod fonts;
pub mod fs;
pub mod keyboard;
pub mod manpages;
pub mod open;
pub mod paths;
pub mod process;
mod shell;

pub use shell::{
    account_shell, available_shells, home_dir, login_shell, random_token, spawn_pty, Command,
    PtySpec, ShellCommand,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    beep, foreground_pgid, install_quit_guard, line_editing, locale_identifier, process_cwd,
    process_group, process_name, shell_pid,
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

    pub fn beep() {}

    pub fn install_quit_guard(_allow: impl Fn() -> bool + 'static) -> bool {
        false
    }
}
#[cfg(not(target_os = "macos"))]
pub use fallback::{
    beep, foreground_pgid, install_quit_guard, line_editing, locale_identifier, process_cwd,
    process_group, process_name, shell_pid,
};
