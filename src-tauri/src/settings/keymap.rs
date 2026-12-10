//! Keyboard shortcuts. One registry feeds the menu, the Keyboard Shortcuts sheet (UI-06) and the
//! Settings window's Keyboard section, so each lists what the menu actually does.
//!
//! Only implemented actions are registered; each feature adds its own when it lands. The smart
//! command line's own keys (Appendix A) are listed too, though the page handles them and they are
//! no menu items.
//!
//! Every menu shortcut can be rebound (SET-05). A binding may not take a key another action has:
//! another menu item's, a standard macOS item's, or one the smart command line handles, which a
//! menu item would take from it at the prompt.
//!
//! A Mac has ⌘ for the app's shortcuts, apart from ⌃ for the terminal's keys. Linux and Windows
//! have Ctrl for both, so there the shortcuts are those of their own terminals, mostly Ctrl+Shift
//! and a key, which leave Ctrl and a key to the programs; and they show as `Ctrl+Shift+T`.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::platform;

/// How shortcuts are made and shown: with ⌘ and macOS's glyphs, or as on Linux and Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Mac,
    Pc,
}

impl Style {
    /// This computer's.
    pub const HERE: Style = if platform::COMMAND_KEY {
        Style::Mac
    } else {
        Style::Pc
    };
}

/// Who handles the shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// Our own menu item; can be rebound.
    Custom,
    /// A standard macOS menu item; listed for completeness.
    Predefined,
    /// A key the smart command line handles on the page; listed, never a menu item, and not
    /// rebindable yet.
    Key,
}

struct Action {
    id: &'static str,
    label: &'static str,
    group: &'static str,
    accelerator: Option<&'static str>,
    kind: Kind,
    /// A `Kind::Key` action's keys, as the sheet shows them.
    keys: Option<&'static str>,
    /// The same as accelerators, so that no menu item is bound to them.
    key_accelerators: &'static [&'static str],
}

const fn custom(
    id: &'static str,
    label: &'static str,
    group: &'static str,
    accelerator: Option<&'static str>,
) -> Action {
    Action {
        id,
        label,
        group,
        accelerator,
        kind: Kind::Custom,
        keys: None,
        key_accelerators: &[],
    }
}

const fn predefined(
    id: &'static str,
    label: &'static str,
    group: &'static str,
    accelerator: &'static str,
) -> Action {
    Action {
        id,
        label,
        group,
        accelerator: Some(accelerator),
        kind: Kind::Predefined,
        keys: None,
        key_accelerators: &[],
    }
}

const fn key(
    id: &'static str,
    label: &'static str,
    keys: &'static str,
    key_accelerators: &'static [&'static str],
) -> Action {
    Action {
        id,
        label,
        group: COMMAND_LINE,
        accelerator: None,
        kind: Kind::Key,
        keys: Some(keys),
        key_accelerators,
    }
}

const TABS: &str = "Windows and tabs";
const TERMINAL: &str = "Terminal";
const COMMAND_LINE: &str = "Smart command line";
const APP: &str = "Application";

