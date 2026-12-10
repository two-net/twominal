//! Thin platform layer: the only place that talks to the OS directly (POR-02).
//!
//! One module per software interface of SRS §3.3. Callers get plain Rust types; nothing outside
//! this module touches Objective-C, GTK, Win32, libc or file descriptors, or has code for one OS.
//! Each function answers on macOS, Linux and Windows alike, or does nothing where the OS has no
//! such thing, as Linux and Windows have no Secure Keyboard Entry.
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

pub use pty::{terminal_closed, wake_pipe, Spawned, Tty, Wake, Waker};
pub use shell::{
    account_shell, available_shells, home_dir, login_shell, random_token, spawn_pty, Command,
    PtySpec, ShellCommand, SHELL_EXAMPLE,
};

/// Whether the keyboard has a key for apps' shortcuts apart from the terminal's: ⌘ on a Mac.
/// Elsewhere Ctrl is both, so the app's shortcuts take Ctrl with Shift, and Ctrl alone goes to
/// the terminal, as in other terminals there.
pub const COMMAND_KEY: bool = cfg!(target_os = "macos");

/// Whether the app runs on with no window open, as Mac apps do. Elsewhere closing the last
/// window quits it.
pub const RUNS_WITHOUT_WINDOWS: bool = cfg!(target_os = "macos");

/// Whether a page at `scheme://host` is one of the app's own. The webview serves them at
/// `tauri://localhost`, except WebView2 on Windows, which serves them at `http://tauri.localhost`,
/// a name it answers itself. Elsewhere that name would reach whatever listens on this computer,
/// so it is only the app's on Windows.
pub fn is_app_page(scheme: &str, host: Option<&str>) -> bool {
    if cfg!(target_os = "windows") {
        matches!(scheme, "http" | "https") && host == Some("tauri.localhost")
    } else {
        scheme == "tauri" && host == Some("localhost")
    }
}

/// A variable of Twominal's own environment, which programs started from it inherit.
pub fn env_var(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
compile_error!("Twominal runs on macOS, Linux and Windows.");

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::process_group;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    beep, install_quit_guard, locale_identifier, process_cwd, process_name, process_started,
    shell_pid,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{
    beep, install_quit_guard, locale_identifier, process_cwd, process_name, process_started,
    shell_pid,
};

#[cfg(target_os = "windows")]
mod win32;
#[cfg(target_os = "windows")]
pub use win32::{
    beep, install_quit_guard, locale_identifier, process_cwd, process_group, process_name,
    process_started, shell_pid,
};
