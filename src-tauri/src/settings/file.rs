//! The settings file (SET-02): TOML, one table per section of the Settings window. It holds only
//! what the user changed; everything left out keeps its default (SET-04). Reading keeps every
//! valid value and names every invalid one, which keeps its default (SET-03). Writing changes
//! only the keys it is given, so the user's comments, order and layout stay as they were.
//!
//! Plain functions of text, without files: `SettingsStore` reads and writes the file.

use serde_json::Value;
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike};

use super::fields::{field, Field, Problem, FIELDS};
use super::Settings;

/// What a new settings file starts with.
pub const HEADER: &str = "\
# Twominal settings. Set only what you want to change: anything left out keeps its default.
# Twominal applies changes as soon as the file is saved, and Settings (⌘,) writes here too.
# Every setting and its default is listed in Twominal's README.
";

/// The settings a file's text gives, and what in it wasn't valid.
#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub settings: Settings,
    pub problems: Vec<Problem>,
}

/// Reads the file's text. Each valid value is kept; each invalid one keeps its default and is
/// named in the problems, as is anything that isn't a setting. Text that isn't TOML at all gives
/// where and why, e.g. `line 3, column 9: invalid key`.
pub fn parse(text: &str) -> Result<Parsed, String> {
    let doc: DocumentMut = text.parse().map_err(|err| syntax_error(text, &err))?;
    let mut settings = Settings::default();
    let mut problems = Vec::new();
    read_table(
        "",
        doc.as_table() as &dyn TableLike,
        &mut settings,
        &mut problems,
    );
    Ok(Parsed { settings, problems })
}

fn read_table(
    prefix: &str,
    table: &dyn TableLike,
    settings: &mut Settings,
    problems: &mut Vec<Problem>,
) {
    for (name, item) in table.iter() {
        let key = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}.{name}")
        };
        if let Some(field) = field(&key) {
            match to_json(item) {
                Some(value) => problems.extend(field.set(settings, &value)),
                None => problems.push(Problem::new(key, "has no value")),
            }
        } else if FIELDS
            .iter()
            .any(|field| field.key.starts_with(&format!("{key}.")))
        {
            match item.as_table_like() {
                Some(inner) => read_table(&key, inner, settings, problems),
                None => problems.push(Problem::new(key, "must be a table")),
            }
        } else {
            problems.push(Problem::new(key.clone(), unknown(&key)));
        }
    }
}

/// Says that `key` isn't a setting, and which one it may have meant: the setting of that name in
/// another section, such as `appearance.theme` for `theme`.
fn unknown(key: &str) -> String {
    let name = key.rsplit('.').next().unwrap_or(key);
    match FIELDS
        .iter()
        .find(|field| field.key.rsplit('.').next() == Some(name) && field.key != key)
    {
        Some(field) => format!("isn’t a setting; did you mean {}?", field.key),
        None => "isn’t a setting".into(),
    }
}

/// Where and why the text isn't TOML.
fn syntax_error(text: &str, err: &toml_edit::TomlError) -> String {
    let message = err.message().trim();
    let Some(span) = err.span() else {
        return message.to_owned();
    };
    let before = &text[..span.start.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    format!("line {line}, column {column}: {message}")
}

/// A TOML value as the JSON that `Field::set` checks.
fn to_json(item: &Item) -> Option<Value> {
    match item {
        Item::None => None,
        Item::Value(value) => Some(value_to_json(value)),
        Item::Table(table) => Some(Value::Object(
            table
                .iter()
                .filter_map(|(name, item)| Some((name.to_owned(), to_json(item)?)))
                .collect(),
        )),
        Item::ArrayOfTables(tables) => Some(Value::Array(
            tables
                .iter()
                .map(|table| to_json(&Item::Table(table.clone())).unwrap_or(Value::Null))
                .collect(),
        )),
    }
}

fn value_to_json(value: &toml_edit::Value) -> Value {
    use toml_edit::Value as V;
    match value {
        V::String(text) => Value::String(text.value().clone()),
        V::Integer(n) => Value::from(*n.value()),
        V::Float(n) => serde_json::Number::from_f64(*n.value()).map_or(Value::Null, Value::Number),
        V::Boolean(b) => Value::Bool(*b.value()),
        V::Datetime(d) => Value::String(d.value().to_string()),
        V::Array(array) => Value::Array(array.iter().map(value_to_json).collect()),
        V::InlineTable(table) => Value::Object(
            table
                .iter()
                .map(|(name, value)| (name.to_owned(), value_to_json(value)))
                .collect(),
        ),
    }
}

/// JSON as a TOML value; tables become inline tables.
fn to_toml(value: &Value) -> Option<toml_edit::Value> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match n.as_i64() {
            Some(n) => n.into(),
            None => n.as_f64()?.into(),
        },
        Value::String(text) => text.as_str().into(),
        Value::Array(items) => {
            let mut array = toml_edit::Array::new();
            for item in items.iter().filter_map(to_toml) {
                array.push(item);
            }
            array.into()
        }
        Value::Object(map) => {
            let mut table = InlineTable::new();
            for (name, value) in map {
                if let Some(value) = to_toml(value) {
                    table.insert(name, value);
                }
            }
            table.into()
        }
    })
}