#[rustfmt::skip]
const ACTIONS: &[Action] = &[
    custom("new-window", "New Window", TABS, Some("CmdOrCtrl+N")),
    custom("new-tab", "New Tab", TABS, Some("CmdOrCtrl+T")),
    // Nothing typed in it is stored (SCL-45).
    custom("new-private-tab", "New Private Tab", TABS, Some("CmdOrCtrl+Shift+N")),
    custom("close-tab", "Close Tab", TABS, Some("CmdOrCtrl+W")),
    custom("close-window", "Close Window", TABS, Some("CmdOrCtrl+Shift+W")),
    custom("prev-tab", "Select Previous Tab", TABS, Some("CmdOrCtrl+Shift+BracketLeft")),
    custom("next-tab", "Select Next Tab", TABS, Some("CmdOrCtrl+Shift+BracketRight")),
    // macOS's own keys for a window's tabs (USA-02).
    custom("show-prev-tab", "Show Previous Tab", TABS, Some("Ctrl+Shift+Tab")),
    custom("show-next-tab", "Show Next Tab", TABS, Some("Ctrl+Tab")),
    custom("select-tab-1", "Go to Tab 1", TABS, Some("CmdOrCtrl+1")),
    custom("select-tab-2", "Go to Tab 2", TABS, Some("CmdOrCtrl+2")),
    custom("select-tab-3", "Go to Tab 3", TABS, Some("CmdOrCtrl+3")),
    custom("select-tab-4", "Go to Tab 4", TABS, Some("CmdOrCtrl+4")),
    custom("select-tab-5", "Go to Tab 5", TABS, Some("CmdOrCtrl+5")),
    custom("select-tab-6", "Go to Tab 6", TABS, Some("CmdOrCtrl+6")),
    custom("select-tab-7", "Go to Tab 7", TABS, Some("CmdOrCtrl+7")),
    custom("select-tab-8", "Go to Tab 8", TABS, Some("CmdOrCtrl+8")),
    // As in Safari, ⌘9 goes to the last tab, however many there are.
    custom("select-tab-9", "Go to Last Tab", TABS, Some("CmdOrCtrl+9")),
    custom("move-tab-left", "Move Tab Left", TABS, None),
    custom("move-tab-right", "Move Tab Right", TABS, None),
    custom("move-tab-to-new-window", "Move Tab to New Window", TABS, None),
    custom("merge-all-windows", "Merge All Windows", TABS, None),
    // The Always Show Tab Bar setting (UI-02), as macOS's Show Tab Bar / Hide Tab Bar.
    custom("always-show-tab-bar", "Show Tab Bar", TABS, Some("CmdOrCtrl+Shift+T")),
    custom("theme-system", "Theme: System", APP, None),
    custom("theme-dark", "Theme: Dark", APP, None),
    custom("theme-light", "Theme: Light", APP, None),
    custom("animations-system", "Animations: System", APP, None),
    custom("animations-full", "Animations: Full", APP, None),
    custom("animations-reduced", "Animations: Reduced", APP, None),
    custom("animations-off", "Animations: Off", APP, None),
    custom("smooth-cursor", "Smooth Cursor Motion", APP, None),
    custom("settings", "Settings…", APP, Some("CmdOrCtrl+Comma")),
    custom("secure-keyboard-entry", "Secure Keyboard Entry", APP, None),
    custom("keyboard-shortcuts", "Keyboard Shortcuts", TABS, Some("CmdOrCtrl+Slash")),
    custom("welcome-tour", "Welcome Tour", TABS, None),
    // Copy and Select All act on the terminal's own selection, which the webview cannot see.
    custom("copy", "Copy", TERMINAL, Some("CmdOrCtrl+C")),
    // For the Settings window's fields; the terminal has nothing to cut.
    predefined("cut", "Cut", TERMINAL, "CmdOrCtrl+X"),
    predefined("paste", "Paste", TERMINAL, "CmdOrCtrl+V"),
    custom("select-all", "Select All", TERMINAL, Some("CmdOrCtrl+A")),
    // Vim keys over the scrollback (VIM-10).
    custom("copy-mode", "Copy Mode", TERMINAL, Some("CmdOrCtrl+Shift+C")),
    custom("find", "Find…", TERMINAL, Some("CmdOrCtrl+F")),
    custom("find-next", "Find Next", TERMINAL, Some("CmdOrCtrl+G")),
    custom("find-previous", "Find Previous", TERMINAL, Some("CmdOrCtrl+Shift+G")),
    // ⌘+ (⇧⌘=) zooms in too; a menu item takes one key, and = is the + key unshifted.
    custom("zoom-in", "Bigger", TERMINAL, Some("CmdOrCtrl+Equal")),
    custom("zoom-out", "Smaller", TERMINAL, Some("CmdOrCtrl+Minus")),
    custom("zoom-reset", "Actual Size", TERMINAL, Some("CmdOrCtrl+0")),
    // Opens Settings ▸ Text.
    custom("font-settings", "Font…", TERMINAL, None),
    // The scrollback from the keyboard (USA-01), with Terminal.app's keys.
    custom("scroll-to-top", "Scroll to Top", TERMINAL, Some("CmdOrCtrl+Home")),
    custom("scroll-to-bottom", "Scroll to Bottom", TERMINAL, Some("CmdOrCtrl+End")),
    custom("page-up", "Page Up", TERMINAL, Some("CmdOrCtrl+PageUp")),
    custom("page-down", "Page Down", TERMINAL, Some("CmdOrCtrl+PageDown")),
    custom("line-up", "Line Up", TERMINAL, Some("CmdOrCtrl+Alt+PageUp")),
    custom("line-down", "Line Down", TERMINAL, Some("CmdOrCtrl+Alt+PageDown")),
    // The notice of invalid settings (SET-03), from the keyboard (USA-01).
    custom("hide-settings-notice", "Hide Settings Notice", APP, None),
    key("accept-suggestion", "Accept Suggestion", "→, End or ⌃F", &["Right", "End", "Ctrl+F"]),
    key("accept-word", "Accept Next Word of Suggestion", "⌥→", &["Alt+Right"]),
    key("complete", "Complete / Next Candidate", "⇥", &["Tab"]),
    key("previous-candidate", "Previous Candidate", "⇧⇥", &["Shift+Tab"]),
    key("history-prefix", "Search History for Typed Text", "↑ / ↓", &["Up", "Down"]),
    key("history-search", "Interactive History Search", "⌃R", &["Ctrl+R"]),
    key("new-line", "New Line Without Running", "⌥↩", &["Alt+Enter"]),
    key("delete-word", "Delete Previous Word", "⌃W or ⌥⌫", &["Ctrl+W", "Alt+Backspace"]),
    key("delete-to-line-edge", "Delete to Line Start / End", "⌃U / ⌃K", &["Ctrl+U", "Ctrl+K"]),
    key("yank", "Yank", "⌃Y", &["Ctrl+Y"]),
    // Undo and redo edits of the command line, an abbreviation's expansion included (SCL-51,
    // SCL-60).
    custom("undo", "Undo", COMMAND_LINE, Some("CmdOrCtrl+Z")),
    custom("redo", "Redo", COMMAND_LINE, Some("CmdOrCtrl+Shift+Z")),
    key("toggle-sudo", "Toggle sudo", "⌥S", &["Alt+S"]),
    key("edit-in-editor", "Edit Command in Editor", "⌥E", &["Alt+E"]),
    key("manual", "Manual Page / One-Line Description", "⌥H or F1 / ⌥W", &["Alt+H", "F1", "Alt+W"]),
    key("list-directory", "List Directory", "⌥L", &["Alt+L"]),
    key("directory-history", "Directory Back / Forward (Empty Line)", "⌥← / ⌥→", &["Alt+Left", "Alt+Right"]),
    key("space-unexpanded", "Space Without Expanding an Abbreviation", "⇧Space", &["Shift+Space"]),
    custom("smart-command-line", "Smart Command Line", COMMAND_LINE, None),
    custom("smart-command-line-tab", "Smart Command Line in This Tab", COMMAND_LINE, None),
    // Vim keys edit the command line (VIM-01), in every tab.
    custom("vim-mode", "Vim Mode", COMMAND_LINE, None),
    // Also in Settings ▸ Command Line (SCL-44).
    custom("clear-history", "Clear History…", COMMAND_LINE, None),
    // Opens Settings ▸ Command Line, which lists them (SCL-52).
    custom("abbreviations", "Abbreviations…", COMMAND_LINE, None),
    predefined("minimize", "Minimize", APP, "CmdOrCtrl+M"),
    predefined("fullscreen", "Enter Full Screen", APP, "Ctrl+CmdOrCtrl+F"),
    predefined("hide", "Hide Twominal", APP, "CmdOrCtrl+H"),
    predefined("hide-others", "Hide Others", APP, "CmdOrCtrl+Alt+H"),
    predefined("quit", "Quit Twominal", APP, "CmdOrCtrl+Q"),
];

