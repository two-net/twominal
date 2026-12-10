//! Settings and Theme: the single source of truth for options and for how the app looks
//! (ARC-06).
//!
//! Settings live in one TOML file in the user's configuration directory (SET-02): `file` reads
//! and writes it, and `fields` says what each setting is and takes. The store loads the file at
//! launch, writes it whenever a setting changes, whether in the Settings window, a menu or a
//! dialog, and reloads it whenever someone else edits it. Invalid values keep their defaults and
//! are named in a notice (SET-03). Components hear of every change through `settings-changed`
//! and the store's listeners.
//!
//! The OS appearance arrives from the platform layer (SI-03, SI-04) and is resolved here, with the
//! Theme setting (THM-01), into the effective appearance that every window applies, published as
//! `appearance-changed`. Its colours come from `theme`.

pub mod fields;
pub mod file;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::keymap::{self, BindError, Binding};
use crate::platform::appearance::OsAppearance;
use crate::platform::{self, dialogs::Choose, fs::write_private_atomic};
use crate::theme::Palette;
pub use crate::theme::{Contrast, Theme};
use fields::{Kind, Problem, FIELDS};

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
    /// Secure Keyboard Entry: other apps can't observe what is typed into Twominal while it is
    /// in front (SEC-07).
    pub secure_keyboard_entry: bool,
    /// Close the tab when its shell exits, or keep it showing the exit status (TERM-14).
    pub when_shell_exits: ShellExit,
    /// Flash the terminal on a bell (TERM-16).
    pub visual_bell: bool,
    /// Play the system alert sound on a bell (TERM-16).
    pub bell_sound: bool,
    /// Screen readers announce new output as it comes (USA-05).
    pub announce_output: bool,
    /// Show the splash screen when the app starts (SPL-07).
    pub show_splash: bool,
    /// Dark, Light, or follow the OS (THM-01).
    pub theme: ThemeSetting,
    /// How much moves (ANI-05).
    pub animations: AnimationSetting,
    /// The cursor glides to its new position, under Full motion only (ANI-07).
    pub smooth_cursor: bool,
    /// Colours that replace the theme's, by token (THM-09). Set in the settings file only.
    pub colors: ColorOverrides,
    /// The terminal's font (FNT-01).
    pub font: FontSettings,
    /// The smart command line edits commands at the prompt (SCL-06). Turned off, new shells
    /// start without integration and every tab is a plain terminal.
    pub smart_command_line: bool,
    /// The most rows of candidates the completion menu shows at once (SCL-36).
    pub completion_menu_rows: usize,
    /// How many commands the history keeps (SCL-47).
    pub history_size: usize,
    /// Words the smart command line expands as they are typed (SCL-50), by name.
    pub abbreviations: Vec<Abbreviation>,
    /// Standard or Vim keys edit the command line (VIM-01). Vim is opt-in (A-05).
    pub command_line_editing: CommandLineEditing,
    /// The Vim mode each new prompt starts in (VIM-02).
    pub vim_start_mode: VimStartMode,
    /// Where Vim mode's yank, delete and put keep text (VIM-07).
    pub vim_clipboard: VimClipboard,
    /// Two keys that, typed one after the other in Insert mode, go to Normal mode, such as `jk`
    /// (VIM-09); empty for none. The settings file keeps only two printable characters that
    /// aren't blanks.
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
            secure_keyboard_entry: false,
            when_shell_exits: ShellExit::Close,
            visual_bell: true,
            bell_sound: false,
            announce_output: true,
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
    /// OpenType features turned on or off by tag, e.g. `ss01` (FNT-05).
    pub features: BTreeMap<String, bool>,
}

impl FontSettings {
    /// The font bundled with the app (FNT-02), which every window can always load.
    pub const BUNDLED: &'static str = "Cascadia Code";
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandLineEditing {
    /// The fish-style keys of §4.6.7.
    Standard,
    /// Modal editing with Vim's keys (Appendix B).
    Vim,
}

/// The mode Vim mode starts each prompt in (VIM-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VimStartMode {
    Insert,
    Normal,
}

