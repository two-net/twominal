//! Every setting, by its key in the settings file (SET-02), with its section and label in the
//! Settings window (SET-01) and the values it takes. One table serves the file, the window and
//! import, so all three check a value the same way. Every default comes from
//! `Settings::default()` (SET-04), and README lists them.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::{Abbreviation, Settings};
use crate::platform;
use crate::settings::keymap;
use crate::settings::theme;

/// The Settings window's sections, in order (SET-01): each one's table in the file, and title.
pub const SECTIONS: [(&str, &str); 8] = [
    ("general", "General"),
    ("appearance", "Appearance"),
    ("text", "Text"),
    ("command-line", "Command Line"),
    ("vim", "Vim"),
    ("keyboard", "Keyboard"),
    ("shell", "Shell"),
    ("advanced", "Advanced"),
];

/// A setting that wasn't valid, by its key, and what was wrong with it (SET-03). An entry of a
/// table has its own key, such as `command-line.abbreviations.gco`. The key is empty for the
/// file as a whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub key: String,
    pub message: String,
}

impl Problem {
    pub fn new(key: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            message: message.into(),
        }
    }
}

pub struct Field {
    /// The key in the file: its section's table, then its own name, e.g. `text.font-size`.
    pub key: &'static str,
    /// What the Settings window calls it.
    pub label: &'static str,
    /// A line more, where the label alone may not say enough.
    pub help: &'static str,
    pub kind: Kind,
}

type Choices = &'static [(&'static str, &'static str)];

/// What a setting holds, and how to read it from `Settings` and write it back. Writers are only
/// ever given values that `Field::set` checked.
pub enum Kind {
    Bool {
        get: fn(&Settings) -> bool,
        set: fn(&mut Settings, bool),
    },
    Integer {
        min: i64,
        max: i64,
        get: fn(&Settings) -> i64,
        set: fn(&mut Settings, i64),
    },
    Number {
        min: f64,
        max: f64,
        step: f64,
        get: fn(&Settings) -> f64,
        set: fn(&mut Settings, f64),
    },
    /// One of `choices`: each one's value in the file, and its label.
    Choice {
        choices: Choices,
        get: fn(&Settings) -> String,
        set: fn(&mut Settings, &str),
    },
    /// Text that `set` checks itself, saying what is wrong.
    Text {
        get: fn(&Settings) -> String,
        set: fn(&mut Settings, &str) -> Result<(), String>,
    },
    /// Entries by name, each checked on its own: one that isn't valid is left out, and `set`
    /// says which and why, while the rest are kept.
    Table {
        get: fn(&Settings) -> Map<String, Value>,
        set: fn(&mut Settings, Map<String, Value>) -> Faults,
    },
}

/// A table's entries that weren't valid, each by name with what was wrong.
type Faults = Vec<(String, String)>;

/// The serialized name of a unit enum variant, e.g. `"dark"`.
fn name(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => name,
        _ => String::new(),
    }
}

/// The unit enum variant serialized as `name`, which `Field::set` has checked is one of the
/// field's choices.
fn variant<T: DeserializeOwned>(name: &str) -> T {
    serde_json::from_value(Value::String(name.to_owned()))
        .unwrap_or_else(|_| panic!("{name} is a choice of its setting"))
}