/// The shortcuts off the Mac, those of GNOME Terminal and Windows Terminal: Ctrl+Shift and a key,
/// which leaves Ctrl and a key to the programs. An action not here has none.
#[rustfmt::skip]
const PC_DEFAULTS: &[(&str, &str)] = &[
    ("new-window", "Ctrl+Shift+N"),
    ("new-tab", "Ctrl+Shift+T"),
    ("new-private-tab", "Ctrl+Shift+P"),
    ("close-tab", "Ctrl+Shift+W"),
    ("close-window", "Ctrl+Shift+Q"),
    ("prev-tab", "Ctrl+PageUp"),
    ("next-tab", "Ctrl+PageDown"),
    ("show-prev-tab", "Ctrl+Shift+Tab"),
    ("show-next-tab", "Ctrl+Tab"),
    ("select-tab-1", "Alt+1"),
    ("select-tab-2", "Alt+2"),
    ("select-tab-3", "Alt+3"),
    ("select-tab-4", "Alt+4"),
    ("select-tab-5", "Alt+5"),
    ("select-tab-6", "Alt+6"),
    ("select-tab-7", "Alt+7"),
    ("select-tab-8", "Alt+8"),
    ("select-tab-9", "Alt+9"),
    ("settings", "Ctrl+Comma"),
    ("keyboard-shortcuts", "Ctrl+Shift+Slash"),
    ("copy", "Ctrl+Shift+C"),
    ("paste", "Ctrl+Shift+V"),
    ("select-all", "Ctrl+Shift+A"),
    ("copy-mode", "Ctrl+Shift+M"),
    ("find", "Ctrl+Shift+F"),
    ("find-next", "Ctrl+Shift+G"),
    ("find-previous", "Ctrl+Shift+H"),
    ("zoom-in", "Ctrl+Equal"),
    ("zoom-out", "Ctrl+Minus"),
    ("zoom-reset", "Ctrl+0"),
    ("scroll-to-top", "Ctrl+Shift+Home"),
    ("scroll-to-bottom", "Ctrl+Shift+End"),
    ("page-up", "Ctrl+Shift+PageUp"),
    ("page-down", "Ctrl+Shift+PageDown"),
    ("line-up", "Ctrl+Shift+Up"),
    ("line-down", "Ctrl+Shift+Down"),
    // Ctrl+Z stops the program in front, so the command line's undo takes Shift too.
    ("undo", "Ctrl+Shift+Z"),
    ("redo", "Ctrl+Shift+Y"),
    ("fullscreen", "F11"),
];

/// Who handles action `action` in `style`, or `None` if it has no item there. Off the Mac, the
/// standard items are the app's own, as Linux and Windows run none of them for it, and those
/// only macOS has are left out: hiding the app, and Cut, which the terminal can't and a field in
/// Settings does with its own Ctrl+X.
fn kind(action: &Action, style: Style) -> Option<Kind> {
    match (style, action.kind) {
        (Style::Pc, Kind::Predefined) => {
            (!matches!(action.id, "cut" | "hide" | "hide-others")).then_some(Kind::Custom)
        }
        (_, kind) => Some(kind),
    }
}

/// The accelerator action `action` has unless the user changed it.
fn default(action: &Action, style: Style) -> Option<&'static str> {
    match style {
        Style::Mac => action.accelerator,
        Style::Pc => PC_DEFAULTS
            .iter()
            .find(|(id, _)| *id == action.id)
            .map(|&(_, accelerator)| accelerator),
    }
}

/// The actions `style` has, with who handles each.
fn actions(style: Style) -> impl Iterator<Item = (&'static Action, Kind)> {
    ACTIONS
        .iter()
        .filter_map(move |action| Some((action, kind(action, style)?)))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    /// Accelerator in menu syntax, e.g. `CmdOrCtrl+Shift+BracketLeft`.
    pub accelerator: Option<String>,
    /// The same in macOS glyphs, e.g. `⇧⌘[`; for a `Kind::Key` action, its keys.
    pub display: Option<String>,
    /// The default's glyphs, for the Settings window to show what Reset brings back.
    pub default_display: Option<String>,
    /// The user changed it from its default.
    pub customized: bool,
    pub kind: Kind,
}

/// The effective bindings: defaults with the user's overrides applied. An empty override unbinds.
pub fn bindings(overrides: &BTreeMap<String, String>) -> Vec<Binding> {
    bindings_in(Style::HERE, overrides)
}

fn bindings_in(style: Style, overrides: &BTreeMap<String, String>) -> Vec<Binding> {
    actions(style)
        .map(|(action, kind)| {
            let customized = kind == Kind::Custom && overrides.contains_key(action.id);
            let accelerator = effective(action, kind, overrides, style);
            let (display, default_display) = match kind {
                Kind::Key => {
                    let keys = action.keys.map(|keys| keys_in(keys, style));
                    (keys.clone(), keys)
                }
                _ => (
                    accelerator.as_deref().map(|a| display_in(a, style)),
                    default(action, style).map(|a| display_in(a, style)),
                ),
            };
            Binding {
                id: action.id,
                label: action.label,
                group: action.group,
                display,
                default_display,
                customized,
                accelerator,
                kind,
            }
        })
        .collect()
}

/// The accelerator an action is bound to, with the user's override if it has one.
fn effective(
    action: &Action,
    kind: Kind,
    overrides: &BTreeMap<String, String>,
    style: Style,
) -> Option<String> {
    match (kind, overrides.get(action.id)) {
        (Kind::Custom, Some(custom)) => Some(custom.trim())
            .filter(|a| !a.is_empty())
            .map(str::to_owned),
        _ => default(action, style).map(str::to_owned),
    }
}

/// The keys of a command line action, as `style` writes them: `⌥→` on a Mac, `Alt+→` elsewhere.
fn keys_in(keys: &str, style: Style) -> String {
    if style == Style::Mac {
        return keys.to_owned();
    }
    let mut out = String::new();
    for c in keys.chars() {
        match c {
            '⌘' | '⌃' => out.push_str("Ctrl+"),
            '⌥' => out.push_str("Alt+"),
            '⇧' => out.push_str("Shift+"),
            '⇥' => out.push_str("Tab"),
            '↩' => out.push_str("Enter"),
            '⌫' => out.push_str("Backspace"),
            c => out.push(c),
        }
    }
    out
}

/// Looks up the label and accelerator of an action for building its menu item.
pub fn find<'a>(bindings: &'a [Binding], id: &str) -> &'a Binding {
    bindings
        .iter()
        .find(|binding| binding.id == id)
        .unwrap_or_else(|| panic!("unknown action {id}"))
}

