//! Settings and Theme: the single source of truth for options and for how the app looks
//! (ARC-06).
//!
//! Values live in memory with the Appendix C defaults. Reading and watching the settings file
//! (SET-02) comes with the Settings work; components already subscribe to `settings-changed`.
//! The OS appearance arrives from the platform layer (SI-03, SI-04) and is resolved here, with the
//! Theme setting (THM-01), into the effective appearance that every window applies, published as
//! `appearance-changed`. Its colours come from `theme`.

use std::collections::BTreeMap;
use std::sync::RwLock;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::platform::appearance::OsAppearance;
use crate::theme::Palette;
pub use crate::theme::{Contrast, Theme};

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
    /// Dark, Light, or follow the OS (THM-01).
    pub theme: ThemeSetting,
    /// Colours that replace the theme's, by token (THM-09). Set in the settings file (#18).
    pub colors: ColorOverrides,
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
            theme: ThemeSetting::System,
            colors: ColorOverrides::default(),
        }
    }
}

/// The Theme setting (THM-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeSetting {
    /// Dark or Light as the OS is, switching when it does (THM-02).
    System,
    Dark,
    Light,
}

impl ThemeSetting {
    /// The theme this setting forces, if any.
    pub fn forced(self) -> Option<Theme> {
        match self {
            Self::System => None,
            Self::Dark => Some(Theme::Dark),
            Self::Light => Some(Theme::Light),
        }
    }
}

/// Colour overrides for each theme, token name → `#rrggbb` or `#rrggbbaa` (THM-09). They are kept
/// apart because a colour chosen for one theme seldom suits the other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ColorOverrides {
    pub dark: BTreeMap<String, String>,
    pub light: BTreeMap<String, String>,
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
pub enum Motion {
    Full,
    Reduced,
}

/// How every window looks right now. The frontend sets the first three as `data-*` attributes on
/// its root element and each colour as a custom property (`--term-bg`, …); styles follow them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub theme: Theme,
    pub motion: Motion,
    pub contrast: Contrast,
    pub colors: Palette,
}

impl Appearance {
    /// The Theme setting, else the OS, picks the theme (THM-01, THM-02). Contrast follows the
    /// OS's Increase Contrast (THM-08). Until the Animations setting exists (ANI-05), motion
    /// follows Reduce Motion.
    pub fn resolve(settings: &Settings, os: OsAppearance) -> Self {
        let theme =
            settings
                .theme
                .forced()
                .unwrap_or(if os.dark { Theme::Dark } else { Theme::Light });
        let contrast = if os.increase_contrast {
            Contrast::More
        } else {
            Contrast::Normal
        };
        let overrides = match theme {
            Theme::Dark => &settings.colors.dark,
            Theme::Light => &settings.colors.light,
        };
        Self {
            theme,
            motion: if os.reduce_motion {
                Motion::Reduced
            } else {
                Motion::Full
            },
            contrast,
            colors: Palette::new(theme, contrast, overrides),
        }
    }

    pub fn dark(&self) -> bool {
        self.theme == Theme::Dark
    }

    /// Script that applies the appearance before a page draws anything, so a new window never
    /// flashes the wrong theme. It sets what `applyAppearance` in appearance.js sets.
    pub fn init_script(&self) -> String {
        let colors = serde_json::to_string(&self.colors).unwrap_or_else(|_| "{}".into());
        format!(
            "(root => {{ root.dataset.theme = {theme:?}; root.dataset.motion = {motion:?}; \
             root.dataset.contrast = {contrast:?}; \
             for (const [name, value] of Object.entries({colors})) \
             root.style.setProperty(`--${{name}}`, value); }})(document.documentElement);",
            theme = name(self.theme),
            motion = name(self.motion),
            contrast = name(self.contrast),
        )
    }