#[rustfmt::skip]
pub static FIELDS: &[Field] = &[
    // General
    Field {
        key: "general.show-splash",
        label: "Show splash screen on launch",
        help: "",
        kind: Kind::Bool { get: |s| s.show_splash, set: |s, v| s.show_splash = v },
    },
    Field {
        key: "general.always-show-tab-bar",
        label: "Show the tab bar with a single tab",
        help: "",
        kind: Kind::Bool { get: |s| s.always_show_tab_bar, set: |s, v| s.always_show_tab_bar = v },
    },
    Field {
        key: "general.scrollback-lines",
        label: "Scrollback lines",
        help: "How much output each tab keeps to scroll back through.",
        kind: Kind::Integer {
            min: 0,
            max: 100_000,
            get: |s| s.scrollback_lines as i64,
            set: |s, v| s.scrollback_lines = v as usize,
        },
    },
    Field {
        key: "general.visual-bell",
        label: "Flash the window on a bell",
        help: "",
        kind: Kind::Bool { get: |s| s.visual_bell, set: |s, v| s.visual_bell = v },
    },
    Field {
        key: "general.bell-sound",
        label: "Play the alert sound on a bell",
        help: "",
        kind: Kind::Bool { get: |s| s.bell_sound, set: |s, v| s.bell_sound = v },
    },
    Field {
        key: "general.announce-output",
        label: "Announce new output with VoiceOver",
        help: "VoiceOver reads new lines as programs write them. Full-screen programs aren’t announced.",
        kind: Kind::Bool { get: |s| s.announce_output, set: |s, v| s.announce_output = v },
    },
    // Appearance
    Field {
        key: "appearance.theme",
        label: "Theme",
        help: "System follows your computer’s light or dark appearance.",
        kind: Kind::Choice {
            choices: &[("system", "System"), ("dark", "Dark"), ("light", "Light")],
            get: |s| name(s.theme),
            set: |s, v| s.theme = variant(v),
        },
    },
    Field {
        key: "appearance.animations",
        label: "Animations",
        help: "System is Full, or Reduced while Reduce Motion is on.",
        kind: Kind::Choice {
            choices: &[("system", "System"), ("full", "Full"), ("reduced", "Reduced"), ("off", "Off")],
            get: |s| name(s.animations),
            set: |s, v| s.animations = variant(v),
        },
    },
    Field {
        key: "appearance.smooth-cursor",
        label: "Smooth cursor motion",
        help: "The cursor glides to where it goes, with Full animations.",
        kind: Kind::Bool { get: |s| s.smooth_cursor, set: |s, v| s.smooth_cursor = v },
    },
    Field {
        key: "appearance.colors.dark",
        label: "Dark theme colours",
        help: "Colours that replace the Dark theme’s, by token, such as term-bg = \"#000000\".",
        kind: Kind::Table {
            get: |s| colors_get(&s.colors.dark),
            set: |s, v| colors_set(&mut s.colors.dark, v),
        },
    },
    Field {
        key: "appearance.colors.light",
        label: "Light theme colours",
        help: "Colours that replace the Light theme’s, by token, such as term-bg = \"#ffffff\".",
        kind: Kind::Table {
            get: |s| colors_get(&s.colors.light),
            set: |s, v| colors_set(&mut s.colors.light, v),
        },
    },
    // Text
    Field {
        key: "text.font-family",
        label: "Font",
        help: "",
        kind: Kind::Text {
            get: |s| s.font.family.clone(),
            set: |s, v| {
                let family = v.trim();
                if family.is_empty() || family.chars().any(char::is_control) {
                    return Err("must name a font, such as “Menlo”".into());
                }
                s.font.family = family.to_owned();
                Ok(())
            },
        },
    },
    Field {
        key: "text.font-size",
        label: "Size",
        help: "",
        kind: Kind::Integer {
            min: 8,
            max: 72,
            get: |s| i64::from(s.font.size),
            set: |s, v| s.font.size = v as u8,
        },
    },
    Field {
        key: "text.line-height",
        label: "Line height",
        help: "",
        kind: Kind::Number {
            min: 1.0,
            max: 2.0,
            step: 0.05,
            get: |s| (f64::from(s.font.line_height) * 20.0).round() / 20.0,
            set: |s, v| s.font.line_height = ((v * 20.0).round() / 20.0) as f32,
        },
    },
    Field {
        key: "text.ligatures",
        label: "Font ligatures",
        help: "",
        kind: Kind::Bool { get: |s| s.font.ligatures, set: |s, v| s.font.ligatures = v },
    },
    Field {
        key: "text.split-ligatures-at-cursor",
        label: "Separate ligature characters under the cursor",
        help: "",
        kind: Kind::Bool {
            get: |s| s.font.split_ligatures_at_cursor,
            set: |s, v| s.font.split_ligatures_at_cursor = v,
        },
    },
    Field {
        key: "text.font-features",
        label: "Font features",
        help: "OpenType features by tag, such as ss01 = true or calt = false.",
        kind: Kind::Table { get: features_get, set: features_set },
    },
    // Command Line
    Field {
        key: "command-line.enabled",
        label: "Smart command line",
        help: "Suggestions, highlighting, completions and history at the prompt. New tabs start without it when it is off.",
        kind: Kind::Bool { get: |s| s.smart_command_line, set: |s, v| s.smart_command_line = v },
    },
    Field {
        key: "command-line.completion-menu-rows",
        label: "Completion menu rows",
        help: "",
        kind: Kind::Integer {
            min: 3,
            max: 40,
            get: |s| s.completion_menu_rows as i64,
            set: |s, v| s.completion_menu_rows = v as usize,
        },
    },
    Field {
        key: "command-line.history-size",
        label: "History size",
        help: "How many commands Twominal keeps for suggestions and history search.",
        kind: Kind::Integer {
            min: 100,
            max: 1_000_000,
            get: |s| s.history_size as i64,
            set: |s, v| s.history_size = v as usize,
        },
    },
    Field {
        key: "command-line.abbreviations",
        label: "Abbreviations",
        help: "",
        kind: Kind::Table { get: abbreviations_get, set: abbreviations_set },
    },
    // Vim
    Field {
        key: "vim.enabled",
        label: "Vim mode on the command line",
        help: "",
        kind: Kind::Bool {
            get: |s| s.command_line_editing == super::CommandLineEditing::Vim,
            set: |s, v| {
                s.command_line_editing = if v {
                    super::CommandLineEditing::Vim
                } else {
                    super::CommandLineEditing::Standard
                }
            },
        },
    },
    Field {
        key: "vim.start-mode",
        label: "Each prompt starts in",
        help: "",
        kind: Kind::Choice {
            choices: &[("insert", "Insert mode"), ("normal", "Normal mode")],
            get: |s| name(s.vim_start_mode),
            set: |s, v| s.vim_start_mode = variant(v),
        },
    },
    Field {
        key: "vim.clipboard",
        label: "Yank and put use",
        help: "",
        kind: Kind::Choice {
            choices: &[("system", "The system clipboard"), ("registers", "Twominal’s own registers")],
            get: |s| name(s.vim_clipboard),
            set: |s, v| s.vim_clipboard = variant(v),
        },
    },
    Field {
        key: "vim.escape-keys",
        label: "Leave Insert mode with",
        help: "Two keys typed one after the other, such as jk. Empty for none.",
        kind: Kind::Text {
            get: |s| s.vim_escape_keys.clone(),
            set: |s, v| {
                let keys: Vec<char> = v.chars().collect();
                let typed = |c: &char| !c.is_whitespace() && !c.is_control();
                if !keys.is_empty() && (keys.len() != 2 || !keys.iter().all(typed)) {
                    return Err("must be two keys, such as “jk”, or empty for none".into());
                }
                s.vim_escape_keys = v.to_owned();
                Ok(())
            },
        },
    },
    // Keyboard
    Field {
        key: "keyboard.left-option-key",
        label: if platform::COMMAND_KEY {
            "Left Option key"
        } else {
            "Left Alt key"
        },
        help: if platform::COMMAND_KEY {
            "Meta sends ⌥ combinations to programs; Character types special characters."
        } else {
            "Meta sends Alt combinations to programs; Character leaves the key to type, as AltGr does."
        },
        kind: Kind::Choice {
            choices: OPTION_KEY,
            get: |s| name(s.left_option_key),
            set: |s, v| s.left_option_key = variant(v),
        },
    },
    Field {
        key: "keyboard.right-option-key",
        label: if platform::COMMAND_KEY {
            "Right Option key"
        } else {
            "Right Alt key"
        },
        help: "",
        kind: Kind::Choice {
            choices: OPTION_KEY,
            get: |s| name(s.right_option_key),
            set: |s, v| s.right_option_key = variant(v),
        },
    },
    Field {
        key: "keyboard.secure-entry",
        label: "Secure Keyboard Entry",
        help: if platform::COMMAND_KEY {
            "While Twominal is in front, other apps can’t watch what you type in it. Apps that use \
             your typing, such as text expanders, pause meanwhile."
        } else {
            "Only macOS has it: here it does nothing."
        },
        kind: Kind::Bool {
            get: |s| s.secure_keyboard_entry,
            set: |s, v| s.secure_keyboard_entry = v,
        },
    },
    Field {
        key: "keyboard.shortcuts",
        label: "Shortcuts",
        help: "Menu actions by id, such as new-tab = \"Cmd+Alt+T\". An empty one unbinds the action.",
        kind: Kind::Table { get: |s| strings_get(&s.keymap), set: shortcuts_set },
    },
    // Shell
    Field {
        key: "shell.path",
        label: "Shell",
        help: "Empty runs your account’s login shell.",
        kind: Kind::Text {
            get: |s| s.shell.clone().unwrap_or_default(),
            set: |s, v| {
                let path = v.trim();
                if path.is_empty() {
                    s.shell = None;
                } else if !Path::new(path).is_absolute() {
                    return Err(format!(
                        "must be an absolute path, such as {}, or empty for the login shell",
                        platform::SHELL_EXAMPLE
                    ));
                } else {
                    s.shell = Some(path.to_owned());
                }
                Ok(())
            },
        },
    },
    Field {
        key: "shell.when-exits",
        label: "When the shell exits",
        help: "",
        kind: Kind::Choice {
            choices: &[("close", "Close the tab"), ("keep", "Keep the tab, showing how it ended")],
            get: |s| name(s.when_shell_exits),
            set: |s, v| s.when_shell_exits = variant(v),
        },
    },
    // Advanced
    Field {
        key: "advanced.allow-clipboard-writes",
        label: "Programs may write the clipboard",
        help: "Such as Vim’s \"+y, even over SSH. Programs can never read it.",
        kind: Kind::Bool {
            get: |s| s.allow_clipboard_writes,
            set: |s, v| s.allow_clipboard_writes = v,
        },
    },
];