/// Where Vim mode's yank, delete and put keep text (VIM-07).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VimClipboard {
    /// The system clipboard, shared with other apps.
    System,
    /// Twominal's own register, shared by the window's tabs.
    Registers,
}

/// Colour overrides for each theme, token name → `#rrggbb` or `#rrggbbaa` (THM-09). They are kept
/// apart because a colour chosen for one theme seldom suits the other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ColorOverrides {
    pub dark: BTreeMap<String, String>,
    pub light: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OptionKey {
    /// Types special characters and accents, as in other macOS apps.
    Character,
    /// Sends Alt combinations (ESC plus the key) to programs.
    Meta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellExit {
    Close,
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

/// Whether a screen reader is running (USA-05). The terminal's input then rests empty with a
/// caret, which VoiceOver reads as a plain text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenReader {
    Off,
    On,
}

/// How every window looks right now. The frontend sets the first four as `data-*` attributes on
/// its root element and each colour as a custom property (`--term-bg`, …); styles follow them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub theme: Theme,
    pub motion: Motion,
    pub contrast: Contrast,
    pub screen_reader: ScreenReader,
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
            screen_reader: if os.screen_reader {
                ScreenReader::On
            } else {
                ScreenReader::Off
            },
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
             root.dataset.contrast = {contrast:?}; root.dataset.screenReader = {screen_reader:?}; \
             for (const [name, value] of Object.entries({colors})) \
             root.style.setProperty(`--${{name}}`, value); }})(document.documentElement);",
            theme = name(self.theme),
            motion = name(self.motion),
            contrast = name(self.contrast),
            screen_reader = name(self.screen_reader),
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

/// A change of settings, as the store's listeners hear of it.
pub struct Change<'a> {
    pub before: &'a Settings,
    pub after: &'a Settings,
    /// The effective appearance changed with it.
    pub appearance: bool,
}

type Listener = Box<dyn Fn(&AppHandle, &Change) + Send + Sync>;

/// What in the settings file wasn't valid (SET-03), and whether the user dismissed the notice
/// that names it. A new problem brings the notice back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problems {
    pub problems: Vec<Problem>,
    pub dismissed: bool,
}

#[derive(Default)]
pub struct SettingsStore {
    settings: RwLock<Settings>,
    os: RwLock<OsAppearance>,
    /// The settings file, or `None` to keep settings in memory only.
    path: Option<PathBuf>,
    /// The file's bytes as last read or written, so an edit is applied once, and the store's
    /// own writes not again. Held while the file is read or written, so changes queue up.
    file: Mutex<Option<Vec<u8>>>,
    problems: RwLock<Problems>,
    listeners: RwLock<Vec<Listener>>,
}