    /// The terminal background, painted behind the page before it loads and behind the title
    /// bar.
    pub fn background(&self) -> (u8, u8, u8) {
        let color = self.colors.get("term-bg");
        (color.r, color.g, color.b)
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

    /// Applies `change` and tells every window about the new settings, and about the new
    /// appearance if they changed it.
    pub fn update(&self, app: &AppHandle, change: impl FnOnce(&mut Settings)) -> Settings {
        let before = self.appearance();
        let settings = {
            let mut settings = self.settings.write().unwrap();
            change(&mut settings);
            settings.clone()
        };
        let _ = app.emit("settings-changed", &settings);
        self.publish_appearance(app, before);
        settings
    }

    /// The effective appearance.
    pub fn appearance(&self) -> Appearance {
        let settings = self.settings.read().unwrap();
        Appearance::resolve(&settings, *self.os.read().unwrap())
    }

    /// Records the OS appearance and tells every window's page when the effective one changes.
    /// Returns whether it changed.
    pub fn set_os_appearance(&self, app: &AppHandle, os: OsAppearance) -> bool {
        let before = self.appearance();
        *self.os.write().unwrap() = os;
        self.publish_appearance(app, before)
    }

    /// Publishes the effective appearance if it differs from `before`; returns whether it did.
    fn publish_appearance(&self, app: &AppHandle, before: Appearance) -> bool {
        let after = self.appearance();
        let changed = after != before;
        if changed {
            let _ = app.emit("appearance-changed", after);
        }
        changed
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
        let settings = Settings::default();
        let os = OsAppearance {
            dark: true,
            reduce_motion: false,
            increase_contrast: true,
        };
        let dark = Appearance::resolve(&settings, os);
        assert_eq!(
            (dark.theme, dark.motion, dark.contrast),
            (Theme::Dark, Motion::Full, Contrast::More)
        );
        assert_eq!(
            dark.colors,
            Palette::new(Theme::Dark, Contrast::More, &BTreeMap::new())
        );
        let light = Appearance::resolve(
            &settings,
            OsAppearance {
                reduce_motion: true,
                ..OsAppearance::default()
            },
        );
        assert_eq!(
            (light.theme, light.motion, light.contrast),
            (Theme::Light, Motion::Reduced, Contrast::Normal)
        );
        assert_eq!(light.background(), (0xf6, 0xf7, 0xf9));
    }

    #[test]
    fn a_chosen_theme_holds_whatever_the_os_does() {
        for (setting, theme) in [
            (ThemeSetting::Dark, Theme::Dark),
            (ThemeSetting::Light, Theme::Light),
        ] {
            let settings = Settings {
                theme: setting,
                ..Settings::default()
            };
            for dark in [true, false] {
                let os = OsAppearance {
                    dark,
                    increase_contrast: true,
                    ..OsAppearance::default()
                };
                let appearance = Appearance::resolve(&settings, os);
                assert_eq!(appearance.theme, theme);
                assert_eq!(appearance.contrast, Contrast::More, "still the OS's");
            }
        }
    }

    #[test]
    fn colour_overrides_apply_to_their_own_theme() {
        let mut settings = Settings::default();
        settings
            .colors
            .dark
            .insert("term-bg".into(), "#000000".into());
        let dark = Appearance::resolve(
            &settings,
            OsAppearance {
                dark: true,
                ..OsAppearance::default()
            },
        );
        assert_eq!(dark.background(), (0, 0, 0));
        let light = Appearance::resolve(&settings, OsAppearance::default());
        assert_eq!(light.background(), (0xf6, 0xf7, 0xf9));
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
        assert_eq!(settings["theme"], "system");
    }

    #[test]
    fn init_script_sets_the_same_names_the_frontend_receives() {
        let appearance = Appearance::resolve(
            &Settings::default(),
            OsAppearance {
                dark: true,
                ..OsAppearance::default()
            },
        );
        let json = serde_json::to_value(&appearance).unwrap();
        assert_eq!(json["theme"], "dark");
        assert_eq!(json["motion"], "full");
        assert_eq!(json["contrast"], "normal");
        assert_eq!(json["colors"]["term-bg"], "#16181d");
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
        assert!(script.contains(r##""term-bg":"#16181d""##), "{script}");
        assert!(
            script.contains("root.style.setProperty(`--${name}`, value)"),
            "{script}"
        );
    }
}