const OPTION_KEY: Choices = &[("meta", "Meta"), ("character", "Character")];

impl Field {
    /// The section's table in the file, e.g. `text`.
    pub fn section(&self) -> &'static str {
        self.key.split('.').next().unwrap_or_default()
    }

    pub fn get(&self, settings: &Settings) -> Value {
        match &self.kind {
            Kind::Bool { get, .. } => Value::Bool(get(settings)),
            Kind::Integer { get, .. } => json!(get(settings)),
            Kind::Number { get, .. } => json!(get(settings)),
            Kind::Choice { get, .. } | Kind::Text { get, .. } => Value::String(get(settings)),
            Kind::Table { get, .. } => Value::Object(get(settings)),
        }
    }

    /// Gives `settings` this setting's `value`, if it is valid. Otherwise the setting stays as it
    /// was, and the problem says why. A table keeps its valid entries and names the others.
    pub fn set(&self, settings: &mut Settings, value: &Value) -> Vec<Problem> {
        let fault = |message: String| vec![Problem::new(self.key, message)];
        match (&self.kind, value) {
            (Kind::Bool { set, .. }, Value::Bool(v)) => set(settings, *v),
            (Kind::Bool { .. }, _) => return fault("must be true or false".into()),
            (Kind::Integer { min, max, set, .. }, _) => match value.as_i64() {
                Some(v) if (*min..=*max).contains(&v) => set(settings, v),
                _ => {
                    return fault(format!(
                        "must be a whole number from {} to {}",
                        grouped(*min),
                        grouped(*max)
                    ))
                }
            },
            (Kind::Number { min, max, set, .. }, _) => match value.as_f64() {
                Some(v) if (*min..=*max).contains(&v) => set(settings, v),
                _ => return fault(format!("must be a number from {min} to {max}")),
            },
            (Kind::Choice { choices, set, .. }, _) => {
                match value
                    .as_str()
                    .filter(|v| choices.iter().any(|(choice, _)| choice == v))
                {
                    Some(v) => set(settings, v),
                    None => return fault(format!("must be {}", one_of(choices))),
                }
            }
            (Kind::Text { set, .. }, Value::String(v)) => {
                if let Err(message) = set(settings, v) {
                    return fault(message);
                }
            }
            (Kind::Text { .. }, _) => return fault("must be text in quotes".into()),
            (Kind::Table { set, .. }, Value::Object(entries)) => {
                return set(settings, entries.clone())
                    .into_iter()
                    .map(|(entry, message)| Problem::new(entry_key(self.key, &entry), message))
                    .collect();
            }
            (Kind::Table { .. }, _) => return fault("must be a table".into()),
        }
        Vec::new()
    }

    /// The field for the Settings window: its key, label and help, how it is edited, and its
    /// default.
    fn schema(&self) -> Value {
        let mut field = json!({
            "key": self.key,
            "label": self.label,
            "help": self.help,
            "default": self.get(&Settings::default()),
        });
        let kind = match &self.kind {
            Kind::Bool { .. } => json!({ "type": "bool" }),
            Kind::Integer { min, max, .. } => json!({ "type": "integer", "min": min, "max": max }),
            Kind::Number { min, max, step, .. } => {
                json!({ "type": "number", "min": min, "max": max, "step": step })
            }
            Kind::Choice { choices, .. } => json!({
                "type": "choice",
                "choices": choices
                    .iter()
                    .map(|(value, label)| json!({ "value": value, "label": label }))
                    .collect::<Vec<_>>(),
            }),
            Kind::Text { .. } => json!({ "type": "text" }),
            Kind::Table { .. } => json!({ "type": "table" }),
        };
        if let (Value::Object(field), Value::Object(kind)) = (&mut field, kind) {
            field.extend(kind);
        }
        field
    }
}