impl SettingsStore {
    /// Reads the settings file at `path` (SET-02). One that doesn't exist yet is made, with a
    /// comment that says what it is. A value that isn't valid keeps its default, and so does
    /// every value when the file can't be read at all: the app always starts (SET-03).
    pub fn load(path: PathBuf) -> Self {
        keep_private(&path);
        let mut problems = Vec::new();
        let (settings, bytes) = match fs::read(&path) {
            Ok(bytes) => match parse_bytes(&bytes) {
                Ok(parsed) => {
                    problems = parsed.problems;
                    (parsed.settings, Some(bytes))
                }
                Err(why) => {
                    problems.push(Problem::new(
                        "",
                        format!("{why}. Twominal uses the defaults until it’s fixed."),
                    ));
                    (Settings::default(), Some(bytes))
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Made in the background, so the first window needn't wait for it (PERF-01).
                platform::fs::create_private_in_background(path.clone(), file::HEADER.as_bytes());
                (Settings::default(), Some(file::HEADER.as_bytes().to_vec()))
            }
            Err(err) => {
                problems.push(Problem::new("", format!("couldn’t be read: {err}")));
                (Settings::default(), None)
            }
        };
        Self {
            settings: RwLock::new(settings),
            path: Some(path),
            file: Mutex::new(bytes),
            problems: RwLock::new(Problems {
                problems,
                dismissed: false,
            }),
            ..Self::default()
        }
    }

    pub fn get(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    /// The abbreviations (SCL-50), without copying the other settings, for the lookups made as
    /// the user types.
    pub fn abbreviations(&self) -> Vec<Abbreviation> {
        self.settings.read().unwrap().abbreviations.clone()
    }

    /// The settings file, if settings are kept in one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// What in the settings file wasn't valid.
    pub fn problems(&self) -> Problems {
        self.problems.read().unwrap().clone()
    }

    /// Calls `listener` after every change of settings, from wherever it came (ARC-06).
    pub fn subscribe(&self, listener: impl Fn(&AppHandle, &Change) + Send + Sync + 'static) {
        self.listeners.write().unwrap().push(Box::new(listener));
    }

    /// Applies `change`, saves what it changed in the settings file and tells everyone.
    pub fn update(&self, app: &AppHandle, change: impl FnOnce(&mut Settings)) -> Settings {
        self.change(app, &[], change)
    }

    /// Like `update`, and writes the settings of `keys` to the file even if they didn't change,
    /// so that a value the file had wrong is replaced.
    fn change(
        &self,
        app: &AppHandle,
        keys: &[&'static str],
        change: impl FnOnce(&mut Settings),
    ) -> Settings {
        let (before, after, problems) = self.apply(keys, change);
        if let Some(problems) = problems {
            self.set_problems(app, problems);
        }
        self.publish(app, &before, &after);
        after
    }

    /// `change` without telling anyone: the settings before and after, and the problems in the
    /// file as written.
    fn apply(
        &self,
        keys: &[&'static str],
        change: impl FnOnce(&mut Settings),
    ) -> (Settings, Settings, Option<Vec<Problem>>) {
        let mut file = self.file.lock().unwrap();
        let before = self.get();
        let mut after = before.clone();
        change(&mut after);
        let mut changed: Vec<&str> = FIELDS
            .iter()
            .filter(|field| field.get(&before) != field.get(&after))
            .map(|field| field.key)
            .collect();
        for key in keys {
            if !changed.contains(key) {
                changed.push(key);
            }
        }
        *self.settings.write().unwrap() = after.clone();
        let problems = self.save(&mut file, |text| file::write(text, &after, &changed));
        (before, after, problems)
    }

    /// Writes the file as `edit` makes its text, unless that is no change, and gives the
    /// problems in what was written. Nothing is written when the file isn't TOML: its error is
    /// in the problems already.
    fn save(
        &self,
        file: &mut Option<Vec<u8>>,
        edit: impl FnOnce(&str) -> Result<String, String>,
    ) -> Option<Vec<Problem>> {
        let path = self.path.as_ref()?;
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => file::HEADER.to_owned(),
            Err(err) => {
                eprintln!("Couldn’t read {}: {err}", path.display());
                return None;
            }
        };
        let written = edit(&text).ok().filter(|written| *written != text)?;
        // A link to a file kept elsewhere, as with dotfiles, stays a link.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        if let Err(err) = write_private_atomic(&target, written.as_bytes()) {
            eprintln!("Couldn’t save {}: {err}", path.display());
            return None;
        }
        let problems = file::parse(&written).map(|parsed| parsed.problems).ok();
        *file = Some(written.into_bytes());
        problems
    }

    /// Reads the settings file again, after someone else changed it. A file that isn't TOML,
    /// perhaps half way through an edit, changes nothing but the notice.
    pub fn reload(&self, app: &AppHandle) {
        match self.reread() {
            Reread::Same => {}
            Reread::Changed {
                before,
                after,
                problems,
            } => {
                self.set_problems(app, problems);
                if before != after {
                    self.publish(app, &before, &after);
                }
            }
            Reread::Broken(why) => {
                let message = format!(
                    "{why}. Twominal keeps the settings it had, and saves no changes, until it’s fixed."
                );
                self.set_problems(app, vec![Problem::new("", message)]);
            }
        }
    }

    /// `reload` without telling anyone.
    fn reread(&self) -> Reread {
        let Some(path) = &self.path else {
            return Reread::Same;
        };
        // Saved anew by an editor, or opened up by hand, the file is made private again; the
        // change of mode brings one more reread, which finds nothing to do.
        keep_private(path);
        let mut file = self.file.lock().unwrap();
        let read = || match fs::read(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            result => result,
        };
        let mut bytes = match read() {
            Ok(bytes) => bytes,
            Err(err) => {
                eprintln!("Couldn’t read {}: {err}", path.display());
                return Reread::Same;
            }
        };
        if bytes.is_empty() {
            // Some editors save by deleting the file and writing it anew.
            std::thread::sleep(std::time::Duration::from_millis(100));
            bytes = read().unwrap_or_default();
        }
        if file.as_deref() == Some(&bytes[..]) {
            return Reread::Same;
        }
        let parsed = parse_bytes(&bytes);
        *file = Some(bytes);
        match parsed {
            Ok(parsed) => {
                let before = self.get();
                *self.settings.write().unwrap() = parsed.settings.clone();
                Reread::Changed {
                    before: Box::new(before),
                    after: Box::new(parsed.settings),
                    problems: parsed.problems,
                }
            }
            Err(why) => Reread::Broken(why),
        }
    }

    /// Puts every setting of `section` back to its default, taking its table out of the file
    /// (SET-04).
    pub fn restore_defaults(&self, app: &AppHandle, section: &str) {
        let (before, after, problems) = self.restore(section);
        if let Some(problems) = problems {
            self.set_problems(app, problems);
        }
        self.publish(app, &before, &after);
    }

    /// `restore_defaults` without telling anyone.
    fn restore(&self, section: &str) -> (Settings, Settings, Option<Vec<Problem>>) {
        let mut file = self.file.lock().unwrap();
        let before = self.get();
        let mut after = before.clone();
        let defaults = Settings::default();
        for field in FIELDS.iter().filter(|field| field.section() == section) {
            field.set(&mut after, &field.get(&defaults));
        }
        *self.settings.write().unwrap() = after.clone();
        let problems = self.save(&mut file, |text| file::restore(text, section));
        (before, after, problems)
    }

    /// Replaces the settings file with `text`, as importing does (SET-06), and applies it.
    pub fn replace(&self, app: &AppHandle, text: &str) -> Result<(), String> {
        file::parse(text)?;
        let path = self
            .path
            .as_ref()
            .ok_or("Settings aren’t kept in a file.")?;
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        write_private_atomic(&target, text.as_bytes())
            .map_err(|err| format!("Couldn’t save {}: {err}", path.display()))?;
        self.reload(app);
        Ok(())
    }

    /// The settings file as it is now, or what a new one starts with.
    pub fn text(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_else(|| file::HEADER.to_owned())
    }

    fn set_problems(&self, app: &AppHandle, problems: Vec<Problem>) {
        let current = {
            let mut current = self.problems.write().unwrap();
            if current.problems == problems {
                return;
            }
            *current = Problems {
                problems,
                dismissed: false,
            };
            current.clone()
        };
        let _ = app.emit("settings-problems", current);
    }

    /// Hides the notice of problems until they change.
    pub fn dismiss_problems(&self, app: &AppHandle) {
        let current = {
            let mut current = self.problems.write().unwrap();
            current.dismissed = true;
            current.clone()
        };
        let _ = app.emit("settings-problems", current);
    }

    /// Tells every window about the new settings, and the new appearance if it changed, then
    /// every listener.
    fn publish(&self, app: &AppHandle, before: &Settings, after: &Settings) {
        let os = *self.os.read().unwrap();
        let appearance = Appearance::resolve(after, os);
        let appearance_changed = Appearance::resolve(before, os) != appearance;
        let _ = app.emit("settings-changed", after);
        if appearance_changed {
            let _ = app.emit("appearance-changed", appearance);
        }
        let change = Change {
            before,
            after,
            appearance: appearance_changed,
        };
        for listener in self.listeners.read().unwrap().iter() {
            listener(app, &change);
        }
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
        let after = self.appearance();
        let changed = after != before;
        if changed {
            let _ = app.emit("appearance-changed", after);
        }
        changed
    }
}

/// What reading the settings file again found.
enum Reread {
    /// Nothing new: the store wrote it last, or read it already.
    Same,
    Changed {
        before: Box<Settings>,
        after: Box<Settings>,
        problems: Vec<Problem>,
    },
    /// It isn't TOML, for this reason.
    Broken(String),
}

/// The settings in a file's bytes.
fn parse_bytes(bytes: &[u8]) -> Result<file::Parsed, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "it isn’t UTF-8 text".to_owned())?;
    file::parse(text)
}

