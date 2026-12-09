//! Syntax highlighting (SCL-20 – SCL-23): the colours of the command being typed, by token; the
//! arguments that name existing files and directories; and the brackets and quotes that pair
//! up. The page asks after each change and keeps drawing what it had meanwhile (SCL-09).
//!
//! The shell's syntax comes from its adapter's lexer (`shell::words`, ARC-05). Whether a command
//! exists depends on what the shell reported (aliases, functions, builtins, its `PATH`) and on
//! the file system, which has a time limit. A word that can't be settled is left uncoloured,
//! never called unknown. An abbreviation where it would expand counts as a command (SCL-50).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use tauri::State;

use super::completion::Commands;
use super::history::resolve;
use super::utf16_offsets;
use crate::platform::{
    self,
    fs::{path_kind, with_deadline, Kind},
};
use crate::session::Sessions;
use crate::settings::{Abbreviation, SettingsStore};
use crate::shell::names::ShellNames;
use crate::shell::words::{lex, Role, Syntax, TokenKind, Word};

/// How long the file system may take to settle a line's commands and paths (SCL-09), keeping
/// highlighting within 20 ms of the keystroke (PERF-03).
const LOOKUP_TIMEOUT: Duration = Duration::from_millis(15);
/// At most this many words of a line are looked up.
const MAX_LOOKUPS: usize = 64;

/// How a stretch of the line looks; the page maps each to a theme colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// A command the shell would find.
    Command,
    /// A command it would not: shown in the error colour.
    Unknown,
    /// A keyword or a builtin.
    Keyword,
    Option,
    String,
    Variable,
    /// A pipe, separator or redirection.
    Operator,
    Comment,
    /// A syntax error.
    Error,
}

/// A line's highlighting. Offsets count UTF-16 code units, as the page's strings do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Highlight {
    /// `[start, end, style]`, in order and not overlapping.
    pub spans: Vec<(usize, usize, Style)>,
    /// `[start, end]` of each argument that names an existing file or directory (SCL-22).
    pub paths: Vec<(usize, usize)>,
    /// `[openStart, openEnd, closeStart, closeEnd]` of each bracket or quote and the one that
    /// closes it (SCL-23).
    pub pairs: Vec<[usize; 4]>,
}

/// What the session's shell would run, as far as it said, and where it runs.
pub struct Context<'a> {
    pub names: Option<&'a ShellNames>,
    pub path_env: Option<&'a str>,
    pub commands: &'a Commands,
    pub cwd: Option<&'a Path>,
    pub home: &'a Path,
    pub timeout: Duration,
    /// The user's abbreviations, which become commands as they expand (SCL-50).
    pub abbreviations: &'a [Abbreviation],
}

/// The highlighting of `text` typed at the session's prompt.
#[tauri::command]
pub async fn command_line_highlight(
    sessions: State<'_, Sessions>,
    commands: State<'_, Commands>,
    settings: State<'_, SettingsStore>,
    session: u64,
    text: String,
) -> Result<Highlight, String> {
    let names = sessions.shell_names(session);
    let syntax = super::syntax(sessions.adapter(session), names.as_deref());
    let path_env = sessions.shell_path(session);
    let cwd = sessions.cwd(session);
    let commands = commands.inner().clone();
    let abbreviations = settings.abbreviations();
    tauri::async_runtime::spawn_blocking(move || {
        let home = platform::home_dir();
        let context = Context {
            names: names.as_deref(),
            path_env: path_env.as_deref(),
            commands: &commands,
            cwd: cwd.as_deref(),
            home: &home,
            timeout: LOOKUP_TIMEOUT,
            abbreviations: &abbreviations,
        };
        highlight(&text, &syntax, &context)
    })
    .await
    .map_err(|err| err.to_string())
}