/// The field with `key`.
pub fn field(key: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|field| field.key == key)
}

/// Every section with its fields, for the Settings window.
pub fn schema() -> Value {
    Value::Array(
        SECTIONS
            .iter()
            .map(|&(key, label)| {
                let fields: Vec<Value> = FIELDS
                    .iter()
                    .filter(|field| field.section() == key)
                    .map(Field::schema)
                    .collect();
                json!({ "key": key, "label": label, "fields": fields })
            })
            .collect(),
    )
}

/// Every setting's value, by key.
pub fn values(settings: &Settings) -> Map<String, Value> {
    FIELDS
        .iter()
        .map(|field| (field.key.to_owned(), field.get(settings)))
        .collect()
}

/// The key of a table's entry. A name that isn't a bare TOML key is quoted, as in the file.
fn entry_key(table: &str, entry: &str) -> String {
    let bare = !entry.is_empty()
        && entry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if bare {
        format!("{table}.{entry}")
    } else {
        format!("{table}.{entry:?}")
    }
}

/// `1000000` as `1,000,000`.
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

/// `“system”, “dark” or “light”`.
fn one_of(choices: Choices) -> String {
    let quoted: Vec<String> = choices
        .iter()
        .map(|(value, _)| format!("“{value}”"))
        .collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn strings_get(map: &std::collections::BTreeMap<String, String>) -> Map<String, Value> {
    map.iter()
        .map(|(key, value)| (key.clone(), Value::String(value.clone())))
        .collect()
}

fn colors_get(colors: &std::collections::BTreeMap<String, String>) -> Map<String, Value> {
    strings_get(colors)
}

/// Colour overrides by token (THM-09): each a colour every theme has, as `#rrggbb` or
/// `#rrggbbaa`.
fn colors_set(
    colors: &mut std::collections::BTreeMap<String, String>,
    entries: Map<String, Value>,
) -> Faults {
    let mut faults = Vec::new();
    colors.clear();
    for (token, value) in entries {
        if !theme::is_token(&token) {
            faults.push((token, "isn’t a colour Twominal’s themes have".into()));
            continue;
        }
        match value.as_str().map(str::trim) {
            Some(color) if theme::Rgba::parse(color).is_some() => {
                colors.insert(token, color.to_owned());
            }
            _ => faults.push((token, "must be a colour, such as “#1e1e2e”".into())),
        }
    }
    faults
}

fn features_get(settings: &Settings) -> Map<String, Value> {
    settings
        .font
        .features
        .iter()
        .map(|(tag, on)| (tag.clone(), Value::Bool(*on)))
        .collect()
}

/// OpenType features (FNT-05): four-character tags, each on or off.
fn features_set(settings: &mut Settings, entries: Map<String, Value>) -> Faults {
    let mut faults = Vec::new();
    settings.font.features.clear();
    for (tag, value) in entries {
        if !(tag.len() == 4 && tag.bytes().all(|b| (0x20..=0x7e).contains(&b))) {
            faults.push((tag, "isn’t a feature tag, which has four characters".into()));
            continue;
        }
        match value {
            Value::Bool(on) => {
                settings.font.features.insert(tag, on);
            }
            _ => faults.push((tag, "must be true or false".into())),
        }
    }
    faults
}

/// Each abbreviation by name: its expansion alone, or with a description and where it expands.
fn abbreviations_get(settings: &Settings) -> Map<String, Value> {
    settings
        .abbreviations
        .iter()
        .map(|abbreviation| {
            let value = if abbreviation.description.is_empty() && !abbreviation.anywhere {
                Value::String(abbreviation.expansion.clone())
            } else {
                let mut entry = Map::new();
                entry.insert("expansion".into(), abbreviation.expansion.clone().into());
                if !abbreviation.description.is_empty() {
                    entry.insert(
                        "description".into(),
                        abbreviation.description.clone().into(),
                    );
                }
                if abbreviation.anywhere {
                    entry.insert("anywhere".into(), true.into());
                }
                Value::Object(entry)
            };
            (abbreviation.name.clone(), value)
        })
        .collect()
}

/// Abbreviations (SCL-50): `name = "expansion"`, or `name = { expansion = "…", description =
/// "…", anywhere = true }`.
fn abbreviations_set(settings: &mut Settings, entries: Map<String, Value>) -> Faults {
    let mut faults = Vec::new();
    let mut kept = Vec::new();
    for (name, value) in entries {
        let abbreviation = match value {
            Value::String(expansion) => Some(Abbreviation {
                name: name.clone(),
                expansion,
                ..Abbreviation::default()
            }),
            Value::Object(fields) => {
                let unknown = fields
                    .keys()
                    .find(|key| !matches!(key.as_str(), "expansion" | "description" | "anywhere"));
                let expansion = fields.get("expansion").and_then(Value::as_str);
                let description = fields.get("description").map_or(Some(""), Value::as_str);
                let anywhere = fields.get("anywhere").map_or(Some(false), Value::as_bool);
                match (unknown, expansion, description, anywhere) {
                    (Some(key), ..) => {
                        faults.push((name, format!("has “{key}”, which abbreviations don’t")));
                        None
                    }
                    (None, Some(expansion), Some(description), Some(anywhere)) => {
                        Some(Abbreviation {
                            name: name.clone(),
                            expansion: expansion.to_owned(),
                            description: description.to_owned(),
                            anywhere,
                        })
                    }
                    _ => {
                        faults.push((
                            name,
                            "needs an expansion and any description in quotes, and anywhere true or false"
                                .into(),
                        ));
                        None
                    }
                }
            }
            _ => {
                faults.push((name, "must be what it expands to, in quotes".into()));
                None
            }
        };
        let Some(abbreviation) = abbreviation else {
            continue;
        };
        let name = abbreviation.name.clone();
        match super::sanitize_abbreviations(vec![abbreviation]).pop() {
            Some(abbreviation) => kept.push(abbreviation),
            None if !Abbreviation::valid_name(name.trim()) => faults.push((
                name,
                "isn’t a name: use one word of letters, digits and _ . + , : @ % -".into(),
            )),
            None => faults.push((name, "expands to nothing".into())),
        }
    }
    settings.abbreviations = kept;
    faults
}

/// Menu shortcuts by action id (SET-05). Those that name no menu action, aren't shortcuts, or
/// take another action's key are left out, so their action keeps its default.
fn shortcuts_set(settings: &mut Settings, entries: Map<String, Value>) -> Faults {
    let mut faults = Vec::new();
    let mut overrides = std::collections::BTreeMap::new();
    for (id, value) in entries {
        match value {
            Value::String(accelerator) => {
                overrides.insert(id, accelerator);
            }
            _ => faults.push((
                id,
                "must be a shortcut in quotes, such as “Cmd+Alt+T”, or empty to unbind".into(),
            )),
        }
    }
    faults.extend(keymap::sanitize(&mut overrides));
    settings.keymap = overrides;
    faults
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid value for `field` other than its default.
    fn other_value(field: &Field) -> Value {
        let default = field.get(&Settings::default());
        match &field.kind {
            Kind::Bool { .. } => Value::Bool(!default.as_bool().unwrap()),
            Kind::Integer { min, max, .. } => {
                json!(if default.as_i64() == Some(*min) {
                    *max
                } else {
                    *min
                })
            }
            Kind::Number { min, max, .. } => {
                json!(if default.as_f64() == Some(*max) {
                    *min
                } else {
                    *max
                })
            }
            Kind::Choice { choices, .. } => {
                let other = choices.iter().find(|(value, _)| default != *value).unwrap();
                json!(other.0)
            }
            Kind::Text { .. } => match field.key {
                "text.font-family" => json!("Menlo"),
                "vim.escape-keys" => json!("jk"),
                "shell.path" => json!(platform::SHELL_EXAMPLE),
                key => panic!("no sample for {key}"),
            },
            Kind::Table { .. } => match field.key {
                "appearance.colors.dark" | "appearance.colors.light" => {
                    json!({ "term-bg": "#000000" })
                }
                "text.font-features" => json!({ "ss01": true }),
                "command-line.abbreviations" => json!({ "gco": "git checkout" }),
                "keyboard.shortcuts" => json!({ "new-tab": "Cmd+Alt+T" }),
                key => panic!("no sample for {key}"),
            },
        }
    }

    /// The parts of `Settings` that a setting can change, by their names in its JSON.
    fn leaves(value: &Value) -> Vec<(String, Value)> {
        let Value::Object(map) = value else {
            unreachable!()
        };
        map.iter()
            .flat_map(|(name, value)| match (name.as_str(), value) {
                ("font" | "colors", Value::Object(inner)) => inner
                    .iter()
                    .map(|(inner_name, v)| (format!("{name}.{inner_name}"), v.clone()))
                    .collect::<Vec<_>>(),
                _ => vec![(name.clone(), value.clone())],
            })
            .collect()
    }

    #[test]
    fn every_setting_has_a_field_in_the_file() {
        let mut settings = Settings::default();
        for field in FIELDS {
            let problems = field.set(&mut settings, &other_value(field));
            assert!(problems.is_empty(), "{}: {problems:?}", field.key);
            assert_ne!(
                field.get(&settings),
                field.get(&Settings::default()),
                "{}",
                field.key
            );
        }
        let before = leaves(&serde_json::to_value(Settings::default()).unwrap());
        let after = leaves(&serde_json::to_value(&settings).unwrap());
        for ((name, default), (_, changed)) in before.iter().zip(&after) {
            assert_ne!(default, changed, "no field in the file sets {name}");
        }
    }

    #[test]
    fn every_field_has_a_known_section_and_one_key() {
        let mut keys = std::collections::HashSet::new();
        for field in FIELDS {
            assert!(
                SECTIONS
                    .iter()
                    .any(|(section, _)| *section == field.section()),
                "{}",
                field.key
            );
            assert!(keys.insert(field.key), "{} twice", field.key);
        }
        for (section, _) in SECTIONS {
            assert!(
                FIELDS.iter().any(|field| field.section() == section),
                "{section} is empty"
            );
        }
    }

    /// How the README writes a default: as it would be in the file.
    fn literal(value: &Value) -> String {
        match value {
            Value::Object(map) if map.is_empty() => "{}".into(),
            Value::String(text) => format!("{text:?}"),
            other => other.to_string(),
        }
    }

    #[test]
    fn every_setting_is_documented_with_its_default() {
        let readme = include_str!("../../../README.md");
        for field in FIELDS {
            let default = literal(&field.get(&Settings::default()));
            let row = format!("| `{}` | `{default}` |", field.key);
            assert!(
                readme.lines().any(|line| line.starts_with(&row)),
                "README has no row starting {row}"
            );
        }
    }

    #[test]
    fn invalid_values_are_refused_with_what_is_wrong() {
        let mut settings = Settings::default();
        let set = |settings: &mut Settings, key: &str, value: Value| {
            field(key)
                .unwrap()
                .set(settings, &value)
                .into_iter()
                .map(|problem| format!("{}: {}", problem.key, problem.message))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            set(&mut settings, "text.font-size", json!(200)),
            ["text.font-size: must be a whole number from 8 to 72"]
        );
        assert_eq!(
            set(&mut settings, "appearance.theme", json!("blue")),
            ["appearance.theme: must be “system”, “dark” or “light”"]
        );
        assert_eq!(
            set(&mut settings, "general.show-splash", json!("yes")),
            ["general.show-splash: must be true or false"]
        );
        assert_eq!(
            set(&mut settings, "command-line.history-size", json!(10)),
            ["command-line.history-size: must be a whole number from 100 to 1,000,000"]
        );
        assert_eq!(
            set(&mut settings, "text.line-height", json!(3)),
            ["text.line-height: must be a number from 1 to 2"]
        );
        assert_eq!(
            set(&mut settings, "vim.escape-keys", json!("j k")),
            ["vim.escape-keys: must be two keys, such as “jk”, or empty for none"]
        );
        assert_eq!(
            set(&mut settings, "shell.path", json!("zsh")),
            [format!(
                "shell.path: must be an absolute path, such as {}, or empty for the login shell",
                platform::SHELL_EXAMPLE
            )]
        );
        assert_eq!(settings, Settings::default(), "nothing invalid was taken");

        assert!(set(&mut settings, "text.line-height", json!(1)).is_empty());
        assert_eq!(settings.font.line_height, 1.0);
        assert!(set(&mut settings, "text.line-height", json!(1.234)).is_empty());
        assert_eq!(
            field("text.line-height").unwrap().get(&settings),
            json!(1.25)
        );
    }

    #[test]
    fn tables_keep_their_valid_entries_and_name_the_others() {
        let mut settings = Settings::default();
        let problems = field("command-line.abbreviations").unwrap().set(
            &mut settings,
            &json!({
                "gco": "git checkout",
                "L": { "expansion": "| less", "anywhere": true },
                "gst": { "expansion": "git status", "description": "Show the status" },
                "g$": "nope",
                "empty": "  ",
                "odd": { "expansion": "x", "colour": "red" },
                "num": 3,
            }),
        );
        let named: Vec<String> = problems
            .iter()
            .map(|p| format!("{}: {}", p.key, p.message))
            .collect();
        assert_eq!(
            named,
            [
                "command-line.abbreviations.empty: expands to nothing",
                "command-line.abbreviations.\"g$\": isn’t a name: use one word of letters, digits and _ . + , : @ % -",
                "command-line.abbreviations.num: must be what it expands to, in quotes",
                "command-line.abbreviations.odd: has “colour”, which abbreviations don’t",
            ]
        );
        let names: Vec<&str> = settings
            .abbreviations
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(names, ["L", "gco", "gst"]);
        assert_eq!(
            field("command-line.abbreviations").unwrap().get(&settings),
            json!({
                "L": { "expansion": "| less", "anywhere": true },
                "gco": "git checkout",
                "gst": { "expansion": "git status", "description": "Show the status" },
            })
        );

        let problems = field("appearance.colors.dark").unwrap().set(
            &mut settings,
            &json!({ "term-bg": "#000000", "nope": "#ffffff", "term-fg": "white" }),
        );
        assert_eq!(problems.len(), 2);
        assert_eq!(settings.colors.dark.len(), 1);

        let problems = field("keyboard.shortcuts").unwrap().set(
            &mut settings,
            &json!({ "new-tab": "cmd+alt+t", "find": "Cmd+W", "copy-mode": 5 }),
        );
        let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            ["keyboard.shortcuts.copy-mode", "keyboard.shortcuts.find"]
        );
        assert_eq!(
            settings.keymap.get("new-tab").map(String::as_str),
            // A `Cmd` means Ctrl off the Mac.
            Some(if crate::platform::COMMAND_KEY {
                "Cmd+Alt+T"
            } else {
                "Ctrl+Alt+T"
            })
        );
    }

    #[test]
    fn the_schema_lists_every_field_by_section() {
        let schema = schema();
        let sections = schema.as_array().unwrap();
        assert_eq!(sections.len(), 8);
        assert_eq!(sections[2]["label"], "Text");
        let size = sections[2]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["key"] == "text.font-size")
            .unwrap();
        assert_eq!(size["type"], "integer");
        assert_eq!(
            (size["min"].clone(), size["max"].clone()),
            (json!(8), json!(72))
        );
        assert_eq!(size["default"], 13);
        let theme = &sections[1]["fields"][0];
        assert_eq!(
            theme["choices"][1],
            json!({ "value": "dark", "label": "Dark" })
        );
        assert_eq!(values(&Settings::default())["appearance.theme"], "system");
    }

    #[test]
    fn font_sizes_run_from_8_to_72_points() {
        // USA-06: whole points from 8 to 72, both ends included.
        let size = field("text.font-size").unwrap();
        for points in [8, 13, 72] {
            let mut settings = Settings::default();
            assert!(
                size.set(&mut settings, &json!(points)).is_empty(),
                "{points} pt"
            );
            assert_eq!(i64::from(settings.font.size), points);
        }
        for refused in [
            json!(7),
            json!(73),
            json!(0),
            json!(-13),
            json!(14.5),
            json!(14.0),
            json!("14"),
        ] {
            let mut settings = Settings::default();
            let problems = size.set(&mut settings, &refused);
            assert_eq!(
                problems
                    .iter()
                    .map(|p| p.message.as_str())
                    .collect::<Vec<_>>(),
                ["must be a whole number from 8 to 72"],
                "{refused}"
            );
            assert_eq!(
                settings.font.size,
                Settings::default().font.size,
                "{refused} kept the default"
            );
        }
    }

    #[test]
    fn the_page_zooms_within_the_same_font_sizes() {
        // Zoom (TERM-15) clamps to what fonts.js says, which must be what this file allows.
        let Kind::Integer { min, max, .. } = field("text.font-size").unwrap().kind else {
            panic!("the font size is a whole number");
        };
        let default = Settings::default().font.size;
        let js = include_str!("../../../src/js/fonts.js");
        let expected = format!("FONT_SIZE = {{ MIN: {min}, MAX: {max}, DEFAULT: {default} }}");
        assert!(js.contains(&expected), "fonts.js should say {expected}");
    }
}