/// Whether `id` names a menu action the user can rebind (SET-05).
fn rebindable_in(style: Style, id: &str) -> bool {
    actions(style).any(|(action, kind)| action.id == id && kind == Kind::Custom)
}

/// A key combination: a key and the modifiers held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Chord {
    cmd: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    /// The key's name in `KEYS`, or a letter, digit or function key such as `T`, `1` or `F5`.
    key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Named(&'static str),
    Char(char),
    Function(u8),
}

/// Keys by their name in an accelerator, with the other names and glyphs they go by. Letters,
/// digits and function keys are matched apart.
const KEYS: &[(&str, &[&str])] = &[
    ("Comma", &[","]),
    ("Period", &["."]),
    ("Slash", &["/"]),
    ("Backslash", &["\\"]),
    ("Semicolon", &[";"]),
    ("Quote", &["'"]),
    ("Backquote", &["`"]),
    ("BracketLeft", &["["]),
    ("BracketRight", &["]"]),
    ("Minus", &["-"]),
    ("Equal", &["="]),
    ("Enter", &["Return", "↩"]),
    ("Tab", &["⇥"]),
    ("Space", &[]),
    ("Backspace", &["⌫"]),
    ("Delete", &["⌦"]),
    ("Escape", &["Esc", "⎋"]),
    ("Up", &["ArrowUp", "↑"]),
    ("Down", &["ArrowDown", "↓"]),
    ("Left", &["ArrowLeft", "←"]),
    ("Right", &["ArrowRight", "→"]),
    ("Home", &["↖"]),
    ("End", &["↘"]),
    ("PageUp", &["⇞"]),
    ("PageDown", &["⇟"]),
];

impl Chord {
    /// Reads `Cmd+Alt+T`, with any of the modifier names menus use (`CmdOrCtrl`, `Option`, …),
    /// or the glyphs the sheet shows, `⌥⌘T`. Off the Mac, ⌘ is Ctrl, as `CmdOrCtrl` is there.
    fn parse(text: &str, style: Style) -> Result<Self, String> {
        let text = text.trim();
        let glyphs: Vec<char> = text.chars().collect();
        let glyph_form =
            !text.contains('+') && glyphs.len() > 1 && matches!(glyphs[0], '⌘' | '⌃' | '⌥' | '⇧');
        let (modifiers, key): (Vec<String>, &str) = if glyph_form {
            let count = glyphs
                .iter()
                .take_while(|c| matches!(c, '⌘' | '⌃' | '⌥' | '⇧'))
                .count();
            let key_start = text
                .char_indices()
                .nth(count)
                .map_or(text.len(), |(i, _)| i);
            (
                glyphs[..count].iter().map(char::to_string).collect(),
                &text[key_start..],
            )
        } else {
            let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
            let key = parts.pop().unwrap_or_default();
            (parts.into_iter().map(str::to_owned).collect(), key)
        };

        let mut chord = Chord {
            cmd: false,
            ctrl: false,
            alt: false,
            shift: false,
            key: parse_key(key)?,
        };
        for modifier in &modifiers {
            let flag = match modifier.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "cmdorctrl" | "commandorcontrol" | "cmdorcontrol"
                | "commandorctrl" | "super" | "meta" | "⌘" => &mut chord.cmd,
                "ctrl" | "control" | "⌃" => &mut chord.ctrl,
                "alt" | "option" | "opt" | "⌥" => &mut chord.alt,
                "shift" | "⇧" => &mut chord.shift,
                "" => return Err("has an empty part".into()),
                _ => {
                    return Err(format!(
                        "“{modifier}” isn’t a modifier: use Cmd, Ctrl, Alt or Shift"
                    ))
                }
            };
            *flag = true;
        }
        if style == Style::Pc && chord.cmd {
            chord.cmd = false;
            chord.ctrl = true;
        }
        Ok(chord)
    }

    /// Whether a menu item may have it: with ⌘, ⌃ or ⌥, or a function key. Anything else would
    /// take a key needed for typing.
    fn bindable(self) -> bool {
        self.cmd || self.ctrl || self.alt || matches!(self.key, Key::Function(_))
    }
}

fn parse_key(key: &str) -> Result<Key, String> {
    if key.is_empty() {
        return Err("names no key".into());
    }
    let upper = key.to_ascii_uppercase();
    let bare = upper
        .strip_prefix("KEY")
        .or_else(|| upper.strip_prefix("DIGIT"))
        .filter(|rest| rest.len() == 1)
        .unwrap_or(&upper);
    let mut chars = bare.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphanumeric() {
            return Ok(Key::Char(c));
        }
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=24).contains(&n) {
            return Ok(Key::Function(n));
        }
    }
    KEYS.iter()
        .find(|(name, aliases)| {
            name.eq_ignore_ascii_case(key) || aliases.iter().any(|a| a.eq_ignore_ascii_case(key))
        })
        .map(|(name, _)| Key::Named(name))
        .ok_or_else(|| format!("“{key}” isn’t a key Twominal knows"))
}

impl std::fmt::Display for Chord {
    /// The accelerator in menu syntax, modifiers in one order: `Cmd+Shift+BracketLeft`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (on, name) in [
            (self.cmd, "Cmd"),
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        match self.key {
            Key::Named(name) => f.write_str(name),
            Key::Char(c) => write!(f, "{c}"),
            Key::Function(n) => write!(f, "F{n}"),
        }
    }
}

/// Reads an accelerator the user wrote and gives it in one form, e.g. `cmd+opt+t` and `⌥⌘T` both
/// as `Cmd+Alt+T`. Says what is wrong otherwise.
fn parse(accelerator: &str, style: Style) -> Result<String, String> {
    let chord = Chord::parse(accelerator, style)?;
    if !chord.bindable() {
        return Err(match style {
            Style::Mac => "needs ⌘, ⌃ or ⌥, unless it is a function key".into(),
            Style::Pc => "needs Ctrl or Alt, unless it is a function key".into(),
        });
    }
    Ok(chord.to_string())
}

/// An action that already has a key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Taken {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}