/// The highlighting of `line`, read as `syntax`.
pub fn highlight(line: &str, syntax: &Syntax, context: &Context) -> Highlight {
    let lexed = lex(line, syntax);
    let mut styles: Vec<Option<Style>> = vec![None; line.len()];
    let mut tokens = lexed.tokens;
    // Outer tokens first, so the ones inside them colour over them.
    tokens.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    for token in &tokens {
        styles[token.start..token.end].fill(Some(style_of(token.kind)));
    }
    let judged = judge(line, &lexed.words, context);
    for &(index, style) in &judged.commands {
        let word = &lexed.words[index];
        styles[word.start..word.end].fill(Some(style));
    }
    // An error stays in sight over a command, such as an unclosed quote in its name.
    for token in tokens.iter().filter(|t| t.kind == TokenKind::Error) {
        styles[token.start..token.end].fill(Some(Style::Error));
    }

    let utf16 = utf16_offsets(line);
    let mut spans: Vec<(usize, usize, Style)> = Vec::new();
    for (at, style) in styles.iter().enumerate() {
        let Some(style) = *style else { continue };
        match spans.last_mut() {
            Some(last) if last.1 == utf16[at] && last.2 == style => last.1 = utf16[at + 1],
            _ => spans.push((utf16[at], utf16[at + 1], style)),
        }
    }
    let paths = judged
        .paths
        .iter()
        .map(|&index| {
            let word = &lexed.words[index];
            (utf16[word.start], utf16[word.end])
        })
        .collect();
    let pairs = lexed
        .pairs
        .iter()
        .map(|pair| {
            [
                utf16[pair.open.0],
                utf16[pair.open.1],
                utf16[pair.close.0],
                utf16[pair.close.1],
            ]
        })
        .collect();
    Highlight {
        spans,
        paths,
        pairs,
    }
}

fn style_of(kind: TokenKind) -> Style {
    match kind {
        TokenKind::Keyword => Style::Keyword,
        TokenKind::Operator => Style::Operator,
        TokenKind::Comment => Style::Comment,
        TokenKind::String => Style::String,
        TokenKind::Variable => Style::Variable,
        TokenKind::Option => Style::Option,
        TokenKind::Error => Style::Error,
    }
}

/// The commands' styles and the arguments that name existing paths, by index into the words.
struct Judged {
    commands: Vec<(usize, Style)>,
    paths: Vec<usize>,
}

/// A question for the file system.
enum Lookup {
    /// Whether the command named so would run.
    Command { name: String, path: Option<PathBuf> },
    /// Whether the file or directory exists.
    Path(PathBuf),
}

/// Settles what the words are: each command found or not, each argument an existing path or
/// not. What the shell reported settles a command at once; the rest goes to the file system
/// together, under one time limit.
fn judge(line: &str, words: &[Word], context: &Context) -> Judged {
    let mut judged = Judged {
        commands: Vec::new(),
        paths: Vec::new(),
    };
    let names = context.names;
    // A lone directory path with a `/` runs as `cd` to it (SCL-67), however the shell is set.
    let alone = words.len() == 1 && line.trim() == &line[words[0].start..words[0].end];
    let mut lookups: Vec<(usize, Lookup)> = Vec::new();
    for (index, word) in words.iter().enumerate() {
        let text = word.text.as_str();
        if text.is_empty() || text.contains('\n') {
            continue;
        }
        match word.role {
            Role::Command => {
                // Where an abbreviation expands, it is as good as the command it becomes.
                let abbreviation = !word.quoted
                    && !word.expands
                    && !word.after_precommand
                    && context.abbreviations.iter().any(|a| a.name == text);
                if abbreviation {
                    judged.commands.push((index, Style::Command));
                    continue;
                }
                let defined_before = words[..index]
                    .iter()
                    .any(|other| other.role == Role::Definition && other.text == text);
                let reported = names.and_then(|names| {
                    if names.builtins.contains(text) && !names.functions.contains(text) {
                        Some(Style::Keyword)
                    } else if names.aliases.contains(text)
                        || names.functions.contains(text)
                        || suffix_alias(names, text)
                    {
                        Some(Style::Command)
                    } else {
                        None
                    }
                });
                // A name the shell reported counts even if it looks like a glob, as `[` does.
                if let Some(style) = reported {
                    judged.commands.push((index, style));
                } else if word.expands {
                    continue;
                } else if defined_before {
                    judged.commands.push((index, Style::Command));
                } else if lookups.len() < MAX_LOOKUPS {
                    let path = context
                        .cwd
                        .filter(|_| text.contains('/') || names.is_some_and(|n| n.autocd))
                        .map(|cwd| resolve(text, cwd, context.home));
                    let name = text.to_owned();
                    lookups.push((index, Lookup::Command { name, path }));
                }
            }
            Role::Argument | Role::Redirect if !word.expands && !text.starts_with('-') => {
                if let Some(cwd) = context.cwd.filter(|_| lookups.len() < MAX_LOOKUPS) {
                    lookups.push((index, Lookup::Path(resolve(text, cwd, context.home))));
                }
            }
            _ => {}
        }
    }
    if lookups.is_empty() {
        return judged;
    }

    let commands = context.commands.clone();
    let path_env = context.path_env.map(str::to_owned);
    let autocd = names.is_some_and(|names| names.autocd);
    let found = with_deadline(context.timeout, move || {
        lookups
            .into_iter()
            .map(|(index, lookup)| {
                let found = match lookup {
                    Lookup::Command { name, path } => {
                        let kind = path.as_deref().and_then(path_kind);
                        if name.contains('/') {
                            path.as_ref().map(|_| {
                                kind == Some((Kind::File, true))
                                    || (autocd || alone) && is_dir(kind)
                            })
                        } else if path_env.as_deref().is_some_and(|p| commands.find(p, &name))
                            || autocd && is_dir(kind)
                        {
                            Some(true)
                        } else {
                            path_env.as_ref().map(|_| false)
                        }
                    }
                    Lookup::Path(path) => Some(path.try_exists().unwrap_or(false)),
                };
                (index, found)
            })
            .collect::<Vec<_>>()
    });
    for (index, found) in found.unwrap_or_default() {
        let word = &words[index];
        match (word.role, found) {
            (Role::Command, Some(true)) => judged.commands.push((index, Style::Command)),
            (Role::Command, Some(false)) if may_be_unknown(line, word, context) => {
                judged.commands.push((index, Style::Unknown));
            }
            (Role::Argument | Role::Redirect, Some(true)) => judged.paths.push(index),
            _ => {}
        }
    }
    judged
}

