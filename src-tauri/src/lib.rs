mod command_line;
mod copy_mode;
mod directories;
mod editor;
#[cfg(any(test, fuzzing))]
pub mod fuzz;
mod keymap;
mod manpage;
mod menu;
mod perf;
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
use tauri::{Emitter, Listener, Manager, RunEvent, WindowEvent};

use session::Sessions;
use settings::SettingsStore;
use state::StateStore;
use windows::Windows;

/// What starting up has left to do once the first windows are open: done when the first page
/// asks for what it needs to start (`window_init`), so that the window and its first frame need
/// not wait for it (PERF-01), or after two seconds at the latest.
pub struct PendingSetup(std::sync::Mutex<Option<std::path::PathBuf>>);

/// Finishes starting up, if that is still to do. On the main thread.
pub fn finish_setup_once(app: &tauri::AppHandle) {
    let pending = app.state::<PendingSetup>().0.lock().unwrap().take();
    if let Some(settings_path) = pending {
        finish_setup(app, settings_path);
    }
}

fn finish_setup(app: &tauri::AppHandle, settings_path: std::path::PathBuf) {
    // The keyboard layout, for Option-as-Meta (TERM-12).
    let handle = app.clone();
    let layout = platform::keyboard::watch(move |layout| {
        handle
            .state::<Windows>()
            .set_keyboard_layout(layout.clone());
        let _ = handle.emit("keyboard-layout-changed", layout);
    });
    app.state::<Windows>().set_keyboard_layout(layout);

    if let Err(err) = menu::install(app) {
        eprintln!("The menu couldn’t be built: {err}");
    }

    // Every way of quitting asks first while programs run (TERM-13).
    let handle = app.clone();
    if !platform::install_quit_guard(move || windows::allow_quit(&handle)) {
        eprintln!("Quitting won’t ask first: the quit guard couldn’t be installed.");
    }

    // Edits to the settings file apply at once (SET-02).
    let handle = app.clone();
    if let Err(err) = platform::fs::watch_file(settings_path, move || {
        handle.state::<SettingsStore>().reload(&handle)
    }) {
        eprintln!("Edits to the settings file will apply at the next launch: {err}");
    }

    perf::watch_main_thread(app);
    perf::mark("setup-finished");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // First, so that no panic goes unreported (REL-05).
    platform::reports::install(platform::paths::logs_dir());
    perf::mark("main");
    // The settings file comes first: the splash screen, the menu and history all depend on it.
    let settings_path = platform::paths::config_dir().join("settings.toml");
    let settings = SettingsStore::load(settings_path.clone());
    perf::mark("settings");
    let app = tauri::Builder::default()
        // The app's own menu replaces it once the first window is open.
        .enable_macos_default_menu(false)
        .manage(Sessions::default())
        .manage(settings)
        .manage(Windows::default())
        .manage(command_line::completion::Commands::default())
        .manage(command_line::completion::ManPages::default())
        .setup(move |app| {
            perf::mark("setup");
            let data = app.path().app_data_dir()?;
            app.manage(StateStore::load(data.join("state.json")));
            // Commands run from the smart command line go to its history (SCL-10), which keeps
            // as many as the settings say (SCL-47). Every window hears when it changes (SCL-40).
            let handle = app.handle().clone();
            let history = command_line::history::History::open(
                data.join("history.jsonl"),
                app.state::<SettingsStore>().get().history_size,
                Box::new(move || {
                    let _ = handle.emit("history-changed", ());
                }),
            );
            app.manage(history.clone());
            let resized = history.clone();
            app.listen_any("settings-changed", move |event| {
                let settings = serde_json::from_str::<serde_json::Value>(event.payload());
                if let Some(size) = settings.ok().and_then(|s| s["historySize"].as_u64()) {
                    resized.resize(usize::try_from(size).unwrap_or(usize::MAX));
                }
            });
            app.manage(session::CommandLog(std::sync::Arc::new(
                move |text, cwd| history.record(text, cwd),
            )));

            // Every component follows the settings, wherever they changed (ARC-06): the menu and
            // its shortcuts, the windows' appearance, and running sessions.
            let store = app.state::<SettingsStore>();
            store.subscribe(menu::settings_changed);
            store.subscribe(|app, change| {
                if change.appearance {
                    windows::apply_appearance(app);
                }
            });
            // Secure Keyboard Entry (SEC-07), changed on the main thread, where it is held.
            store.subscribe(|app, change| {
                let on = change.after.secure_keyboard_entry;
                if change.before.secure_keyboard_entry != on {
                    let _ = app.run_on_main_thread(move || platform::secure_input::set(on));
                }
            });
            store.subscribe(|app, change| {
                let (before, after) = (change.before, change.after);
                if before.scrollback_lines != after.scrollback_lines
                    || before.allow_clipboard_writes != after.allow_clipboard_writes
                {
                    app.state::<Sessions>()
                        .set_options(after.scrollback_lines, after.allow_clipboard_writes);
                }
            });

            // The smart command line's shell integration (A-02). Without it, shells start plain.
            app.manage(shell::Installed::start(data.join("shell-integration")));
            menu::manage(app.handle());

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
            // Held only while Twominal is in front, which it follows from here (SEC-07).
            platform::secure_input::set(app.state::<SettingsStore>().get().secure_keyboard_entry);
            platform::secure_input::watch();

            // Reopen the windows of the last quit (TERM-18), or one new window (TERM-01), as soon
            // as they can be drawn; the rest of starting up waits (PERF-01).
            let saved = app.state::<StateStore>().saved_windows();
            // Twominal's windows have their own tabs, not macOS's (USA-02); before any opens,
            // so windows reopened together stay apart.
            platform::window::disallow_native_tabs();
            perf::mark("open-windows");
            windows::open_at_launch(app.handle(), saved)?;
            perf::mark("setup-done");
            app.manage(PendingSetup(std::sync::Mutex::new(Some(settings_path))));
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let app = handle.clone();
                let _ = handle.run_on_main_thread(move || finish_setup_once(&app));
            });
            Ok(())
        })
        .on_menu_event(menu::handle)
        .on_window_event(|window, event| match event {
            WindowEvent::Focused(true) => {
                window.state::<Windows>().set_focused(window.label());
                // A new window is focused as it opens: Merge All Windows follows (USA-02).
                menu::windows_changed(window.app_handle(), None);
                menu::full_screen_changed(
                    window.app_handle(),
                    window.is_fullscreen().unwrap_or(false),
                );
            }
            // Full screen comes and goes with a resize: Enter or Exit Full Screen follows.
            WindowEvent::Resized(_) if window.is_focused().unwrap_or(false) => {
                menu::full_screen_changed(
                    window.app_handle(),
                    window.is_fullscreen().unwrap_or(false),
                );
                // macOS leaves the window itself first responder once full screen comes or
                // goes, so keys would reach nothing until a click: they go to the page again
                // (USA-01). The page is first responder anyway at any other resize.
                if windows::is_terminal(window.label()) {
                    if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                        let _ = AsRef::<tauri::Webview>::as_ref(&webview).set_focus();
                    }
                }
            }
            WindowEvent::Focused(false) | WindowEvent::Destroyed
                if window.label() == windows::SETTINGS =>
            {
                // Left or closed while recording a shortcut: Quit, Hide and the rest act again.
                menu::keymap_restore(window.app_handle());
            }
            WindowEvent::Destroyed => {
                window.state::<Sessions>().close_window(window.label());
                window.state::<Windows>().forget(window.label());
                menu::windows_changed(window.app_handle(), Some(window.label()));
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
            services::clipboard_read_text,
            services::clipboard_write_text,
            services::fonts_monospaced,
            services::shells_list,
            services::report_failure,
            services::report_reveal,
            perf::perf_record,
            command_line::command_line_suggest,
            command_line::command_line_complete,
            command_line::command_line_expand,
            command_line::command_line_run,
            command_line::shortcuts::command_line_edit,
            command_line::shortcuts::command_line_manual,
            command_line::shortcuts::command_line_describe,
            command_line::shortcuts::command_line_list,
            command_line::shortcuts::command_line_directory,
            command_line::highlight::command_line_highlight,
            command_line::command_line_history_step,
            command_line::command_line_history_search,
            command_line::command_line_history_delete,
            command_line::command_line_history_clear,
            command_line::history_import_offer,
            command_line::history_import,
            command_line::history_import_declined,
            session::session_spawn,
            session::session_attach,
            session::session_input,
            session::session_command_line,
            session::session_report,
            session::session_paste,
            session::session_resize,
            session::session_scroll,
            session::session_set_visible,
            session::session_frame_shown,
            session::session_focus,
            session::session_select,
            session::session_select_extend,
            session::session_select_clear,
            session::session_select_all,
            session::session_copy,
            session::session_copy_mode,
            session::session_find,
            session::session_find_step,
            session::session_find_close,
            session::session_link_at,
            session::session_open_link,
            session::session_busy_program,
            session::session_close,
            menu::menu_sync_tab,
            menu::menu_key,
            menu::keymap_recording,
            settings::settings_state,
            settings::settings_set,
            settings::settings_restore_defaults,
            settings::settings_dismiss_problems,
            settings::settings_open_file,
            settings::settings_reveal_file,
            settings::settings_export,
            settings::settings_import,
            settings::settings_replace,
            settings::settings_set_shell,
            settings::keymap_bind,
            state::tour_mark_seen,
            windows::window_init,
            windows::window_open,
            windows::settings_open,
            windows::window_tabs_changed,
            windows::tab_move,
            windows::tab_drag_over,
            windows::tab_drag_end,
            windows::app_quit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    perf::mark("built");
    app.run(|app, event| match event {
        // Like other Mac apps, keep running when the last window closes.
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        RunEvent::Exit => {
            platform::secure_input::release();
            // Usually saved already, when the quit was allowed.
            windows::save_for_relaunch(app);
            // Commands still on their way to the history file are saved first (REL-03).
            if let Some(history) = app.try_state::<command_line::history::History>() {
                history.flush(std::time::Duration::from_secs(1));
            }
        }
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