/// The action other than `id` that `accelerator` already belongs to, if any: a menu item with
/// the overrides applied, a standard macOS item, or a key of the smart command line.
fn taken_by(
    overrides: &BTreeMap<String, String>,
    id: &str,
    chord: Chord,
    style: Style,
) -> Option<Taken> {
    actions(style)
        .filter(|(action, _)| action.id != id)
        .find_map(|(action, kind)| {
            let keys: Vec<String> = match kind {
                Kind::Key => action
                    .key_accelerators
                    .iter()
                    .map(|&k| k.to_owned())
                    .collect(),
                _ => effective(action, kind, overrides, style)
                    .into_iter()
                    .collect(),
            };
            keys.iter()
                .any(|key| Chord::parse(key, style).is_ok_and(|other| other == chord))
                .then_some(Taken {
                    id: action.id,
                    label: action.label,
                    kind,
                })
        })
}

/// Why a binding was refused, as the Settings window shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BindError {
    pub message: String,
    /// Another menu item has the key; binding it again with `replace` unbinds that one.
    pub conflict: Option<Taken>,
}

/// The overrides with action `id` bound to `accelerator`: `None` restores its default, `""`
/// unbinds it. When another menu item has the key, `replace` unbinds that one; without it, the
/// binding is refused and says which. A key of a standard item or of the smart command line is
/// never given away.
pub fn bind(
    overrides: &BTreeMap<String, String>,
    id: &str,
    accelerator: Option<&str>,
    replace: bool,
) -> Result<BTreeMap<String, String>, BindError> {
    bind_in(Style::HERE, overrides, id, accelerator, replace)
}

fn bind_in(
    style: Style,
    overrides: &BTreeMap<String, String>,
    id: &str,
    accelerator: Option<&str>,
    replace: bool,
) -> Result<BTreeMap<String, String>, BindError> {
    let refuse = |message: String| BindError {
        message,
        conflict: None,
    };
    let Some((action, kind)) = actions(style).find(|(action, _)| action.id == id) else {
        return Err(refuse(format!("There is no action {id}.")));
    };
    if kind != Kind::Custom {
        return Err(refuse(format!("{} can’t be changed.", action.label)));
    }
    let wanted = match accelerator.map(str::trim) {
        None => default(action, style).map(str::to_owned),
        Some("") => None,
        Some(text) => {
            Some(parse(text, style).map_err(|why| refuse(format!("The shortcut {why}.")))?)
        }
    };
    let mut next = overrides.clone();
    if let Some(wanted) = &wanted {
        let chord = Chord::parse(wanted, style).map_err(refuse)?;
        if let Some(taken) = taken_by(overrides, id, chord, style) {
            if taken.kind == Kind::Custom && replace {
                next.insert(taken.id.to_owned(), String::new());
            } else {
                let message = format!("{}.", clash(wanted, &taken, style));
                let conflict = (taken.kind == Kind::Custom).then_some(taken);
                return Err(BindError { message, conflict });
            }
        }
    }
    let default = default(action, style).and_then(|a| Chord::parse(a, style).ok());
    let wanted_chord = wanted.as_deref().and_then(|a| Chord::parse(a, style).ok());
    if wanted_chord == default {
        next.remove(id);
    } else {
        next.insert(id.to_owned(), wanted.unwrap_or_default());
    }
    Ok(next)
}

/// Makes the overrides from the settings file valid (SET-03, SET-05): each one that names no
/// menu action, isn't an accelerator, or takes another action's key is dropped, so its action
/// keeps its default. Says what was dropped and why, by action id. Of two overrides that take one
/// key, the first in order goes.
pub fn sanitize(overrides: &mut BTreeMap<String, String>) -> Vec<(String, String)> {
    sanitize_in(Style::HERE, overrides)
}

fn sanitize_in(style: Style, overrides: &mut BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut dropped = Vec::new();
    let ids: Vec<String> = overrides.keys().cloned().collect();
    for id in ids {
        let value = overrides[&id].clone();
        let problem = if !rebindable_in(style, &id) {
            Some("isn’t a menu action that can be rebound".to_owned())
        } else if value.trim().is_empty() {
            overrides.insert(id.clone(), String::new());
            None
        } else {
            match parse(&value, style) {
                Ok(canonical) => {
                    overrides.insert(id.clone(), canonical);
                    None
                }
                Err(why) => Some(why),
            }
        };
        if let Some(problem) = problem {
            overrides.remove(&id);
            dropped.push((id, problem));
        }
    }
    // Drop one override at a time, since dropping one brings its default back.
    loop {
        let found = overrides.iter().find_map(|(id, value)| {
            let chord = Chord::parse(value, style).ok()?;
            taken_by(overrides, id, chord, style).map(|taken| (id.clone(), value.clone(), taken))
        });
        let Some((id, value, taken)) = found else {
            break;
        };
        overrides.remove(&id);
        dropped.push((id, clash(&value, &taken, style)));
    }
    dropped
}

/// Says which action already has `accelerator`.
fn clash(accelerator: &str, taken: &Taken, style: Style) -> String {
    let keys = display_in(accelerator, style);
    match taken.kind {
        Kind::Custom => format!("{keys} is already {}", taken.label),
        Kind::Predefined => format!("{keys} is {}, which can’t be changed", taken.label),
        Kind::Key => format!("{keys} is the command line’s {}", taken.label),
    }
}

/// Renders an accelerator as `style` shows one: in macOS glyphs, modifiers in the standard ⌃⌥⇧⌘
/// order, or as `Ctrl+Shift+T`.
fn display_in(accelerator: &str, style: Style) -> String {
    if style == Style::Pc {
        return match Chord::parse(accelerator, style) {
            Ok(chord) => pc_display(chord),
            Err(_) => accelerator.to_owned(),
        };
    }
    let mut parts: Vec<&str> = accelerator.split('+').map(str::trim).collect();
    let key = parts.pop().unwrap_or_default();
    let has = |names: &[&str]| {
        parts
            .iter()
            .any(|part| names.iter().any(|name| part.eq_ignore_ascii_case(name)))
    };

    let mut out = String::new();
    for (names, glyph) in [
        (&["Ctrl", "Control"][..], '⌃'),
        (&["Alt", "Option"][..], '⌥'),
        (&["Shift"][..], '⇧'),
        (
            &[
                "Cmd",
                "Command",
                "CmdOrCtrl",
                "CommandOrControl",
                "Super",
                "Meta",
            ][..],
            '⌘',
        ),
    ] {
        if has(names) {
            out.push(glyph);
        }
    }
    out.push_str(&key_glyph(key));
    out
}

