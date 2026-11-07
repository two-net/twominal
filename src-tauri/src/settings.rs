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
use tauri::{AppHandle, Emitter, State};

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
    /// What each Option key does (TERM-12). Default: left Meta, right Character (Q-02).
    pub left_option_key: OptionKey,
    pub right_option_key: OptionKey,
    /// Close the tab when its shell exits, or keep it showing the exit status (TERM-14).
    pub when_shell_exits: ShellExit,
    /// Flash the terminal on a bell (TERM-16).
    pub visual_bell: bool,
    /// Play the system alert sound on a bell (TERM-16).
    pub bell_sound: bool,
    /// Show the splash screen when the app starts (SPL-07). Chosen in the settings file (#18).
    pub show_splash: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            always_show_tab_bar: false,
            scrollback_lines: 10_000,
            shell: None,
            allow_clipboard_writes: true,
            keymap: BTreeMap::new(),
            left_option_key: OptionKey::Meta,
            right_option_key: OptionKey::Character,
            when_shell_exits: ShellExit::Close,
            visual_bell: true,
            bell_sound: false,
            show_splash: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OptionKey {
    /// Types special characters and accents, as in other macOS apps.
    Character,
    /// Sends Alt combinations (ESC plus the key) to programs.
    Meta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellExit {
    Close,
    #[allow(dead_code)] // Chosen in the settings file (#18).
    Keep,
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

/// Sets the shell new tabs run, or `None` for the account's login shell (SI-01). Chosen when the
/// shell won't start (SPL-09); kept for this run until the settings file arrives (#18). Whether
/// the shell runs is checked when a session starts, which reports why it can't.
#[tauri::command]
pub fn settings_set_shell(
    app: AppHandle,
    store: State<'_, SettingsStore>,
    shell: Option<String>,
) -> Result<(), String> {
    if let Some(shell) = &shell {
        if !std::path::Path::new(shell).is_absolute() {
            return Err(format!("The shell {shell} isn’t an absolute path."));
        }
    }
    store.update(&app, |settings| settings.shell = shell);
    Ok(())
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
    fn defaults_follow_appendix_c() {
        let settings = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(settings["scrollbackLines"], 10_000);
        assert_eq!(settings["leftOptionKey"], "meta");
        assert_eq!(settings["rightOptionKey"], "character");
        assert_eq!(settings["whenShellExits"], "close");
        assert_eq!(settings["visualBell"], true);
        assert_eq!(settings["bellSound"], false);
        assert_eq!(settings["showSplash"], true);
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
