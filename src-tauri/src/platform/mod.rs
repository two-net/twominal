//! Thin platform layer: the only place that talks to the OS directly (POR-02).
//!
//! One module per software interface of SRS §3.3. Callers get plain Rust types; nothing outside
//! this module touches Objective-C, CoreFoundation or libc process APIs.

pub mod appearance;
pub mod clipboard;
pub mod fonts;
pub mod fs;
pub mod manpages;
pub mod open;
pub mod paths;
mod shell;

pub use shell::{home_dir, spawn_pty, Launch, PtySpec};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{foreground_pgid, locale_identifier, process_cwd, process_name};

#[cfg(not(target_os = "macos"))]
mod fallback {
    use std::os::fd::RawFd;
    use std::path::PathBuf;

    pub fn foreground_pgid(_fd: RawFd) -> Option<i32> {
        None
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
}
#[cfg(not(target_os = "macos"))]
pub use fallback::{foreground_pgid, locale_identifier, process_cwd, process_name};
