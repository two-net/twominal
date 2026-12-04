//! Settings and Theme: the single source of truth for options and for how the app looks
//! (ARC-06).
//!
//! Values live in memory with the Appendix C defaults. Reading and watching the settings file
//! (SET-02) comes with the Settings work; components already subscribe to `settings-changed`.
//! Until then, dialogs set what the Settings window will: the font, and abbreviations (SCL-52).
//! The OS appearance arrives from the platform layer (SI-03, SI-04) and is resolved here, with the
//! Theme setting (THM-01), into the effective appearance that every window applies, published as
//! `appearance-changed`. Its colours come from `theme`.

use std::collections::BTreeMap;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::platform::appearance::OsAppearance;
use crate::theme::Palette;
pub use crate::theme::{Contrast, Theme};

#[derive(Clone, Debug, PartialEq, Serialize)]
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
    /// How much moves (ANI-05).
    pub animations: AnimationSetting,
    /// The cursor glides to its new position, under Full motion only (ANI-07).
    pub smooth_cursor: bool,
    /// Colours that replace the theme's, by token (THM-09). Set in the settings file (#18).
    pub colors: ColorOverrides,
    /// The terminal's font (FNT-01).
    pub font: FontSettings,
    /// The smart command line edits commands at the prompt (SCL-06). Turned off, new shells
    /// start without integration and every tab is a plain terminal.
    pub smart_command_line: bool,
    /// The most rows of candidates the completion menu shows at once (SCL-36). Chosen in the
    /// settings file (#18).
    pub completion_menu_rows: usize,
    /// How many commands the history keeps (SCL-47). Chosen in the settings file (#18).
    pub history_size: usize,
    /// Words the smart command line expands as they are typed (SCL-50). Set in the
    /// Abbreviations dialog until the settings file arrives (#18).
    pub abbreviations: Vec<Abbreviation>,
    /// Standard or Vim keys edit the command line (VIM-01). Vim is opt-in (A-05).
    pub command_line_editing: CommandLineEditing,
    /// The Vim mode each new prompt starts in (VIM-02). Chosen in the settings file (#18).
    pub vim_start_mode: VimStartMode,
    /// Where Vim mode's yank, delete and put keep text (VIM-07). Chosen in the settings file
    /// (#18).
    pub vim_clipboard: VimClipboard,
    /// Two keys that, typed one after the other in Insert mode, go to Normal mode, such as `jk`
    /// (VIM-09); empty for none. Chosen in the settings file (#18), which keeps only two
    /// printable characters that aren't blanks.
    pub vim_escape_keys: String,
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
            animations: AnimationSetting::System,
            smooth_cursor: false,
            colors: ColorOverrides::default(),
            font: FontSettings::default(),
            smart_command_line: true,
            completion_menu_rows: 10,
            history_size: 50_000,
            abbreviations: Vec::new(),
            command_line_editing: CommandLineEditing::Standard,
            vim_start_mode: VimStartMode::Insert,
            vim_clipboard: VimClipboard::System,
            vim_escape_keys: String::new(),
        }
    }
}

/// The font the terminal draws text in, and how (FNT-01, FNT-04, FNT-05, FNT-08). Every window
/// applies a change at once (FNT-12).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FontSettings {
    /// An installed monospaced family, or the bundled one (FNT-02).
    pub family: String,
    /// In points, before each window's zoom (TERM-15).
    pub size: u8,
    /// Each cell's height as a multiple of the font size.
    pub line_height: f32,
    /// Draw the font's ligatures (FNT-04).
    pub ligatures: bool,
    /// Draw a ligature's characters separately while the cursor is on one of them (FNT-08).
    pub split_ligatures_at_cursor: bool,
    /// OpenType features turned on or off by tag, e.g. `ss01` (FNT-05). Set in the dialog's
    /// advanced field or the settings file (#18).
    pub features: BTreeMap<String, bool>,
}

impl FontSettings {
    /// The font bundled with the app (FNT-02), which every window can always load.
    pub const BUNDLED: &'static str = "Cascadia Code";
    /// Font sizes users may choose, in points (USA-06).
    pub const SIZES: std::ops::RangeInclusive<u8> = 8..=72;
    /// Line heights users may choose.
    pub const LINE_HEIGHTS: std::ops::RangeInclusive<f32> = 1.0..=2.0;

    /// The same settings with every value made valid: an empty family becomes the bundled one,
    /// numbers are kept in range, and feature tags that aren't four printable ASCII characters
    /// are dropped.
    pub fn sanitized(mut self) -> Self {
        let family = self.family.trim();
        self.family = if family.is_empty() {
            Self::BUNDLED.into()
        } else {
            family.into()
        };
        self.size = self.size.clamp(*Self::SIZES.start(), *Self::SIZES.end());
        self.line_height = if self.line_height.is_finite() {
            let clamped = self
                .line_height
                .clamp(*Self::LINE_HEIGHTS.start(), *Self::LINE_HEIGHTS.end());
            (clamped * 20.0).round() / 20.0
        } else {
            Self::default().line_height
        };
        self.features
            .retain(|tag, _| tag.len() == 4 && tag.bytes().all(|b| (0x20..=0x7e).contains(&b)));
        self
    }
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            family: Self::BUNDLED.into(),
            size: 13,
            line_height: 1.2,
            ligatures: true,
            split_ligatures_at_cursor: true,
            features: BTreeMap::new(),
        }
    }
}