/// A chord as Linux and Windows show one: `Ctrl+Shift+T`, `Ctrl+Page Up`.
fn pc_display(chord: Chord) -> String {
    let mut out = String::new();
    for (on, name) in [
        (chord.ctrl || chord.cmd, "Ctrl+"),
        (chord.alt, "Alt+"),
        (chord.shift, "Shift+"),
    ] {
        if on {
            out.push_str(name);
        }
    }
    match chord.key {
        Key::Char(c) => out.push(c),
        Key::Function(n) => out.push_str(&format!("F{n}")),
        Key::Named(name) => out.push_str(match name {
            "Escape" => "Esc",
            "PageUp" => "Page Up",
            "PageDown" => "Page Down",
            "Up" | "Down" | "Left" | "Right" | "Enter" | "Tab" | "Space" | "Backspace"
            | "Delete" | "Home" | "End" => name,
            other => return out + &key_glyph(other),
        }),
    }
    out
}

fn key_glyph(key: &str) -> String {
    let named = match key {
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Slash" => "/",
        "Backslash" => "\\",
        "Comma" => ",",
        "Period" => ".",
        "Semicolon" => ";",
        "Quote" => "'",
        "Backquote" => "`",
        "Minus" => "-",
        "Equal" => "=",
        "Enter" | "Return" => "↩",
        "Tab" => "⇥",
        "Space" => "Space",
        "Backspace" => "⌫",
        "Delete" => "⌦",
        "Escape" | "Esc" => "⎋",
        "ArrowUp" | "Up" => "↑",
        "ArrowDown" | "Down" => "↓",
        "ArrowLeft" | "Left" => "←",
        "ArrowRight" | "Right" => "→",
        "Home" => "↖",
        "End" => "↘",
        "PageUp" => "⇞",
        "PageDown" => "⇟",
        _ => {
            let bare = key
                .strip_prefix("Key")
                .or_else(|| key.strip_prefix("Digit"))
                .unwrap_or(key);
            return bare.to_uppercase();
        }
    };
    named.to_owned()
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::str::FromStr;

    use muda::accelerator::Accelerator;

    // The Mac's shortcuts, on any computer; `pc` has the others'.
    fn bindings(overrides: &BTreeMap<String, String>) -> Vec<Binding> {
        bindings_in(Style::Mac, overrides)
    }
    fn display(accelerator: &str) -> String {
        display_in(accelerator, Style::Mac)
    }
    fn parse(accelerator: &str) -> Result<String, String> {
        super::parse(accelerator, Style::Mac)
    }
    fn bind(
        overrides: &BTreeMap<String, String>,
        id: &str,
        accelerator: Option<&str>,
        replace: bool,
    ) -> Result<BTreeMap<String, String>, BindError> {
        bind_in(Style::Mac, overrides, id, accelerator, replace)
    }
    fn sanitize(overrides: &mut BTreeMap<String, String>) -> Vec<(String, String)> {
        sanitize_in(Style::Mac, overrides)
    }

    #[test]
    fn every_default_accelerator_parses_and_none_collide() {
        for style in [Style::Mac, Style::Pc] {
            let mut seen = HashSet::new();
            for binding in bindings_in(style, &BTreeMap::new()) {
                let Some(accelerator) = binding.accelerator else {
                    continue;
                };
                Accelerator::from_str(&accelerator).unwrap_or_else(|err| {
                    panic!("{}: {accelerator:?} does not parse: {err}", binding.id)
                });
                let chord = Chord::parse(&accelerator, style).unwrap();
                assert!(
                    seen.insert(chord),
                    "{style:?}: {} reuses {accelerator}",
                    binding.id
                );
                assert_eq!(
                    taken_by(&BTreeMap::new(), binding.id, chord, style),
                    None,
                    "{style:?}: {} takes a key of the command line's",
                    binding.id
                );
            }
        }
    }

    #[test]
    fn this_computer_has_its_own_style() {
        let here = super::bindings(&BTreeMap::new());
        for style in [Style::Mac, Style::Pc] {
            let theirs = bindings_in(style, &BTreeMap::new());
            assert_eq!(Style::HERE == style, theirs == here, "{style:?}");
        }
    }

    #[test]
    fn default_shortcuts_are_the_ones_mac_apps_use() {
        // USA-02: the standard keys, the ones Terminal.app and Safari use for windows and tabs,
        // and Terminal.app's for scrolling.
        let bindings = bindings(&BTreeMap::new());
        for (id, keys) in [
            ("settings", "⌘,"),
            ("new-window", "⌘N"),
            ("new-tab", "⌘T"),
            ("close-tab", "⌘W"),
            ("close-window", "⇧⌘W"),
            ("minimize", "⌘M"),
            ("fullscreen", "⌃⌘F"),
            ("hide", "⌘H"),
            ("quit", "⌘Q"),
            ("copy", "⌘C"),
            ("paste", "⌘V"),
            ("select-all", "⌘A"),
            ("undo", "⌘Z"),
            ("redo", "⇧⌘Z"),
            ("find", "⌘F"),
            ("find-next", "⌘G"),
            ("find-previous", "⇧⌘G"),
            ("show-next-tab", "⌃⇥"),
            ("show-prev-tab", "⌃⇧⇥"),
            ("next-tab", "⇧⌘]"),
            ("prev-tab", "⇧⌘["),
            ("select-tab-1", "⌘1"),
            ("select-tab-9", "⌘9"),
            ("always-show-tab-bar", "⇧⌘T"),
            ("zoom-reset", "⌘0"),
            ("scroll-to-top", "⌘↖"),
            ("scroll-to-bottom", "⌘↘"),
            ("page-up", "⌘⇞"),
            ("page-down", "⌘⇟"),
        ] {
            assert_eq!(find(&bindings, id).display.as_deref(), Some(keys), "{id}");
        }
        assert_eq!(find(&bindings, "select-tab-9").label, "Go to Last Tab");
        assert_eq!(find(&bindings, "show-next-tab").label, "Show Next Tab");
        for id in ["move-tab-to-new-window", "merge-all-windows"] {
            assert_eq!(
                find(&bindings, id).kind,
                Kind::Custom,
                "{id} can be given a key"
            );
        }
    }

    #[test]
    fn display_uses_macos_glyph_order() {
        assert_eq!(display("CmdOrCtrl+Shift+BracketLeft"), "⇧⌘[");
        assert_eq!(display("CmdOrCtrl+Slash"), "⌘/");
        assert_eq!(display("Ctrl+CmdOrCtrl+F"), "⌃⌘F");
        assert_eq!(display("CmdOrCtrl+Alt+H"), "⌥⌘H");
        assert_eq!(display("CmdOrCtrl+1"), "⌘1");
        assert_eq!(display("CmdOrCtrl+Equal"), "⌘=");
        assert_eq!(display("Shift+Alt+KeyT"), "⌥⇧T");
    }

    #[test]
    fn overrides_rebind_and_unbind_custom_actions_only() {
        let overrides = BTreeMap::from([
            ("new-tab".to_owned(), "CmdOrCtrl+Alt+T".to_owned()),
            ("close-tab".to_owned(), String::new()),
            ("quit".to_owned(), "CmdOrCtrl+X".to_owned()),
        ]);
        let bindings = bindings(&overrides);
        assert_eq!(find(&bindings, "new-tab").display.as_deref(), Some("⌥⌘T"));
        assert_eq!(find(&bindings, "close-tab").accelerator, None);
        assert_eq!(find(&bindings, "quit").display.as_deref(), Some("⌘Q"));
    }

    #[test]
    fn command_line_keys_are_listed_but_not_rebound() {
        let overrides = BTreeMap::from([("yank".to_owned(), "CmdOrCtrl+Y".to_owned())]);
        let bindings = bindings(&overrides);
        let yank = find(&bindings, "yank");
        assert_eq!(
            (yank.accelerator.as_deref(), yank.display.as_deref()),
            (None, Some("⌃Y"))
        );
        assert_eq!(yank.group, COMMAND_LINE);
        // In Appendix A's order, around the menu's Undo and Redo.
        let ids: Vec<&str> = bindings
            .iter()
            .filter(|binding| binding.group == COMMAND_LINE && binding.display.is_some())
            .map(|binding| binding.id)
            .collect();
        let at = |id: &str| ids.iter().position(|found| *found == id).unwrap();
        assert!(at("accept-suggestion") == 0 && at("yank") < at("undo"));
        assert!(at("redo") < at("toggle-sudo") && at("space-unexpanded") == ids.len() - 1);
    }
    #[test]
    fn accelerators_are_read_in_any_spelling_and_written_in_one() {
        for (given, canonical) in [
            ("cmd+opt+t", "Cmd+Alt+T"),
            ("⌥⌘T", "Cmd+Alt+T"),
            ("CmdOrCtrl+Shift+BracketLeft", "Cmd+Shift+BracketLeft"),
            ("⇧⌘[", "Cmd+Shift+BracketLeft"),
            ("Ctrl+Cmd+F", "Cmd+Ctrl+F"),
            ("Command+KeyT", "Cmd+T"),
            ("Cmd+Digit1", "Cmd+1"),
            (" Control + Option + ArrowUp ", "Ctrl+Alt+Up"),
            ("Cmd+,", "Cmd+Comma"),
            ("F5", "F5"),
            ("Shift+F12", "Shift+F12"),
        ] {
            assert_eq!(parse(given).as_deref(), Ok(canonical), "{given}");
        }
        for bad in [
            "T", "Shift+T", "Space", "Hyper+T", "Cmd+Foo", "Cmd+", "", "Cmd++", "F25",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn every_key_twominal_writes_is_one_the_menu_accepts() {
        let mut keys: Vec<String> = KEYS.iter().map(|(name, _)| (*name).to_owned()).collect();
        keys.extend(('A'..='Z').chain('0'..='9').map(String::from));
        keys.extend((1..=24).map(|n| format!("F{n}")));
        for key in keys {
            let canonical = parse(&format!("Cmd+Shift+{key}")).unwrap();
            Accelerator::from_str(&canonical)
                .unwrap_or_else(|err| panic!("{canonical} does not parse: {err}"));
            assert!(!display(&canonical).is_empty());
        }
        for action in ACTIONS {
            for key in action.key_accelerators {
                assert!(
                    Chord::parse(key, Style::Mac).is_ok(),
                    "{}: {key}",
                    action.id
                );
            }
        }
    }

    #[test]
    fn binding_a_taken_key_names_the_action_that_has_it() {
        let none = BTreeMap::new();
        let error = bind(&none, "new-tab", Some("Cmd+W"), false).unwrap_err();
        assert_eq!(error.message, "⌘W is already Close Tab.");
        assert_eq!(error.conflict.map(|taken| taken.id), Some("close-tab"));

        let replaced = bind(&none, "new-tab", Some("Cmd+W"), true).unwrap();
        let bound = bindings(&replaced);
        assert_eq!(find(&bound, "new-tab").display.as_deref(), Some("⌘W"));
        assert_eq!(find(&bound, "close-tab").accelerator, None, "unbound");

        let quit = bind(&none, "new-tab", Some("Cmd+Q"), true).unwrap_err();
        assert_eq!(quit.message, "⌘Q is Quit Twominal, which can’t be changed.");
        assert_eq!(quit.conflict, None);
        let history = bind(&none, "find", Some("Ctrl+R"), true).unwrap_err();
        assert_eq!(
            history.message,
            "⌃R is the command line’s Interactive History Search."
        );
        assert!(
            bind(&none, "yank", Some("Cmd+Y"), false).is_err(),
            "not a menu item"
        );
        assert!(bind(&none, "new-tab", Some("T"), false).is_err());
    }

    #[test]
    fn binding_resets_unbinds_and_keeps_only_real_changes() {
        let none = BTreeMap::new();
        let moved = bind(&none, "new-tab", Some("⌥⌘T"), false).unwrap();
        assert_eq!(moved.get("new-tab").map(String::as_str), Some("Cmd+Alt+T"));
        assert!(find(&bindings(&moved), "new-tab").customized);

        let reset = bind(&moved, "new-tab", None, false).unwrap();
        assert!(reset.is_empty(), "the default needs no override");
        let same = bind(&none, "new-tab", Some("CmdOrCtrl+T"), false).unwrap();
        assert!(same.is_empty());

        let unbound = bind(&none, "find", Some(""), false).unwrap();
        assert_eq!(unbound.get("find").map(String::as_str), Some(""));
        assert_eq!(find(&bindings(&unbound), "find").accelerator, None);
        assert_eq!(
            find(&bindings(&unbound), "find").default_display.as_deref(),
            Some("⌘F")
        );
    }

    #[test]
    fn overrides_from_the_file_that_clash_or_make_no_sense_are_dropped() {
        let mut overrides = BTreeMap::from([
            ("new-tab".to_owned(), "cmd+n".to_owned()),
            ("new-window".to_owned(), "cmd+t".to_owned()),
            ("find".to_owned(), "Cmd+W".to_owned()),
            ("copy-mode".to_owned(), "Hyper+C".to_owned()),
            ("quit".to_owned(), "Cmd+K".to_owned()),
            ("bogus".to_owned(), "Cmd+K".to_owned()),
            ("zoom-in".to_owned(), "Ctrl+R".to_owned()),
            ("select-all".to_owned(), " ".to_owned()),
        ]);
        let dropped = sanitize(&mut overrides);
        let ids: Vec<&str> = dropped.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["bogus", "copy-mode", "quit", "find", "zoom-in"]);
        assert_eq!(dropped[3].1, "⌘W is already Close Tab");
        assert_eq!(
            dropped[4].1,
            "⌃R is the command line’s Interactive History Search"
        );
        assert_eq!(
            overrides,
            BTreeMap::from([
                ("new-tab".to_owned(), "Cmd+N".to_owned()),
                ("new-window".to_owned(), "Cmd+T".to_owned()),
                ("select-all".to_owned(), String::new()),
            ]),
            "swapping two keys is fine, and a blank one unbinds"
        );
    }

    /// Off the Mac (USA-02): the keys of GNOME Terminal and Windows Terminal, written out.
    mod pc {
        use super::super::*;

        fn bindings(overrides: &BTreeMap<String, String>) -> Vec<Binding> {
            bindings_in(Style::Pc, overrides)
        }

        #[test]
        fn shortcuts_take_ctrl_with_shift_and_leave_ctrl_to_the_terminal() {
            let bindings = bindings(&BTreeMap::new());
            for (id, keys) in [
                ("new-window", "Ctrl+Shift+N"),
                ("new-tab", "Ctrl+Shift+T"),
                ("close-tab", "Ctrl+Shift+W"),
                ("copy", "Ctrl+Shift+C"),
                ("paste", "Ctrl+Shift+V"),
                ("find", "Ctrl+Shift+F"),
                ("settings", "Ctrl+,"),
                ("next-tab", "Ctrl+Page Down"),
                ("select-tab-3", "Alt+3"),
                ("zoom-in", "Ctrl+="),
                ("fullscreen", "F11"),
            ] {
                assert_eq!(find(&bindings, id).display.as_deref(), Some(keys), "{id}");
            }
            for binding in &bindings {
                if let Some(accelerator) = &binding.accelerator {
                    let chord = Chord::parse(accelerator, Style::Pc).unwrap();
                    assert!(!chord.cmd, "{}: no ⌘ off the Mac", binding.id);
                    let plain_ctrl = chord.ctrl && !chord.shift && !chord.alt;
                    assert!(
                        !(plain_ctrl
                            && matches!(chord.key, Key::Char(c) if c.is_ascii_alphabetic())),
                        "{} takes a control character from the terminal",
                        binding.id
                    );
                }
            }
        }

        #[test]
        fn only_items_linux_and_windows_have_are_listed() {
            let bindings = bindings(&BTreeMap::new());
            for id in ["cut", "hide", "hide-others"] {
                assert!(bindings.iter().all(|binding| binding.id != id), "{id}");
            }
            for id in ["paste", "minimize", "fullscreen", "quit"] {
                assert_eq!(
                    find(&bindings, id).kind,
                    Kind::Custom,
                    "{id} is the app's own"
                );
            }
            assert!(PC_DEFAULTS
                .iter()
                .all(|(id, _)| bindings.iter().any(|binding| binding.id == *id)));
        }

        #[test]
        fn command_line_keys_are_written_out() {
            let bindings = bindings(&BTreeMap::new());
            assert_eq!(
                find(&bindings, "accept-word").display.as_deref(),
                Some("Alt+→")
            );
            assert_eq!(
                find(&bindings, "previous-candidate").display.as_deref(),
                Some("Shift+Tab")
            );
            assert_eq!(
                find(&bindings, "delete-word").display.as_deref(),
                Some("Ctrl+W or Alt+Backspace")
            );
        }

        #[test]
        fn cmd_is_ctrl_and_clashes_are_named() {
            let none = BTreeMap::new();
            assert_eq!(
                super::super::parse("Cmd+Alt+T", Style::Pc).as_deref(),
                Ok("Ctrl+Alt+T")
            );
            assert_eq!(
                super::super::parse("Shift+T", Style::Pc),
                Err("needs Ctrl or Alt, unless it is a function key".into())
            );
            let moved = bind_in(Style::Pc, &none, "new-tab", Some("Ctrl+Alt+T"), false).unwrap();
            assert_eq!(moved.get("new-tab").map(String::as_str), Some("Ctrl+Alt+T"));
            assert_eq!(
                find(&bindings(&moved), "new-tab").display.as_deref(),
                Some("Ctrl+Alt+T")
            );
            let taken =
                bind_in(Style::Pc, &none, "new-tab", Some("Ctrl+Shift+W"), false).unwrap_err();
            assert_eq!(taken.message, "Ctrl+Shift+W is already Close Tab.");
            let history = bind_in(Style::Pc, &none, "find", Some("Ctrl+R"), true).unwrap_err();
            assert_eq!(
                history.message,
                "Ctrl+R is the command line’s Interactive History Search."
            );
            let mut file = BTreeMap::from([("cut".to_owned(), "Ctrl+Alt+X".to_owned())]);
            assert_eq!(
                sanitize_in(Style::Pc, &mut file).len(),
                1,
                "no Cut off the Mac"
            );
        }
    }
}