/// The file's `text` with the settings of `keys` written as `settings` has them. One at its
/// default is taken out instead, and so is a table left empty. Nothing else changes. Text that
/// isn't TOML is left alone: its error comes back instead.
pub fn write(text: &str, settings: &Settings, keys: &[&str]) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|err| syntax_error(text, &err))?;
    let was_empty = doc.as_table().is_empty();
    let defaults = Settings::default();
    for field in keys.iter().filter_map(|key| field(key)) {
        let value = field.get(settings);
        if value == field.get(&defaults) {
            remove(&mut doc, field.key);
        } else {
            set(&mut doc, field, &value);
        }
    }
    keep_header_on_top(&mut doc, was_empty);
    Ok(doc.to_string())
}

/// The file's `text` with every setting of `section` taken out, so each has its default again,
/// as does anything else in the section's table.
pub fn restore(text: &str, section: &str) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|err| syntax_error(text, &err))?;
    doc.remove(section);
    Ok(doc.to_string())
}

/// A comment that opens a file with no settings yet stays on top once the first table comes:
/// toml_edit would otherwise write it after every table.
fn keep_header_on_top(doc: &mut DocumentMut, was_empty: bool) {
    let header = doc.trailing().as_str().unwrap_or_default().to_owned();
    if !was_empty || header.trim().is_empty() || doc.as_table().is_empty() {
        return;
    }
    doc.set_trailing("");
    doc.as_table_mut()
        .decor_mut()
        .set_prefix(format!("{}\n\n", header.trim_end()));
}

/// Writes `value` at the field's key, creating its tables as needed. A value already there keeps
/// the comment after it; a table already there is changed entry by entry, keeping its layout.
fn set(doc: &mut DocumentMut, field: &Field, value: &Value) {
    let path: Vec<&str> = field.key.split('.').collect();
    let (name, parents) = path.split_last().expect("a key has a name");
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    for parent in parents {
        let make = || {
            // A table without values of its own, like `appearance.colors` around
            // `[appearance.colors.dark]`, gets no header.
            let mut new = Table::new();
            new.set_implicit(true);
            Item::Table(new)
        };
        let item = table.entry(parent).or_insert_with(make);
        if item.as_table_like().is_none() {
            *item = make();
        }
        table = item.as_table_like_mut().expect("made a table");
    }

    let existing = table.get_mut(name);
    match (value, existing) {
        (Value::Object(entries), Some(item)) if item.as_table_like().is_some() => {
            let inner = item.as_table_like_mut().expect("a table");
            let gone: Vec<String> = inner
                .iter()
                .map(|(entry, _)| entry.to_owned())
                .filter(|entry| !entries.contains_key(entry))
                .collect();
            for entry in gone {
                inner.remove(&entry);
            }
            for (entry, value) in entries {
                let same = inner
                    .get(entry)
                    .and_then(to_json)
                    .is_some_and(|old| &old == value);
                if !same {
                    if let Some(value) = to_toml(value) {
                        replace_value(inner, entry, value);
                    }
                }
            }
        }
        (Value::Object(entries), _) => {
            let mut new = Table::new();
            for (entry, value) in entries {
                if let Some(value) = to_toml(value) {
                    new.insert(entry, Item::Value(value));
                }
            }
            table.insert(name, Item::Table(new));
        }
        (value, _) => {
            if let Some(value) = to_toml(value) {
                replace_value(table, name, value);
            }
        }
    }
}

/// Puts `value` at `name` in `table`, keeping the comment of the value it replaces.
fn replace_value(table: &mut dyn TableLike, name: &str, mut value: toml_edit::Value) {
    if let Some(old) = table.get_mut(name).and_then(Item::as_value_mut) {
        *value.decor_mut() = old.decor().clone();
        *old = value;
        return;
    }
    table.insert(name, Item::Value(value));
}

