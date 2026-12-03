mod command_line;
mod editor;
mod keymap;
mod manpage;
mod menu;
mod platform;
mod services;
mod session;
mod settings;
mod shell;
mod state;
mod term_core;
mod theme;
mod title;
mod windows;

use tauri::webview::PageLoadEvent;
use tauri::{Emitter, Manager, RunEvent, WindowEvent};

use session::Sessions;
use settings::SettingsStore;
use state::StateStore;
use windows::Windows;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(Sessions::default())
        .manage(SettingsStore::default())
        .manage(Windows::default())
        .manage(command_line::completion::Commands::default())
        .manage(command_line::completion::ManPages::default())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            app.manage(StateStore::load(data.join("state.json")));
            // Commands run from the smart command line go to its history (SCL-10).
            let history = command_line::history::History::open(data.join("history.jsonl"));
            app.manage(history.clone());
            app.manage(session::CommandLog(std::sync::Arc::new(
                move |text, cwd| history.record(text, cwd),
            )));

            // The smart command line's shell integration (A-02). Without it, shells start plain.
            let scripts = shell::Scripts::install(data.join("shell-integration"))
                .map_err(|err| eprintln!("The shell integration couldn’t be installed: {err}"))
                .ok();
            app.manage(shell::Installed(scripts.map(std::sync::Arc::new)));

            // Setup runs on the main thread, where the OS appearance can be read and watched.
            let handle = app.handle().clone();
            let os = platform::appearance::watch(move |os| {
                if handle
                    .state::<SettingsStore>()
                    .set_os_appearance(&handle, os)
                {
                    windows::apply_appearance(&handle);
                }
            });
            app.state::<SettingsStore>()
                .set_os_appearance(app.handle(), os);

            // The keyboard layout, for Option-as-Meta (TERM-12).
            let handle = app.handle().clone();
            let layout = platform::keyboard::watch(move |layout| {
                handle
                    .state::<Windows>()
                    .set_keyboard_layout(layout.clone());
                let _ = handle.emit("keyboard-layout-changed", layout);
            });
            app.state::<Windows>().set_keyboard_layout(layout);

            // Every way of quitting asks first while programs run (TERM-13).
            let handle = app.handle().clone();
            if !platform::install_quit_guard(move || windows::allow_quit(&handle)) {
                eprintln!("Quitting won’t ask first: the quit guard couldn’t be installed.");
            }

            menu::install(app.handle())?;
            // Reopen the windows of the last quit (TERM-18), or one new window (TERM-01).
            let saved = app.state::<StateStore>().saved_windows();
            windows::open_at_launch(app.handle(), saved)?;
            Ok(())
        })
        .on_menu_event(menu::handle)
        .on_window_event(|window, event| match event {
            WindowEvent::Focused(true) => window.state::<Windows>().set_focused(window.label()),
            WindowEvent::Destroyed => {
                window.state::<Sessions>().close_window(window.label());
                window.state::<Windows>().forget(window.label());
            }
            _ => {}
        })
        .on_page_load(|webview, payload| {
            // A reload starts the page over with no tabs, so its old shells would be orphaned.
            if payload.event() == PageLoadEvent::Started {
                webview.state::<Sessions>().close_window(webview.label());
            }
        })
        .invoke_handler(tauri::generate_handler![
            services::bell_sound,
            services::clipboard_write_text,
            services::fonts_monospaced,
            services::open_external,
            services::shells_list,
            command_line::command_line_suggest,
            command_line::command_line_complete,
            command_line::highlight::command_line_highlight,
            session::session_spawn,
            session::session_input,
            session::session_command_line,
            session::session_report,
            session::session_paste,
            session::session_resize,
            session::session_scroll,
            session::session_set_visible,
            session::session_focus,
            session::session_select,
            session::session_select_extend,
            session::session_select_clear,
            session::session_select_all,
            session::session_copy,
            session::session_find,
            session::session_find_step,
            session::session_find_close,
            session::session_link_at,
            session::session_busy_program,
            session::session_close,
            menu::menu_sync_tab,
            settings::settings_set_shell,
            settings::settings_set_font,
            state::tour_mark_seen,
            windows::window_init,
            windows::window_open,
            windows::window_tabs_changed,
            windows::app_quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            // Like other Mac apps, keep running when the last window closes.
            RunEvent::ExitRequested {
                code: None, api, ..
            } => api.prevent_exit(),
            // Usually saved already, when the quit was allowed.
            RunEvent::Exit => windows::save_for_relaunch(app),
            #[cfg(target_os = "macos")]
            RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => {
                let _ = windows::open(app, None);
            }
            _ => {}
        });
}