fn is_dir(kind: Option<(Kind, bool)>) -> bool {
    matches!(kind, Some((Kind::Dir, _)))
}

/// Whether running `name` opens it with a zsh suffix alias: `README.md` with `alias -s md=…`.
fn suffix_alias(names: &ShellNames, name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(stem, suffix)| !stem.is_empty() && names.suffix_aliases.contains(suffix))
}

/// Whether a command word that wasn't found may be shown as unknown. Not when the shell hasn't
/// said all it would run, nor for words it reads specially: a job (`%1`), a history
/// substitution (`^old^new`), or a name starting with `_`, as completion's functions do, which
/// the shell leaves out of its list.
fn may_be_unknown(line: &str, word: &Word, context: &Context) -> bool {
    let raw = &line[word.start..word.end];
    if raw.starts_with(['%', '^', '_']) {
        return false;
    }
    word.text.contains('/')
        || context.path_env.is_some() && context.names.is_some_and(|names| !names.truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::Adapter;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-highlight-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn executable(path: PathBuf) {
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A home with `bin/git`, `README.md`, `my file` and `src/`, and the shell's names.
    struct Fixture {
        dir: PathBuf,
        path_env: String,
        names: ShellNames,
        commands: Commands,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = temp_dir(name);
            fs::create_dir_all(dir.join("bin")).unwrap();
            fs::create_dir_all(dir.join("src")).unwrap();
            executable(dir.join("bin/git"));
            executable(dir.join("run.sh"));
            fs::write(dir.join("README.md"), b"").unwrap();
            fs::write(dir.join("my file"), b"").unwrap();
            let path_env = dir.join("bin").display().to_string();
            let names = ShellNames::parse("all\nfmkcd\nbcd\nb[\nbecho\nstxt");
            Self {
                dir,
                path_env,
                names,
                commands: Commands::default(),
            }
        }

        fn context(&self) -> Context<'_> {
            Context {
                names: Some(&self.names),
                path_env: Some(&self.path_env),
                commands: &self.commands,
                cwd: Some(&self.dir),
                home: &self.dir,
                timeout: Duration::from_secs(5),
                abbreviations: &[],
            }
        }

        fn highlight(&self, line: &str) -> Highlight {
            let syntax = Syntax {
                comments: true,
                ..Syntax::of(Adapter::Zsh)
            };
            highlight(line, &syntax, &self.context())
        }

        /// The styled texts of `line`.
        fn styles<'a>(&self, line: &'a str) -> Vec<(&'a str, Style)> {
            let utf16: Vec<u16> = line.encode_utf16().collect();
            let text = |a: usize, b: usize| {
                let start = String::from_utf16(&utf16[..a]).unwrap().len();
                let end = String::from_utf16(&utf16[..b]).unwrap().len();
                &line[start..end]
            };
            self.highlight(line)
                .spans
                .into_iter()
                .map(|(a, b, style)| (text(a, b), style))
                .collect()
        }

        fn style_of(&self, line: &str, word: &str) -> Option<Style> {
            self.styles(line)
                .into_iter()
                .find(|(text, _)| *text == word)
                .map(|(_, style)| style)
        }
    }

    #[test]
    fn unknown_commands_show_in_the_error_colour() {
        let fixture = Fixture::new("commands");
        // AT-06.
        assert_eq!(fixture.style_of("gti status", "gti"), Some(Style::Unknown));
        assert_eq!(fixture.style_of("git status", "git"), Some(Style::Command));
        // Aliases, functions and builtins count (SCL-21); builtins look like keywords.
        assert_eq!(fixture.style_of("ll", "ll"), Some(Style::Command));
        assert_eq!(fixture.style_of("mkcd x", "mkcd"), Some(Style::Command));
        assert_eq!(fixture.style_of("cd x", "cd"), Some(Style::Keyword));
        assert_eq!(fixture.style_of("[ -f x ]", "["), Some(Style::Keyword));
        // Paths, suffix aliases, and functions defined earlier on the line.
        assert_eq!(
            fixture.style_of("./run.sh", "./run.sh"),
            Some(Style::Command)
        );
        assert_eq!(
            fixture.style_of("./README.md", "./README.md"),
            Some(Style::Unknown)
        );
        assert_eq!(
            fixture.style_of("notes.txt", "notes.txt"),
            Some(Style::Command)
        );
        assert_eq!(fixture.style_of("f() { :; }; f", "f"), Some(Style::Command));
        // A lone directory path runs as `cd` to it (SCL-67); with more, only with `autocd`.
        assert_eq!(fixture.style_of("src/", "src/"), Some(Style::Command));
        assert_eq!(fixture.style_of(" ./src ", "./src"), Some(Style::Command));
        assert_eq!(fixture.style_of("src/ x", "src/"), Some(Style::Unknown));
        assert_eq!(fixture.style_of("nope/", "nope/"), Some(Style::Unknown));
        // Words the shell reads specially are never called unknown.
        for line in [
            "%1",
            "^a^b",
            "_private",
            "$EDITOR x",
            "!!",
            "~nobody/x",
            "=git",
        ] {
            let styles = fixture.styles(line);
            assert!(
                styles.iter().all(|(_, style)| *style != Style::Unknown),
                "{line}: {styles:?}"
            );
        }
        // Neither are any while the shell hasn't said what it runs.
        let context = Context {
            names: None,
            ..fixture.context()
        };
        let lone = highlight("gti", &Syntax::of(Adapter::Zsh), &context);
        assert!(lone.spans.is_empty());
        let truncated = ShellNames {
            truncated: true,
            ..ShellNames::default()
        };
        let context = Context {
            names: Some(&truncated),
            ..fixture.context()
        };
        assert!(highlight("gti", &Syntax::of(Adapter::Zsh), &context)
            .spans
            .is_empty());
        let found = highlight("git", &Syntax::of(Adapter::Zsh), &context);
        assert_eq!(found.spans, [(0, 3, Style::Command)]);
    }

    #[test]
    fn abbreviations_count_as_commands_where_they_expand() {
        let fixture = Fixture::new("abbreviations");
        let abbreviations = [Abbreviation {
            name: "gco".into(),
            expansion: "git checkout".into(),
            ..Abbreviation::default()
        }];
        let context = Context {
            abbreviations: &abbreviations,
            ..fixture.context()
        };
        let style_of = |line: &str, start: usize| {
            highlight(line, &Syntax::of(Adapter::Zsh), &context)
                .spans
                .into_iter()
                .find(|&(from, _, _)| from == start)
                .map(|(_, _, style)| style)
        };
        assert_eq!(
            style_of("gco", 0),
            Some(Style::Command),
            "not unknown before it expands"
        );
        assert_eq!(style_of("ls | gco main", 5), Some(Style::Command));
        assert_eq!(
            style_of("command gco", 8),
            Some(Style::Unknown),
            "`command` skips it"
        );
        assert_eq!(
            style_of("'gco'", 0),
            Some(Style::Unknown),
            "quoted, it doesn't expand"
        );
        assert_eq!(
            fixture.style_of("gco", "gco"),
            Some(Style::Unknown),
            "without it"
        );
    }

    #[test]
    fn every_kind_of_token_has_its_colour() {
        let fixture = Fixture::new("tokens");
        let line = r#"if git log -1 "$HOME" 'x' | cat > out; then echo "$(gti)" ${y}; fi # c"#;
        let styles = fixture.styles(line);
        for (text, style) in [
            ("if", Style::Keyword),
            ("git", Style::Command),
            ("-1", Style::Option),
            ("\"", Style::String),
            ("$HOME", Style::Variable),
            ("'x'", Style::String),
            (" | ", Style::Operator),
            ("cat", Style::Unknown),
            (">", Style::Operator),
            ("echo", Style::Keyword),
            ("$(", Style::Operator),
            ("gti", Style::Unknown),
            ("${y}", Style::Variable),
            ("# c", Style::Comment),
        ] {
            let found = styles
                .iter()
                .any(|&(t, s)| t.trim() == text.trim() && s == style);
            assert!(found, "{text:?} as {style:?} in {styles:?}");
        }
        // Syntax errors (SCL-20).
        assert_eq!(fixture.style_of("echo 'abc", "'"), Some(Style::Error));
        assert_eq!(fixture.style_of("ls )", ")"), Some(Style::Error));
        // A quoted command is still a command, but an unclosed quote in it stays an error.
        assert_eq!(
            fixture.style_of(r#""git" x"#, r#""git""#),
            Some(Style::Command)
        );
        assert_eq!(fixture.style_of(r#""git"#, "\""), Some(Style::Error));
    }

    #[test]
    fn existing_paths_are_underlined() {
        let fixture = Fixture::new("paths");
        let line = "cat README.md 'my file' ~/src missing -x > src/ < READ*";
        let highlight = fixture.highlight(line);
        let underlined: Vec<&str> = highlight.paths.iter().map(|&(a, b)| &line[a..b]).collect();
        assert_eq!(underlined, ["README.md", "'my file'", "~/src", "src/"]);
        // Without a directory to start from, nothing is underlined.
        let context = Context {
            cwd: None,
            ..fixture.context()
        };
        assert!(highlight_paths("cat README.md", &context).is_empty());
    }

    fn highlight_paths(line: &str, context: &Context) -> Vec<(usize, usize)> {
        highlight(line, &Syntax::default(), context).paths
    }

    #[test]
    fn offsets_count_utf16_code_units() {
        let fixture = Fixture::new("utf16");
        let line = "echo 'héllo 👋' \"$x\"";
        let highlight = fixture.highlight(line);
        let utf16: Vec<u16> = line.encode_utf16().collect();
        let texts: Vec<String> = highlight
            .spans
            .iter()
            .map(|&(a, b, _)| String::from_utf16(&utf16[a..b]).unwrap())
            .collect();
        assert_eq!(texts, ["echo", "'héllo 👋'", "\"", "$x", "\""]);
        let pairs: Vec<String> = highlight
            .pairs
            .iter()
            .map(|p| String::from_utf16(&utf16[p[0]..p[3]]).unwrap())
            .collect();
        assert_eq!(pairs, ["'héllo 👋'", "\"$x\""]);
    }

    /// PERF-03: each keystroke's highlighting, file system lookups included, well within the
    /// 20 ms from key press to frame, at the 95th percentile. Also the first keystroke of a new
    /// session, before the commands on the `PATH` are listed.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_highlighting_while_typing() {
        use crate::perf::bench::{report, report_once, Stats};
        use std::time::Instant;

        let dir = temp_dir("perf");
        fs::create_dir_all(dir.join("Documents")).unwrap();
        fs::write(dir.join("Documents/notes.txt"), b"").unwrap();
        let path_env =
            "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
        let commands = Commands::default();
        let context = Context {
            names: None,
            path_env: Some(path_env),
            commands: &commands,
            cwd: Some(&dir),
            home: &dir,
            timeout: LOOKUP_TIMEOUT,
            abbreviations: &[],
        };
        let syntax = Syntax::default();
        // Listing the commands on the PATH takes most of it, and may run past the lookups'
        // time limit, leaving that one keystroke's command uncoloured.
        let started = Instant::now();
        highlight("g", &syntax, &context);
        report_once(
            "highlight the first keystroke of a session",
            started.elapsed(),
        );
        let lines = [
            "git checkout main",
            "ls -la ~/Documents/notes.txt Documents/missing",
            "cargo test --release -- --ignored perf_",
            "gti status",
            "echo \"hello $USER\" | grep -i hello > out.txt",
        ];
        let mut samples = Vec::new();
        for line in lines {
            for end in (1..=line.len()).filter(|&end| line.is_char_boundary(end)) {
                let started = Instant::now();
                highlight(&line[..end], &syntax, &context);
                samples.push(started.elapsed());
            }
        }
        let stats = Stats::of(samples);
        report("highlight while typing", &stats);
        assert!(stats.p95 < Duration::from_millis(10), "{stats}");
    }
}