/// Takes the field's key out, and every table left empty by it, unless a comment goes with it.
fn remove(doc: &mut DocumentMut, key: &str) {
    fn remove_in(table: &mut dyn TableLike, path: &[&str]) {
        let Some((name, rest)) = path.split_first() else {
            return;
        };
        if rest.is_empty() {
            table.remove(name);
            return;
        }
        let Some(inner) = table.get_mut(name).and_then(Item::as_table_like_mut) else {
            return;
        };
        remove_in(inner, rest);
        let empty = inner.is_empty();
        let commented = table
            .get(name)
            .and_then(Item::as_table)
            .and_then(|inner| inner.decor().prefix())
            .and_then(|prefix| prefix.as_str())
            .is_some_and(|prefix| prefix.contains('#'));
        if empty && !commented {
            table.remove(name);
        }
    }
    let path: Vec<&str> = key.split('.').collect();
    remove_in(doc.as_table_mut(), &path);
}

/// The file's values as JSON by key, for comparing in tests.
#[cfg(test)]
fn values(text: &str) -> serde_json::Map<String, Value> {
    super::fields::values(&parse(text).unwrap().settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(problems: &[Problem]) -> Vec<&str> {
        problems
            .iter()
            .map(|problem| problem.key.as_str())
            .collect()
    }

    #[test]
    fn an_empty_file_or_the_header_gives_the_defaults() {
        for text in ["", HEADER] {
            let parsed = parse(text).unwrap();
            assert_eq!(parsed.settings, Settings::default());
            assert!(parsed.problems.is_empty());
        }
    }

    #[test]
    fn invalid_values_keep_their_default_and_are_named() {
        // AT-17: the app starts with the defaults for what is wrong, and says what it is.
        let parsed = parse(
            "[text]\nfont-size = 200\nfont-family = \"Menlo\"\n\n[appearance]\ntheme = \"blue\"\nanimations = \"off\"\n",
        )
        .unwrap();
        assert_eq!(parsed.settings.font.size, 13);
        assert_eq!(
            parsed.settings.font.family, "Menlo",
            "valid values are kept"
        );
        assert_eq!(parsed.settings.theme, super::super::ThemeSetting::System);
        assert_eq!(
            parsed.settings.animations,
            super::super::AnimationSetting::Off
        );
        assert_eq!(
            parsed.problems,
            [
                Problem::new("text.font-size", "must be a whole number from 8 to 72"),
                Problem::new("appearance.theme", "must be “system”, “dark” or “light”"),
            ]
        );
    }

    #[test]
    fn unknown_keys_and_misplaced_settings_are_named() {
        let parsed = parse(
            "theme = \"dark\"\n[text]\nfont-sise = 14\n[colours]\nx = 1\n[appearance]\ncolors = 3\n",
        )
        .unwrap();
        assert_eq!(
            parsed.problems,
            [
                Problem::new("theme", "isn’t a setting; did you mean appearance.theme?"),
                Problem::new("text.font-sise", "isn’t a setting"),
                Problem::new("colours", "isn’t a setting"),
                Problem::new("appearance.colors", "must be a table"),
            ]
        );
        assert_eq!(parsed.settings, Settings::default());
    }

    #[test]
    fn text_that_isnt_toml_says_where() {
        assert_eq!(
            parse("[text]\nfont-size = 14\nligatures = \n"),
            Err("line 3, column 13: string values must be quoted, expected literal string".into())
        );
        assert!(write("[text\n", &Settings::default(), &["text.font-size"]).is_err());
    }

    #[test]
    fn every_kind_of_setting_reads_from_its_table() {
        let text = r##"
[general]
show-splash = false
scrollback-lines = 5_000

[appearance]
theme = "dark"

[appearance.colors.dark]
term-bg = "#000000"

[text]
line-height = 1.5
font-features = { ss01 = true, calt = false }

[command-line.abbreviations]
gco = "git checkout"
L = { expansion = "| less", anywhere = true }

[vim]
enabled = false
escape-keys = "jk"

[keyboard.shortcuts]
new-tab = "Cmd+Alt+T"

[shell]
path = "/bin/bash"
when-exits = "keep"
"##;
        let parsed = parse(text).unwrap();
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        let s = parsed.settings;
        assert!(!s.show_splash);
        assert_eq!(s.scrollback_lines, 5_000);
        assert_eq!(
            s.colors.dark.get("term-bg").map(String::as_str),
            Some("#000000")
        );
        assert_eq!(s.font.line_height, 1.5);
        assert_eq!(s.font.features.get("calt"), Some(&false));
        assert_eq!(s.abbreviations.len(), 2);
        assert_eq!(
            s.command_line_editing,
            super::super::CommandLineEditing::Standard
        );
        assert_eq!(
            s.keymap.get("new-tab").map(String::as_str),
            // A `Cmd` means Ctrl off the Mac.
            Some(if crate::platform::COMMAND_KEY {
                "Cmd+Alt+T"
            } else {
                "Ctrl+Alt+T"
            })
        );
        assert_eq!(s.shell.as_deref(), Some("/bin/bash"));
        assert_eq!(s.when_shell_exits, super::super::ShellExit::Keep);
    }

    #[test]
    fn writing_changes_only_the_keys_given_and_keeps_comments() {
        let text = "\
# My settings
[text]
# The font I like
font-family = \"Menlo\"  # monospaced
font-size = 14 # big

# Vim, of course
[vim]
enabled = true
";
        let mut settings = parse(text).unwrap().settings;
        settings.font.size = 16;
        settings.theme = super::super::ThemeSetting::Dark;
        settings.vim_escape_keys = "jk".into(); // changed, but not asked to write
        let written = write(text, &settings, &["text.font-size", "appearance.theme"]).unwrap();
        assert_eq!(
            written,
            "\
# My settings
[text]
# The font I like
font-family = \"Menlo\"  # monospaced
font-size = 16 # big

# Vim, of course
[vim]
enabled = true

[appearance]
theme = \"dark\"
"
        );
    }

    #[test]
    fn a_setting_back_at_its_default_leaves_the_file() {
        let text = "[text]\nfont-size = 14\n\n[appearance]\ntheme = \"dark\"\n";
        let settings = Settings::default();
        assert_eq!(
            write(text, &settings, &["text.font-size"]).unwrap(),
            "\n[appearance]\ntheme = \"dark\"\n"
        );
        assert_eq!(
            write(text, &settings, &["text.font-size", "appearance.theme"]).unwrap(),
            ""
        );
        let commented = "# keep me\n[text]\nfont-size = 14\n";
        assert_eq!(
            write(commented, &settings, &["text.font-size"]).unwrap(),
            "# keep me\n[text]\n",
            "a table with a comment stays"
        );
    }

    #[test]
    fn a_new_file_keeps_its_header_on_top() {
        let mut settings = Settings {
            theme: super::super::ThemeSetting::Light,
            ..Settings::default()
        };
        settings.font.size = 15;
        let written = write(HEADER, &settings, &["appearance.theme", "text.font-size"]).unwrap();
        assert!(written.starts_with(HEADER), "{written}");
        assert!(written.ends_with("[appearance]\ntheme = \"light\"\n\n[text]\nfont-size = 15\n"));
        assert_eq!(parse(&written).unwrap().settings, settings);
    }

    #[test]
    fn tables_are_written_entry_by_entry() {
        let text = "\
[command-line.abbreviations]
# mine
gco = \"git checkout\"
gst = \"git status\"
";
        let mut settings = parse(text).unwrap().settings;
        settings.abbreviations.retain(|a| a.name != "gst");
        settings.abbreviations.push(super::super::Abbreviation {
            name: "L".into(),
            expansion: "| less".into(),
            description: String::new(),
            anywhere: true,
        });
        let written = write(text, &settings, &["command-line.abbreviations"]).unwrap();
        assert_eq!(
            written,
            "\
[command-line.abbreviations]
# mine
gco = \"git checkout\"
L = { anywhere = true, expansion = \"| less\" }
"
        );
        assert_eq!(values(&written), super::super::fields::values(&settings));

        let mut colors = Settings::default();
        colors
            .colors
            .dark
            .insert("term-bg".into(), "#000000".into());
        let written = write("", &colors, &["appearance.colors.dark"]).unwrap();
        assert_eq!(written, "[appearance.colors.dark]\nterm-bg = \"#000000\"\n");
        assert_eq!(parse(&written).unwrap().settings, colors);
        assert_eq!(
            write(&written, &Settings::default(), &["appearance.colors.dark"]).unwrap(),
            ""
        );
    }

    #[test]
    fn restoring_a_section_takes_out_its_table_only() {
        let text = "[text]\nfont-size = 14\n\n[vim]\nenabled = true\n";
        assert_eq!(restore(text, "text").unwrap(), "\n[vim]\nenabled = true\n");
        assert_eq!(restore(text, "shell").unwrap(), text);
        assert_eq!(
            keys(&parse(&restore(text, "vim").unwrap()).unwrap().problems),
            Vec::<&str>::new()
        );
    }
}