/// Everything the Settings window shows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsState {
    /// The sections and their settings (SET-01), with defaults (SET-04).
    sections: Value,
    /// Every setting's value, by key.
    values: Map<String, Value>,
    problems: Problems,
    /// Where the file is, home shortened to `~`.
    path: Option<String>,
    /// The menu shortcuts and the command line's keys (SET-05).
    bindings: Vec<Binding>,
}

#[tauri::command]
pub fn settings_state(store: State<'_, SettingsStore>) -> SettingsState {
    let settings = store.get();
    SettingsState {
        sections: fields::schema(),
        values: fields::values(&settings),
        problems: store.problems(),
        path: store
            .path()
            .map(|path| platform::paths::shorten_home(path, &platform::home_dir())),
        bindings: keymap::bindings(&settings.keymap),
    }
}

/// Sets one setting, by its key in the file, from the Settings window. An invalid value is
/// refused with what is wrong, as `must be a whole number from 8 to 72`. A table keeps the
/// entries that are valid and names the others.
#[tauri::command]
pub fn settings_set(
    app: AppHandle,
    store: State<'_, SettingsStore>,
    key: String,
    value: Value,
) -> Result<(), String> {
    let field = fields::field(&key).ok_or_else(|| format!("There is no setting {key}."))?;
    let problems = field.set(&mut store.get(), &value);
    let table = matches!(field.kind, Kind::Table { .. });
    if !problems.is_empty() && !table {
        return Err(problems[0].message.clone());
    }
    store.change(&app, &[field.key], |settings| {
        field.set(settings, &value);
    });
    match problems.first() {
        Some(problem) => Err(format!("{}: {}", problem.key, problem.message)),
        None => Ok(()),
    }
}