/// An abbreviation (SCL-50): typing `name` and then Space or ↩ puts `expansion` in its place,
/// where a command goes, or anywhere when `anywhere` is set. The completion menu shows
/// `description` (SCL-52).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Abbreviation {
    pub name: String,
    pub expansion: String,
    pub description: String,
    pub anywhere: bool,
}

impl Abbreviation {
    /// Whether `name` can name an abbreviation: one word of letters, digits and `_.+,:@%-`, not
    /// starting with `-`. Nothing in it is special to a shell, so it is typed as it reads, and it
    /// can't be taken for an option. The Abbreviations dialog checks the same (abbreviations.js).
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "_.+,:@%-".contains(c))
    }
}

/// `abbreviations` with every one made valid: fields trimmed, the expansion and description
/// without control characters but tab and newline, and those without a valid name or an
/// expansion dropped. Of several with the same name, the first is kept.
pub fn sanitize_abbreviations(abbreviations: Vec<Abbreviation>) -> Vec<Abbreviation> {
    let mut names = std::collections::HashSet::new();
    abbreviations
        .into_iter()
        .map(|abbreviation| Abbreviation {
            name: abbreviation.name.trim().to_owned(),
            expansion: crate::shell::clean(abbreviation.expansion.trim()),
            description: crate::shell::clean(abbreviation.description.trim()),
            anywhere: abbreviation.anywhere,
        })
        .filter(|abbreviation| {
            Abbreviation::valid_name(&abbreviation.name)
                && !abbreviation.expansion.is_empty()
                && names.insert(abbreviation.name.clone())
        })
        .collect()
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

/// The Animations setting (ANI-05).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AnimationSetting {
    /// Full, or Reduced while the OS's Reduce Motion is on.
    System,
    Full,
    Reduced,
    Off,
}

impl AnimationSetting {
    /// The effective motion, given whether the OS asks for reduced motion.
    pub fn motion(self, reduce_motion: bool) -> Motion {
        match self {
            Self::System if reduce_motion => Motion::Reduced,
            Self::System | Self::Full => Motion::Full,
            Self::Reduced => Motion::Reduced,
            Self::Off => Motion::Off,
        }
    }
}

/// The Command-line editing setting (VIM-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandLineEditing {
    /// The fish-style keys of §4.6.7.
    Standard,
    /// Modal editing with Vim's keys (Appendix B).
    Vim,
}

/// The mode Vim mode starts each prompt in (VIM-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VimStartMode {
    Insert,
    #[allow(dead_code)] // Chosen in the settings file (#18).
    Normal,
}

