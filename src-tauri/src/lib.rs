//! Twominal: the six components of SRS §6 and the thin platform layer, one folder each
//! (ARC-01). README.md's Architecture section maps them; `architecture.rs` keeps them so.

mod app;
#[cfg(test)]
mod architecture;
mod command_line;
#[cfg(any(test, fuzzing))]
pub mod fuzz;
mod perf;
mod platform;
mod session;
mod settings;
mod term_core;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    app::run()
}