/// Puts a section's settings back to their defaults (SET-04).
#[tauri::command]
pub fn settings_restore_defaults(app: AppHandle, store: State<'_, SettingsStore>, section: String) {
    store.restore_defaults(&app, &section);
}

/// Hides the notice of invalid settings in every window until they change.
#[tauri::command]
pub fn settings_dismiss_problems(app: AppHandle, store: State<'_, SettingsStore>) {
    store.dismiss_problems(&app);
}

/// The settings file, made if it isn't there yet.
fn settings_file(store: &SettingsStore) -> Result<PathBuf, String> {
    let path = store.path().ok_or("Settings aren’t kept in a file.")?;
    if !path.exists() {
        write_private_atomic(path, file::HEADER.as_bytes())
            .map_err(|err| format!("Couldn’t create {}: {err}", path.display()))?;
    }
    Ok(path.to_owned())
}

/// Opens the settings file in the user's text editor.
#[tauri::command]
pub fn settings_open_file(store: State<'_, SettingsStore>) -> Result<(), String> {
    platform::open::open_text_file(&settings_file(&store)?)
}

/// Shows the settings file in Finder.
#[tauri::command]
pub fn settings_reveal_file(store: State<'_, SettingsStore>) -> Result<(), String> {
    platform::open::reveal(&settings_file(&store)?)
}

/// Binds a menu action to a shortcut (SET-05): `None` restores its default and `""` unbinds it.
/// A key another menu item has is refused, naming that item, unless `replace` unbinds it.
#[tauri::command]
pub fn keymap_bind(
    app: AppHandle,
    store: State<'_, SettingsStore>,
    id: String,
    accelerator: Option<String>,
    replace: bool,
) -> Result<(), BindError> {
    let keymap = keymap::bind(&store.get().keymap, &id, accelerator.as_deref(), replace)?;
    store.change(&app, &["keyboard.shortcuts"], |settings| {
        settings.keymap = keymap
    });
    Ok(())
}

/// Shows the standard panel as a sheet on `window` and waits for the user's choice.
async fn choose(window: &WebviewWindow, what: Choose) -> Result<Option<PathBuf>, String> {
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            let Ok(ns_window) = target.ns_window() else {
                let _ = tx.try_send(None);
                return;
            };
            // SAFETY: this is the main thread, and `target` keeps the window alive.
            unsafe {
                platform::dialogs::choose(ns_window, what, move |path| {
                    let _ = tx.try_send(path);
                })
            };
        })
        .map_err(|err| err.to_string())?;
    Ok(rx.recv().await.flatten())
}

