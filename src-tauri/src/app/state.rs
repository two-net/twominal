//! App state that is not a setting: whether the welcome tour was shown (UI-07), whether
//! importing the shell's history was offered (SCL-46), and where the next launch opens its
//! window (TERM-18).

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::platform::fs::write_private_atomic;

/// Bump when the tour's content changes enough to show it again.
pub const TOUR_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppState {
    pub tour_version_seen: u32,
    /// The user answered the offer to import their zsh and bash history, or there was nothing
    /// to import.
    pub history_import_offered: bool,
    /// Where the front window was when the app last quit, if one was open.
    pub window_frame: Option<WindowFrame>,
}

/// A window's position and inner size, in logical points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub struct StateStore {
    path: PathBuf,
    state: Mutex<AppState>,
    /// The tour is offered to one window per launch only.
    tour_offered: AtomicBool,
    /// So is importing the shell's history.
    import_offered: AtomicBool,
}

impl StateStore {
    /// Loads the state file. A missing or unreadable file means a first launch.
    pub fn load(path: PathBuf) -> Self {
        // Its folder holds the history too, and both are the user's alone (SEC-02).
        crate::platform::fs::keep_private(&path);
        if let Some(dir) = path.parent() {
            crate::platform::fs::keep_private(dir);
        }
        let state = crate::platform::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            state: Mutex::new(state),
            tour_offered: AtomicBool::new(false),
            import_offered: AtomicBool::new(false),
        }
    }

    /// Whether this window should offer to import the shell's history: it was never answered,
    /// and no other window of this launch has offered it.
    pub fn take_import_offer(&self) -> bool {
        !self.state.lock().unwrap().history_import_offered
            && !self.import_offered.swap(true, Ordering::Relaxed)
    }

    /// The offer is answered, or there is nothing to offer: it isn't made again.
    pub fn mark_import_offered(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.history_import_offered = true;
        self.save(&state)
    }

    /// Whether this window should show the tour: it has not been seen, and no other window of
    /// this launch has been offered it.
    pub fn take_tour_pending(&self) -> bool {
        self.state.lock().unwrap().tour_version_seen < TOUR_VERSION
            && !self.tour_offered.swap(true, Ordering::Relaxed)
    }

    pub fn mark_tour_seen(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.tour_version_seen = TOUR_VERSION;
        self.save(&state)
    }

    /// Where the front window was at the last quit.
    pub fn window_frame(&self) -> Option<WindowFrame> {
        self.state.lock().unwrap().window_frame
    }

    /// Records where the front window is as the app quits.
    pub fn save_window_frame(&self, frame: Option<WindowFrame>) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.window_frame = frame;
        self.save(&state)
    }

    /// Writes atomically, readable by the owner only (SEC-02).
    fn save(&self, state: &AppState) -> io::Result<()> {
        write_private_atomic(&self.path, &serde_json::to_vec_pretty(state)?)
    }
}

#[tauri::command]
pub fn tour_mark_seen(state: State<'_, StateStore>) -> Result<(), String> {
    state.mark_tour_seen().map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twominal-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("state.json")
    }

    #[test]
    fn tour_is_pending_once_until_seen() {
        let path = temp_path("tour");
        let store = StateStore::load(path.clone());
        assert!(store.take_tour_pending());
        assert!(!store.take_tour_pending(), "only one window per launch");

        store.mark_tour_seen().unwrap();
        assert!(!StateStore::load(path).take_tour_pending());
    }

    #[cfg(unix)]
    #[test]
    fn state_file_is_private() {
        let path = temp_path("mode");
        StateStore::load(path.clone()).mark_tour_seen().unwrap();
        let mode =
            |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);

        // One that others could read, from before or by hand, is private once loaded (SEC-02).
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        StateStore::load(path.clone());
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[test]
    fn the_window_frame_survives_a_relaunch() {
        let path = temp_path("frame");
        let frame = WindowFrame {
            x: 10.0,
            y: 20.0,
            width: 800.0,
            height: 600.0,
        };
        let store = StateStore::load(path.clone());
        store.mark_tour_seen().unwrap();
        store.save_window_frame(Some(frame)).unwrap();
        let reloaded = StateStore::load(path);
        assert_eq!(reloaded.window_frame(), Some(frame));
        assert!(!reloaded.take_tour_pending(), "other state is kept");
    }

    #[test]
    fn state_from_before_the_window_frame_still_loads() {
        let path = temp_path("old");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, br#"{"tourVersionSeen": 1}"#).unwrap();
        let store = StateStore::load(path);
        assert!(store.window_frame().is_none());
        assert!(!store.take_tour_pending());
        assert!(store.take_import_offer(), "never offered before");
    }

    #[test]
    fn windows_saved_by_an_earlier_version_are_forgotten() {
        let path = temp_path("windows");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            br#"{"tourVersionSeen": 1, "windows": [{"tabCount": 2, "active": 1,
                "frame": {"x": 10, "y": 20, "width": 800, "height": 600}}]}"#,
        )
        .unwrap();
        let store = StateStore::load(path.clone());
        assert!(!store.take_tour_pending(), "other state is kept");
        store.save_window_frame(None).unwrap();
        let saved = fs::read_to_string(path).unwrap();
        assert!(!saved.contains("tabCount"), "TERM-18: {saved}");
    }

    #[test]
    fn importing_history_is_offered_once_until_answered() {
        let path = temp_path("import");
        let store = StateStore::load(path.clone());
        assert!(store.take_import_offer());
        assert!(!store.take_import_offer(), "only one window per launch");
        assert!(
            StateStore::load(path.clone()).take_import_offer(),
            "unanswered, it comes again at the next launch"
        );
        store.mark_import_offered().unwrap();
        assert!(!StateStore::load(path).take_import_offer());
    }

    #[test]
    fn corrupt_state_counts_as_first_launch() {
        let path = temp_path("corrupt");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{not json").unwrap();
        assert!(StateStore::load(path).take_tour_pending());
    }
}
