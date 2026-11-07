//! Settings and Theme: the single source of truth for options and for how the app looks
//! (ARC-06).
//!
//! Values live in memory with the Appendix C defaults. Reading and watching the settings file
//! (SET-02) comes with the Settings work; components already subscribe to `settings-changed`.
//! The OS appearance arrives from the platform layer (SI-03, SI-04) and is resolved here into the
//! effective appearance that every window applies, published as `appearance-changed`.

use std::collections::BTreeMap;
use std::sync::RwLock;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::platform::appearance::OsAppearance;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Show the tab bar even with a single tab (UI-02).
    pub always_show_tab_bar: bool,
    /// Scrollback length in lines (TERM-07).
    pub scrollback_lines: usize,
    /// Absolute path of a shell to run instead of the account's login shell (SI-01).
    pub shell: Option<String>,
    /// Programs may write the clipboard (OSC 52). They can never read it (SEC-05).
    pub allow_clipboard_writes: bool,
    /// Shortcut overrides: action id → accelerator, `""` to unbind (SET-05).
    pub keymap: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            always_show_tab_bar: false,
            scrollback_lines: 10_000,
            shell: None,
            allow_clipboard_writes: true,
            keymap: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Motion {
    Full,
    Reduced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Contrast {
    Normal,
    More,
}

/// How every window looks right now. The frontend sets these as `data-*` attributes on its root
/// element and styles follow them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub theme: Theme,
    pub motion: Motion,
    pub contrast: Contrast,
}

impl Appearance {
    /// Until the Theme (THM-01) and Animations (ANI-05) settings exist, both are System: the OS
    /// decides.
    pub fn resolve(os: OsAppearance) -> Self {
        Self {
            theme: if os.dark { Theme::Dark } else { Theme::Light },
            motion: if os.reduce_motion {
                Motion::Reduced
            } else {
                Motion::Full
            },
            contrast: if os.increase_contrast {
                Contrast::More
            } else {
                Contrast::Normal
            },
        }
    }

    /// Script that applies the appearance before a page draws anything, so a new window never
    /// flashes the wrong theme.
    pub fn init_script(self) -> String {
        format!(
            "(root => {{ root.dataset.theme = {theme:?}; root.dataset.motion = {motion:?}; \
             root.dataset.contrast = {contrast:?}; }})(document.documentElement);",
            theme = name(self.theme),
            motion = name(self.motion),
            contrast = name(self.contrast),
        )
    }

    /// The terminal background, `--term-bg` in styles.css, painted before the page loads.
    pub fn background(self) -> (u8, u8, u8) {
        match self.theme {
            Theme::Dark => (0x16, 0x18, 0x1d),
            Theme::Light => (0xf6, 0xf7, 0xf9),
        }
    }
}

/// The serialized name of a unit enum variant, e.g. `"dark"`.
fn name(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

#[derive(Default)]
pub struct SettingsStore {
    settings: RwLock<Settings>,
    os: RwLock<OsAppearance>,
}

impl SettingsStore {
    pub fn get(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// Applies `change` and tells every window about the new settings.
    pub fn update(&self, app: &AppHandle, change: impl FnOnce(&mut Settings)) -> Settings {
        let settings = {
            let mut settings = self.settings.write().unwrap();
            change(&mut settings);
            settings.clone()
        };
        let _ = app.emit("settings-changed", &settings);
        settings
    }

    /// The effective appearance.
    pub fn appearance(&self) -> Appearance {
        Appearance::resolve(*self.os.read().unwrap())
    }

    /// Records the OS appearance and tells every window's page when the effective one changes.
    /// Returns whether it changed.
    pub fn set_os_appearance(&self, app: &AppHandle, os: OsAppearance) -> bool {
        let before = self.appearance();
        *self.os.write().unwrap() = os;
        let after = self.appearance();
        if after != before {
            let _ = app.emit("appearance-changed", after);
        }
        after != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_theme_and_motion_follow_the_os() {
        let os = OsAppearance {
            dark: true,
            reduce_motion: false,
            increase_contrast: true,
        };
        assert_eq!(
            Appearance::resolve(os),
            Appearance {
                theme: Theme::Dark,
                motion: Motion::Full,
                contrast: Contrast::More,
            }
        );
        let light = Appearance::resolve(OsAppearance {
            reduce_motion: true,
            ..OsAppearance::default()
        });
        assert_eq!(
            (light.theme, light.motion, light.contrast),
            (Theme::Light, Motion::Reduced, Contrast::Normal)
        );
    }

    #[test]
    fn init_script_sets_the_same_names_the_frontend_receives() {
        let appearance = Appearance::resolve(OsAppearance {
            dark: true,
            ..OsAppearance::default()
        });
        assert_eq!(
            serde_json::to_value(appearance).unwrap(),
            serde_json::json!({ "theme": "dark", "motion": "full", "contrast": "normal" })
        );
        let script = appearance.init_script();
        assert!(
            script.contains(r#"root.dataset.theme = "dark""#),
            "{script}"
        );
        assert!(
            script.contains(r#"root.dataset.motion = "full""#),
            "{script}"
        );
        assert!(
            script.contains(r#"root.dataset.contrast = "normal""#),
            "{script}"
        );
    }
}