/// The settings file and its folder are the user's alone, however they came to be (SEC-02).
fn keep_private(path: &Path) {
    platform::fs::keep_private(path);
    if let Some(dir) = path.parent() {
        platform::fs::keep_private(dir);
    }
}

/// Saves a copy of the settings file where the user chooses (SET-06). Whether it was saved.
#[tauri::command]
pub async fn settings_export(
    window: WebviewWindow,
    store: State<'_, SettingsStore>,
) -> Result<bool, String> {
    let Some(path) = choose(&window, Choose::Save("Twominal Settings.toml".into())).await? else {
        return Ok(false);
    };
    write_private_atomic(&path, store.text().as_bytes())
        .map_err(|err| format!("Couldn’t save {}: {err}", path.display()))?;
    Ok(true)
}

/// A settings file the user chose to import: its name, and its text once it is known to be
/// TOML.
#[derive(Serialize)]
pub struct Import {
    name: String,
    text: String,
}

/// Asks for a settings file to import (SET-06) and reads it. Nothing changes until the window
/// confirms with `settings_replace`.
#[tauri::command]
pub async fn settings_import(window: WebviewWindow) -> Result<Option<Import>, String> {
    let Some(path) = choose(&window, Choose::Open).await? else {
        return Ok(None);
    };
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let bytes = fs::read(&path).map_err(|err| format!("Couldn’t read {name}: {err}"))?;
    let text = String::from_utf8(bytes)
        .ok()
        .filter(|text| file::parse(text).is_ok())
        .ok_or_else(|| format!("{name} isn’t a Twominal settings file."))?;
    Ok(Some(Import { name, text }))
}

/// Makes `text` the settings file and applies it, after the user confirmed an import.
#[tauri::command]
pub fn settings_replace(
    app: AppHandle,
    store: State<'_, SettingsStore>,
    text: String,
) -> Result<(), String> {
    store.replace(&app, &text)
}