/// Where Vim mode's yank, delete and put keep text (VIM-07).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VimClipboard {
    /// The system clipboard, shared with other apps.
    System,
    /// Twominal's own register, shared by the window's tabs.
    #[allow(dead_code)] // Chosen in the settings file (#18).
    Registers,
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
    /// Short fades instead of movement and scaling.
    Reduced,
    /// No animation at all.
    Off,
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
    /// OS's Increase Contrast (THM-08). The Animations setting, else the OS's Reduce Motion,
    /// picks the motion (ANI-05).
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
            motion: settings.animations.motion(os.reduce_motion),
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

    /// The abbreviations (SCL-50), without copying the other settings, for the lookups made as
    /// the user types.
    pub fn abbreviations(&self) -> Vec<Abbreviation> {
        self.settings.read().unwrap().abbreviations.clone()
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

/// Sets the terminal's font (FNT-01) from the Font dialog. Invalid values are corrected rather
/// than refused, so the dialog never gets stuck; every window applies the result (FNT-12).
#[tauri::command]
pub fn settings_set_font(app: AppHandle, store: State<'_, SettingsStore>, font: FontSettings) {
    store.update(&app, |settings| settings.font = font.sanitized());
}

/// Sets the abbreviations (SCL-50) from the Abbreviations dialog, which stands in for the
/// Settings window until it exists (SCL-52, #18). Invalid ones are dropped rather than refused,
/// as the dialog has already pointed them out.
#[tauri::command]
pub fn settings_set_abbreviations(
    app: AppHandle,
    store: State<'_, SettingsStore>,
    abbreviations: Vec<Abbreviation>,
) {
    store.update(&app, |settings| {
        settings.abbreviations = sanitize_abbreviations(abbreviations)
    });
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
    fn the_animations_setting_overrides_reduce_motion_unless_system() {
        for (setting, normal, reduce) in [
            (AnimationSetting::System, Motion::Full, Motion::Reduced),
            (AnimationSetting::Full, Motion::Full, Motion::Full),
            (AnimationSetting::Reduced, Motion::Reduced, Motion::Reduced),
            (AnimationSetting::Off, Motion::Off, Motion::Off),
        ] {
            let settings = Settings {
                animations: setting,
                ..Settings::default()
            };
            for (reduce_motion, motion) in [(false, normal), (true, reduce)] {
                let os = OsAppearance {
                    reduce_motion,
                    ..OsAppearance::default()
                };
                assert_eq!(
                    Appearance::resolve(&settings, os).motion,
                    motion,
                    "{setting:?}, Reduce Motion {reduce_motion}"
                );
            }
        }
        let off = Appearance::resolve(
            &Settings {
                animations: AnimationSetting::Off,
                ..Settings::default()
            },
            OsAppearance::default(),
        );
        assert_eq!(serde_json::to_value(&off).unwrap()["motion"], "off");
        assert!(off.init_script().contains(r#"root.dataset.motion = "off""#));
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
        assert_eq!(settings["animations"], "system");
        assert_eq!(settings["smoothCursor"], false);
        assert_eq!(settings["smartCommandLine"], true);
        assert_eq!(settings["completionMenuRows"], 10);
        assert_eq!(settings["historySize"], 50_000);
        assert_eq!(settings["abbreviations"], serde_json::json!([]));
        assert_eq!(settings["commandLineEditing"], "standard");
        assert_eq!(settings["vimStartMode"], "insert");
        assert_eq!(settings["vimClipboard"], "system");
        assert_eq!(settings["vimEscapeKeys"], "");
        let font = &settings["font"];
        assert_eq!(font["family"], "Cascadia Code");
        assert_eq!(font["size"], 13);
        assert!((font["lineHeight"].as_f64().unwrap() - 1.2).abs() < 1e-6);
        assert_eq!(font["ligatures"], true);
        assert_eq!(font["splitLigaturesAtCursor"], true);
        assert_eq!(font["features"], serde_json::json!({}));
    }

    #[test]
    fn font_settings_are_made_valid() {
        let font = FontSettings {
            family: "  Menlo ".into(),
            size: 200,
            line_height: 1.234,
            features: BTreeMap::from([
                ("ss01".to_string(), true),
                ("calt".to_string(), false),
                ("toolong".to_string(), true),
                ("ab".to_string(), true),
                ("é123".to_string(), true),
            ]),
            ..FontSettings::default()
        }
        .sanitized();
        assert_eq!(font.family, "Menlo");
        assert_eq!(font.size, 72);
        assert!((font.line_height - 1.25).abs() < 1e-6);
        assert_eq!(
            font.features.keys().collect::<Vec<_>>(),
            ["calt", "ss01"],
            "only four-character ASCII tags"
        );

        let font = FontSettings {
            family: " ".into(),
            size: 0,
            line_height: f32::NAN,
            ..FontSettings::default()
        }
        .sanitized();
        assert_eq!(font.family, FontSettings::BUNDLED);
        assert_eq!(font.size, 8);
        assert_eq!(font.line_height, 1.2);
        let small = FontSettings {
            line_height: 0.5,
            ..FontSettings::default()
        };
        assert_eq!(small.sanitized().line_height, 1.0);
    }

    #[test]
    fn font_settings_read_what_the_dialog_sends() {
        let font: FontSettings = serde_json::from_value(serde_json::json!({
            "family": "Menlo",
            "size": 15,
            "lineHeight": 1.5,
            "ligatures": false,
        }))
        .unwrap();
        assert_eq!(font.family, "Menlo");
        assert_eq!(font.size, 15);
        assert_eq!(font.line_height, 1.5);
        assert!(!font.ligatures);
        assert!(
            font.split_ligatures_at_cursor,
            "missing fields keep defaults"
        );
    }

    #[test]
    fn abbreviations_are_made_valid() {
        let given: Vec<Abbreviation> = serde_json::from_value(serde_json::json!([
            { "name": " gco ", "expansion": " git checkout ", "description": "Switch\u{7} branches" },
            { "name": "gco", "expansion": "git commit" },
            { "name": "L", "expansion": "| less", "anywhere": true },
            { "name": "é.2", "expansion": "x" },
            { "name": "-x", "expansion": "y" },
            { "name": "g co", "expansion": "y" },
            { "name": "g$", "expansion": "y" },
            { "name": "empty", "expansion": "  " },
            { "name": "", "expansion": "y" },
        ]))
        .unwrap();
        let kept = sanitize_abbreviations(given);
        let summary: Vec<(&str, &str, &str, bool)> = kept
            .iter()
            .map(|a| {
                (
                    a.name.as_str(),
                    a.expansion.as_str(),
                    a.description.as_str(),
                    a.anywhere,
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("gco", "git checkout", "Switch branches", false),
                ("L", "| less", "", true),
                ("é.2", "x", "", false),
            ],
            "the first of a name is kept; bad names and empty expansions go"
        );
        assert_eq!(
            serde_json::to_value(&kept[1]).unwrap(),
            serde_json::json!({ "name": "L", "expansion": "| less", "description": "", "anywhere": true })
        );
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