/// Sets the shell new tabs run, or `None` for the account's login shell (SI-01), as chosen when
/// the shell won't start (SPL-09). Whether it runs is checked when a session starts, which
/// reports why it can't.
#[tauri::command]
pub fn settings_set_shell(
    app: AppHandle,
    store: State<'_, SettingsStore>,
    shell: Option<String>,
) -> Result<(), String> {
    if let Some(shell) = &shell {
        if !Path::new(shell).is_absolute() {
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
            screen_reader: false,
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
        assert_eq!(settings["announceOutput"], true);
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
        // Programs may write the clipboard, and never read it (SEC-05).
        assert_eq!(settings["allowClipboardWrites"], true);
        assert_eq!(settings["secureKeyboardEntry"], false);
        let font = &settings["font"];
        assert_eq!(font["family"], "Cascadia Code");
        assert_eq!(font["size"], 13);
        assert!((font["lineHeight"].as_f64().unwrap() - 1.2).abs() < 1e-6);
        assert_eq!(font["ligatures"], true);
        assert_eq!(font["splitLigaturesAtCursor"], true);
        assert_eq!(font["features"], serde_json::json!({}));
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
    fn a_running_screen_reader_reaches_every_page() {
        let off = Appearance::resolve(&Settings::default(), OsAppearance::default());
        let on = Appearance::resolve(
            &Settings::default(),
            OsAppearance {
                screen_reader: true,
                ..OsAppearance::default()
            },
        );
        assert_eq!(off.screen_reader, ScreenReader::Off);
        assert_eq!(on.screen_reader, ScreenReader::On);
        // VoiceOver starting changes the effective appearance, so the pages hear of it.
        assert_ne!(on, off);
        let script = on.init_script();
        assert!(
            script.contains(r#"root.dataset.screenReader = "on""#),
            "{script}"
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
        assert_eq!(json["screenReader"], "off");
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
        assert!(
            script.contains(r#"root.dataset.screenReader = "off""#),
            "{script}"
        );
        assert!(script.contains(r##""term-bg":"#16181d""##), "{script}");
        assert!(
            script.contains("root.style.setProperty(`--${name}`, value)"),
            "{script}"
        );
    }
    fn temp_path(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-settings-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("settings.toml")
    }

    fn keys(problems: &[Problem]) -> Vec<&str> {
        problems
            .iter()
            .map(|problem| problem.key.as_str())
            .collect()
    }

    #[test]
    fn a_first_launch_makes_a_private_file_with_only_the_header() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("first")
            .parent()
            .unwrap()
            .join("new/settings.toml");
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.get(), Settings::default());
        assert!(store.problems().problems.is_empty());
        // Written in the background, so the first window needn't wait for it (PERF-01).
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while fs::read_to_string(&path).ok().as_deref() != Some(file::HEADER)
            && std::time::Instant::now() < until
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), file::HEADER);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600, "SEC-02");
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert!(matches!(store.reread(), Reread::Same));
    }

    #[test]
    fn a_settings_file_others_could_read_is_made_private_again() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("loose");
        let dir = path.parent().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let open_up = |path: &Path, mode: u32| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        fs::write(&path, "[general]\nshow-splash = false\n").unwrap();
        open_up(&path, 0o644);
        open_up(dir, 0o755);
        let store = SettingsStore::load(path.clone());
        assert_eq!((mode(&path), mode(dir)), (0o600, 0o700), "SEC-02");

        // An editor that saves by writing a new file leaves it as its own default makes it.
        fs::remove_file(&path).unwrap();
        fs::write(&path, "[general]\nshow-splash = true\n").unwrap();
        open_up(&path, 0o644);
        assert!(matches!(store.reread(), Reread::Changed { .. }));
        assert_eq!(mode(&path), 0o600);
        // So does a change of mode alone.
        open_up(&path, 0o664);
        assert!(matches!(store.reread(), Reread::Same));
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn first_launch_needs_no_configuration() {
        // USA-03: with no settings file, themes, animation, ligatures and the smart command line
        // all work as they are.
        let path = temp_path("unconfigured")
            .parent()
            .unwrap()
            .join("none/settings.toml");
        let settings = SettingsStore::load(path).get();
        assert_eq!(settings, Settings::default());
        assert_eq!(
            settings.font.family, "Cascadia Code",
            "the bundled font (FNT-02)"
        );
        assert!(settings.font.ligatures);
        assert!(settings.smart_command_line);
        for dark in [false, true] {
            for reduce_motion in [false, true] {
                let os = OsAppearance {
                    dark,
                    reduce_motion,
                    ..OsAppearance::default()
                };
                let appearance = Appearance::resolve(&settings, os);
                assert_eq!(appearance.dark(), dark, "the theme follows the OS (THM-01)");
                let motion = if reduce_motion {
                    Motion::Reduced
                } else {
                    Motion::Full
                };
                assert_eq!(
                    appearance.motion, motion,
                    "motion follows Reduce Motion (USA-04)"
                );
            }
        }
    }

    #[test]
    fn an_invalid_settings_file_never_stops_the_launch() {
        // AT-17: the defaults stand in for what is wrong, and the problems name it.
        let path = temp_path("invalid");
        fs::write(&path, "[text]\nfont-size = 200\nfont-family = \"Menlo\"\n").unwrap();
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.get().font.size, 13);
        assert_eq!(store.get().font.family, "Menlo");
        assert_eq!(keys(&store.problems().problems), ["text.font-size"]);

        fs::write(&path, "[text\nfont-size = 14\n").unwrap();
        let broken = SettingsStore::load(path.clone());
        assert_eq!(broken.get(), Settings::default());
        let problem = &broken.problems().problems[0];
        assert_eq!(problem.key, "");
        assert!(
            problem.message.starts_with("line 1, column 6: "),
            "{problem:?}"
        );
        assert!(problem
            .message
            .ends_with("Twominal uses the defaults until it’s fixed."));

        fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
        let binary = SettingsStore::load(path);
        assert_eq!(binary.get(), Settings::default());
        assert!(binary.problems().problems[0]
            .message
            .starts_with("it isn’t UTF-8 text"));
    }

    #[test]
    fn changes_are_saved_and_a_wrong_value_replaced() {
        let path = temp_path("save");
        fs::write(&path, "# mine\n[text]\nfont-size = 200\n").unwrap();
        let store = SettingsStore::load(path.clone());

        let (_, after, problems) = store.apply(&[], |s| s.theme = ThemeSetting::Dark);
        assert_eq!(after.theme, ThemeSetting::Dark);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# mine\n[text]\nfont-size = 200\n\n[appearance]\ntheme = \"dark\"\n"
        );
        assert_eq!(keys(&problems.unwrap()), ["text.font-size"], "still wrong");
        assert!(matches!(store.reread(), Reread::Same), "its own write");

        // The window sets the size it shows, the default: the wrong value goes.
        let (_, _, problems) = store.apply(&["text.font-size"], |_| {});
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# mine\n[text]\n\n[appearance]\ntheme = \"dark\"\n"
        );
        assert_eq!(problems, Some(Vec::new()));

        let (_, _, problems) = store.apply(&[], |_| {});
        assert_eq!(problems, None, "nothing to write");
    }

    #[test]
    fn edits_made_elsewhere_are_read_once() {
        let path = temp_path("edits");
        // A file there already, so none is made in the background meanwhile, over the edit.
        fs::write(&path, file::HEADER).unwrap();
        let store = SettingsStore::load(path.clone());
        fs::write(&path, "[appearance]\ntheme = \"light\"\n").unwrap();
        let Reread::Changed {
            after, problems, ..
        } = store.reread()
        else {
            panic!("the edit wasn't read")
        };
        assert_eq!(after.theme, ThemeSetting::Light);
        assert!(problems.is_empty());
        assert!(matches!(store.reread(), Reread::Same));

        fs::write(&path, "[appearance\n").unwrap();
        assert!(matches!(store.reread(), Reread::Broken(_)));
        assert_eq!(store.get().theme, ThemeSetting::Light, "kept while broken");
        let (_, after, problems) = store.apply(&[], |s| s.font.size = 20);
        assert_eq!((after.font.size, problems), (20, None));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "[appearance\n",
            "the user's text is never overwritten"
        );

        fs::remove_file(&path).unwrap();
        let Reread::Changed { after, .. } = store.reread() else {
            panic!("the deletion wasn't read")
        };
        assert_eq!(*after, Settings::default());
    }

    #[test]
    fn restoring_a_section_resets_it_alone() {
        let path = temp_path("restore");
        fs::write(
            &path,
            "[text]\nfont-size = 14\nnonsense = 1\n\n[vim]\nenabled = true\n",
        )
        .unwrap();
        let store = SettingsStore::load(path.clone());
        let (before, after, problems) = store.restore("text");
        assert_eq!(before.font.size, 14);
        assert_eq!(after.font.size, 13);
        assert_eq!(after.command_line_editing, CommandLineEditing::Vim);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\n[vim]\nenabled = true\n"
        );
        assert_eq!(problems, Some(Vec::new()), "the unknown key went too");
    }

    #[test]
    fn a_linked_settings_file_stays_a_link() {
        let path = temp_path("link");
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let real = dir.join("dotfiles/settings.toml");
        fs::write(&real, "[vim]\nenabled = true\n").unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let store = SettingsStore::load(path.clone());
        assert_eq!(store.get().command_line_editing, CommandLineEditing::Vim);
        store.apply(&[], |s| s.show_splash = false);
        assert!(fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::read_to_string(&real)
            .unwrap()
            .contains("show-splash = false"));
    }

    #[test]
    fn importing_replaces_the_file_only_with_toml() {
        let path = temp_path("import");
        let store = SettingsStore::load(path.clone());
        assert!(file::parse("[text\n").is_err());
        let text = "# from my other Mac\n[text]\nfont-size = 15\n";
        store.text();
        assert_eq!(store.text(), file::HEADER);
        write_private_atomic(&path, text.as_bytes()).unwrap();
        let Reread::Changed { after, .. } = store.reread() else {
            panic!("not read")
        };
        assert_eq!(after.font.size, 15);
        assert_eq!(store.text(), text);
    }
}
