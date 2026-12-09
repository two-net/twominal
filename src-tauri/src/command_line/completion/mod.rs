//! Tab completion (SCL-30 – SCL-36): the candidates for the word at the cursor, what each one
//! is, and what Tab does with them.
//!
//! The word is read with the shell's syntax (`context`). Depending on what it names, the
//! candidates are commands (`commands`) and the user's abbreviations, described as the user
//! described them (SCL-52), files and directories (`files`), options (`options`), variables, or
//! the arguments of common tools (`builtin`, `tools`). Typed text matches them in
//! the best way any of them allows (`matching`, SCL-34). With one candidate, or several whose
//! shared start goes beyond what was typed, Tab puts that into the line; otherwise the page
//! opens the completion menu (SCL-31). Inserted text is quoted the way the word is.
//!
//! Autosuggestions use the same engine in a quick mode (SCL-10): only candidates that start
//! with the typed text, only from sources that start no process, and no suffix after them. The
//! line is completed as Tab would complete it.

mod builtin;
mod commands;
mod context;
mod files;
pub mod matching;
mod options;
mod tools;

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::command_line::history::resolve;
use crate::platform::fs::with_deadline;
use crate::settings::Abbreviation;
use crate::shell::names::ShellNames;
use crate::shell::words::Syntax;
use builtin::{Args, Git, GitWant};
pub use commands::Commands;
pub use context::{command_at, word_at, CommandAt};
use context::{Quoting, Target, What};
use files::Filter;
use matching::{Matcher, Tier};
pub use options::ManPages;

/// Directories with more entries than this give no candidates, since the ones read might not
/// be all that match. Hidden entries count, so a directory of 10,000 files and some hidden ones
/// still completes (PERF-04).
const MAX_ENTRIES: usize = 50_000;
/// Characters a shell treats specially, escaped with a backslash in a completed name.
const SPECIAL: &str = "'\"\\$`&|;<>()*?[]{}!#~^";
/// At most this many candidates go to the page; `total` still counts them all.
const MAX_CANDIDATES: usize = 2_000;
/// How many of the first candidates are described from their manual pages, and in how long.
const DESCRIBED: usize = 48;
const DESCRIBE_BUDGET: Duration = Duration::from_millis(60);
/// How long reading a directory, a configuration file or git's refs may take (SCL-09).
const LOOKUP_TIMEOUT: Duration = Duration::from_millis(500);
/// How long each step of finding and reading a manual page may take.
const PAGE_TIMEOUT: Duration = Duration::from_secs(1);

/// What a candidate is, for the menu to show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Command,
    /// One of the user's abbreviations (SCL-52).
    Abbreviation,
    Directory,
    File,
    Option,
    Variable,
    /// Anything else: a branch, a host, a target, a subcommand.
    Value,
}

/// A candidate before it is quoted for the line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    /// What the typed text is matched against: a file's name, an option, a host.
    key: String,
    /// The whole word it completes, unquoted.
    value: String,
    display: String,
    description: String,
    kind: Kind,
    /// Nothing more follows in the word, so a space goes after it.
    finished: bool,
    /// Taken into the line as it is, never escaped, such as `$HOME`.
    verbatim: bool,
}

impl Item {
    /// A candidate that is the whole word.
    fn new(name: String, description: &str, kind: Kind, finished: bool) -> Self {
        Self {
            key: name.clone(),
            value: name.clone(),
            display: name,
            description: description.to_owned(),
            kind,
            finished,
            verbatim: false,
        }
    }
}

/// One candidate, as the menu shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// What replaces the word when it is chosen: quoted, with a `/` after a directory or a space
    /// after a finished word (SCL-31).
    pub text: String,
    pub display: String,
    pub description: String,
    pub kind: Kind,
}

/// The completion of the word at the cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    /// The word's start and the cursor, where candidates go: in bytes here, in UTF-16 code
    /// units for the page.
    pub start: usize,
    pub end: usize,
    /// What Tab puts there at once, if anything: the one candidate, or what they all start with
    /// (SCL-31). Otherwise Tab opens the menu.
    pub insert: Option<String>,
    pub candidates: Vec<Candidate>,
    /// How many candidates there are, even past the ones sent.
    pub total: usize,
}

/// A line to complete, and the session it is typed in.
pub struct Request<'a> {
    pub line: &'a str,
    /// Where the cursor is, in bytes.
    pub cursor: usize,
    pub syntax: &'a Syntax,
    pub cwd: &'a Path,
    pub home: &'a Path,
    pub path_env: Option<&'a str>,
    pub names: Option<&'a ShellNames>,
}

/// Where candidates come from, besides the file system.
pub struct Sources<'a> {
    pub commands: &'a Commands,
    pub man_pages: &'a ManPages,
    pub abbreviations: &'a [Abbreviation],
}

/// The completion of the word at the cursor, or `None` where there is no word to complete, as in
/// a comment or a word the shell expands. A word with no candidates gets an empty completion,
/// so the menu can say there are none.
pub fn complete(request: &Request, sources: &Sources) -> Option<Completion> {
    let target = context::target(request.line, request.cursor, request.syntax)?;
    if target.expands && target.what != What::Variable {
        return None;
    }
    let gathered =
        gather(&target, request, sources).unwrap_or_else(|| Gathered::of(&target.text, Vec::new()));
    let items: Vec<Item> = gathered
        .items
        .into_iter()
        // A name with a newline or other control character cannot be typed as text.
        .filter(|item| !item.value.chars().any(char::is_control))
        .collect();
    let (tier, mut items) =
        Matcher::new(&gathered.typed).best(items, |item| &item.key, Tier::Fuzzy);
    // An abbreviated path walks directories, so `/u/l/b` means `/usr/local/bin/` more than a
    // file in another directory.
    if gathered.abbreviated && items.iter().any(|item| item.kind == Kind::Directory) {
        items.retain(|item| item.kind == Kind::Directory);
    }
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.value.clone()));
    let total = items.len();
    items.truncate(MAX_CANDIDATES);
    let described = items.len().min(DESCRIBED);
    options::describe(
        &mut items[..described],
        sources.man_pages,
        request.path_env,
        DESCRIBE_BUDGET,
        PAGE_TIMEOUT,
    );
    let insert = insertion(&target, tier, &items, true);
    let candidates = items
        .into_iter()
        .map(|item| Candidate {
            text: quote(&target, &item.value, item.verbatim, item.finished),
            display: item.display,
            description: item.description,
            kind: item.kind,
        })
        .collect();
    Some(Completion {
        start: target.start,
        end: request.cursor,
        insert,
        candidates,
        total,
    })
}

/// `line`, read as `syntax`, with its last word completed as Tab would complete it, or `None`:
/// for autosuggestions (SCL-10). Only candidates that start with the word count, from the
/// commands and the files, and nothing goes after them. The word must end the line and hold no
/// quotes or expansions.
#[allow(clippy::too_many_arguments)]
pub fn complete_line(
    line: &str,
    syntax: &Syntax,
    cwd: &Path,
    home: &Path,
    path_env: Option<&str>,
    names: Option<&ShellNames>,
    commands: &Commands,
    timeout: Duration,
) -> Option<String> {
    let target = context::target(line, line.len(), syntax)?;
    if target.text.is_empty() || target.quoted || target.expands {
        return None;
    }
    let text = target.text.as_str();
    let gathered = match &target.what {
        What::Variable => return None,
        What::Command if !text.contains('/') => Gathered::of(
            text,
            commands::items(names, path_env, text, commands, timeout),
        ),
        What::File { lead } => {
            let found = files::paths(&text[*lead..], cwd, home, Filter::All, false, timeout)?;
            Gathered::led(found, &text[..*lead])
        }
        _ => Gathered::led(
            files::paths(text, cwd, home, Filter::All, false, timeout)?,
            "",
        ),
    };
    let (tier, items) =
        Matcher::new(&gathered.typed).best(gathered.items, |item| &item.key, Tier::Prefix);
    let insert = insertion(&target, tier, &items, false)?;
    Some(format!("{}{insert}", &line[..target.start]))
}

/// The candidates for a word, before matching.
struct Gathered {
    /// The part of the word they are matched against.
    typed: String,
    items: Vec<Item>,
    /// The word was a path whose directories were abbreviated (SCL-35).
    abbreviated: bool,
}

impl Gathered {
    fn of(typed: &str, items: Vec<Item>) -> Self {
        Self {
            typed: typed.to_owned(),
            items,
            abbreviated: false,
        }
    }

    /// Paths, after `lead`, such as an assignment's `NAME=`.
    fn led(found: files::Found, lead: &str) -> Self {
        let mut items = found.items;
        for item in &mut items {
            item.value.insert_str(0, lead);
        }
        Self {
            typed: found.typed,
            items,
            abbreviated: found.abbreviated,
        }
    }
}

fn gather(target: &Target, request: &Request, sources: &Sources) -> Option<Gathered> {
    let text = target.text.as_str();
    match &target.what {
        What::Variable => Some(variables(text, request.names)),
        What::Command if text.contains('/') => paths(text, "", request, Filter::Runnable),
        What::Command => {
            // Abbreviations first, so one named like a command keeps its own description. Only
            // where they would expand: never after `sudo` or inside quotes.
            let mut items: Vec<Item> = sources
                .abbreviations
                .iter()
                .filter(|_| target.command_position)
                .map(|abbreviation| {
                    let description = if abbreviation.description.is_empty() {
                        &abbreviation.expansion
                    } else {
                        &abbreviation.description
                    };
                    Item::new(
                        abbreviation.name.clone(),
                        description,
                        Kind::Abbreviation,
                        true,
                    )
                })
                .collect();
            items.extend(commands::items(
                request.names,
                request.path_env,
                "",
                sources.commands,
                LOOKUP_TIMEOUT,
            ));
            // With `autocd`, a directory's name runs as `cd` to it.
            if request.names.is_some_and(|names| names.autocd) {
                let found = files::paths(
                    text,
                    request.cwd,
                    request.home,
                    Filter::Directories,
                    false,
                    LOOKUP_TIMEOUT,
                );
                items.extend(found.map(|found| found.items).unwrap_or_default());
            }
            Some(Gathered::of(text, items))
        }
        What::File { lead } => paths(&text[*lead..], &text[..*lead], request, Filter::All),
        What::Argument { command, args } => argument(text, command, args, request, sources),
    }
}

/// Files and directories for the typed path `typed`, after `lead`.
fn paths(typed: &str, lead: &str, request: &Request, filter: Filter) -> Option<Gathered> {
    let found = files::paths(
        typed,
        request.cwd,
        request.home,
        filter,
        true,
        LOOKUP_TIMEOUT,
    )?;
    Some(Gathered::led(found, lead))
}

/// The shell's variables for the `$NAME` that ends `text`.
fn variables(text: &str, names: Option<&ShellNames>) -> Gathered {
    let at = context::variable_at(text).unwrap_or(0);
    let (lead, variable) = text.split_at(at);
    let brace = variable.starts_with("${");
    let typed = &variable[if brace { 2 } else { 1 }.min(variable.len())..];
    let mut known: Vec<&String> = names
        .map(|names| names.variables.iter().collect())
        .unwrap_or_default();
    known.sort();
    let items = known
        .into_iter()
        .map(|name| Item {
            key: name.clone(),
            value: if brace {
                format!("{lead}${{{name}}}")
            } else {
                format!("{lead}${name}")
            },
            display: format!("${name}"),
            description: "Variable".into(),
            kind: Kind::Variable,
            // A path often follows: `$HOME/`.
            finished: false,
            verbatim: true,
        })
        .collect();
    Gathered::of(typed, items)
}

/// The candidates for an argument of `command`, which `args` precede.
fn argument(
    text: &str,
    command: &str,
    args: &[String],
    request: &Request,
    sources: &Sources,
) -> Option<Gathered> {
    if text.starts_with('-') && !args.iter().any(|arg| arg == "--") {
        let page = match builtin::git(args) {
            (Git::Argument { subcommand, .. }, _) if command == "git" && !subcommand.is_empty() => {
                format!("git-{subcommand}")
            }
            _ => command.to_owned(),
        };
        let items = options::items(
            command,
            &page,
            sources.man_pages,
            request.path_env,
            PAGE_TIMEOUT,
        );
        return Some(Gathered::of(text, items));
    }
    let (positionals, is_value) = positionals(command, args);
    match builtin::arguments(command) {
        Args::Files => paths(text, "", request, Filter::All),
        Args::Directories => paths(text, "", request, Filter::Directories),
        Args::Commands => Some(Gathered::of(
            text,
            commands::items(
                request.names,
                request.path_env,
                "",
                sources.commands,
                LOOKUP_TIMEOUT,
            ),
        )),
        Args::Variables => match text.find('=') {
            Some(at) => paths(&text[at + 1..], &text[..=at], request, Filter::All),
            None => {
                let mut items = variables("$", request.names).items;
                for item in &mut items {
                    item.value = item.key.clone();
                    item.display = item.key.clone();
                    item.finished = true;
                    item.verbatim = false;
                }
                Some(Gathered::of(text, items))
            }
        },
        Args::Hosts if is_value || positionals > 0 => paths(text, "", request, Filter::All),
        Args::Hosts => Some(hosts(text, "", request)),
        Args::RemoteFiles if is_value => paths(text, "", request, Filter::All),
        Args::RemoteFiles => {
            // A remote path, `host:path`, is the remote host's to complete.
            if text
                .find(':')
                .is_some_and(|colon| !text[..colon].contains('/'))
            {
                return None;
            }
            let mut hosts = hosts(text, ":", request);
            for item in &mut hosts.items {
                item.key = item.value.clone();
            }
            hosts.typed = text.to_owned();
            if let Some(mut files) = paths(text, "", request, Filter::All) {
                for item in &mut files.items {
                    item.key = item.value.clone();
                }
                hosts.items.append(&mut files.items);
            }
            Some(hosts)
        }
        Args::Targets => targets(text, args, request),
        Args::Git => git(text, args, request, sources),
    }
}

/// How many positional arguments `args` hold, and whether the last is an option that takes the
/// word being completed as its value.
fn positionals(command: &str, args: &[String]) -> (usize, bool) {
    let mut count = 0;
    let mut value = false;
    for arg in args {
        if std::mem::take(&mut value) {
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            value = builtin::takes_value(command, arg);
        } else {
            count += 1;
        }
    }
    (count, value)
}

/// The hosts of the user's ssh configuration, after any `user@`, each followed by `suffix`.
fn hosts(text: &str, suffix: &str, request: &Request) -> Gathered {
    let (lead, typed) = match text.rfind('@') {
        Some(at) => text.split_at(at + 1),
        None => ("", text),
    };
    let home = request.home.to_owned();
    let hosts = with_deadline(LOOKUP_TIMEOUT, move || tools::ssh_hosts(&home)).unwrap_or_default();
    let items = hosts
        .into_iter()
        .map(|(host, name)| Item {
            key: host.clone(),
            value: format!("{lead}{host}{suffix}"),
            display: format!("{host}{suffix}"),
            description: name.unwrap_or_else(|| "Host".into()),
            kind: Kind::Value,
            finished: suffix.is_empty(),
            verbatim: false,
        })
        .collect();
    Gathered::of(typed, items)
}

/// The targets of the Makefile make would read, from the directory `-C` names and the file
/// `-f` names.
fn targets(text: &str, args: &[String], request: &Request) -> Option<Gathered> {
    let mut dir = request.cwd.to_owned();
    let mut file = None;
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        let (option, attached) = make_option(arg);
        if option.is_empty() {
            continue;
        }
        match (
            option,
            attached
                .map(str::to_owned)
                .or_else(|| words.next().cloned()),
        ) {
            ("-C", Some(value)) => dir = resolve(&value, &dir, request.home),
            (_, Some(value)) => file = Some(value),
            // The word being completed is the option's value.
            ("-C", None) => return paths(text, "", request, Filter::Directories),
            (_, None) => return paths(text, "", request, Filter::All),
        }
    }
    // `NAME=value` sets a variable.
    if text.contains('=') {
        return None;
    }
    let home = request.home.to_owned();
    let found = with_deadline(LOOKUP_TIMEOUT, move || {
        tools::makefile(&dir, file.as_deref(), &home)
            .map(|path| tools::make_targets(&path))
            .unwrap_or_default()
    })?;
    let items = found
        .into_iter()
        .map(|(name, comment)| {
            Item::new(
                name,
                comment.as_deref().unwrap_or("Target"),
                Kind::Value,
                true,
            )
        })
        .collect();
    Some(Gathered::of(text, items))
}

/// Which of make's `-C` and `-f` `arg` is, in any spelling, with the value it carries; `""` for
/// any other argument.
fn make_option(arg: &str) -> (&'static str, Option<&str>) {
    for (spelling, option) in [
        ("--directory", "-C"),
        ("--makefile", "-f"),
        ("--file", "-f"),
    ] {
        if arg == spelling {
            return (option, None);
        }
        if let Some(value) = arg
            .strip_prefix(spelling)
            .and_then(|rest| rest.strip_prefix('='))
        {
            return (option, Some(value));
        }
    }
    for option in ["-C", "-f"] {
        match arg.strip_prefix(option) {
            Some("") => return (option, None),
            Some(value) => return (option, Some(value)),
            None => {}
        }
    }
    ("", None)
}

/// git's commands, or an argument of one: branches and tags, remotes, or files.
fn git(text: &str, args: &[String], request: &Request, sources: &Sources) -> Option<Gathered> {
    let (word, dir) = builtin::git(args);
    let listed = |list: &[(&str, &str)]| {
        list.iter()
            .map(|(name, description)| Item::new(name.to_string(), description, Kind::Value, true))
            .collect::<Vec<_>>()
    };
    let want = match word {
        Git::Subcommand => return Some(Gathered::of(text, listed(builtin::GIT_SUBCOMMANDS))),
        Git::Argument { want, .. } => want,
    };
    let dir = dir.map_or_else(
        || request.cwd.to_owned(),
        |dir| resolve(&dir, request.cwd, request.home),
    );
    let path_env = request.path_env;
    let program =
        || path_env.and_then(|path_env| commands::which(path_env, "git", sources.commands));
    match want {
        GitWant::Subcommands(list) => Some(Gathered::of(text, listed(list))),
        GitWant::Files => paths(text, "", request, Filter::All),
        GitWant::Nothing => None,
        GitWant::Remotes => {
            let remotes = program()
                .map(|git| tools::git_remotes(&git, &dir, path_env, LOOKUP_TIMEOUT))
                .unwrap_or_default();
            let items = remotes
                .into_iter()
                .map(|name| Item::new(name, "Remote", Kind::Value, true))
                .collect();
            Some(Gathered::of(text, items))
        }
        GitWant::Refs | GitWant::RefsAndFiles => {
            let refs = program()
                .map(|git| tools::git_refs(&git, &dir, path_env, LOOKUP_TIMEOUT))
                .unwrap_or_default();
            let mut items: Vec<Item> = refs
                .into_iter()
                .map(|found| Item::new(found.name, found.description, Kind::Value, true))
                .collect();
            if want == GitWant::RefsAndFiles {
                // Matched by the whole path, as refs are.
                if let Some(files) = paths(text, "", request, Filter::All) {
                    items.extend(files.items.into_iter().map(|mut item| {
                        item.key = item.value.clone();
                        item
                    }));
                }
            }
            Some(Gathered::of(text, items))
        }
    }
}

/// What Tab puts into the line at once (SCL-31): the one candidate; or what several start with,
/// when they all start with the typed text and go on alike beyond it; or nothing, and the menu
/// opens. `finish` puts a space after a finished word, closing an open quote first.
fn insertion(target: &Target, tier: Tier, items: &[Item], finish: bool) -> Option<String> {
    let text = match items {
        [] => return None,
        [only] => quote(target, &only.value, only.verbatim, finish && only.finished),
        [first, rest @ ..] if tier.is_prefix() => {
            let shared = rest.iter().fold(first.value.as_str(), |shared, item| {
                shared_prefix(shared, &item.value)
            });
            let typed = target.text.as_str();
            let extends = if tier == Tier::Prefix {
                shared.starts_with(typed)
            } else {
                shared.to_lowercase().starts_with(&typed.to_lowercase())
            };
            if !extends || shared.chars().count() <= typed.chars().count() {
                return None;
            }
            quote(target, shared, first.verbatim, false)
        }
        _ => return None,
    };
    (text != target.raw).then_some(text)
}

/// `value` as it goes into the line in place of the word: after the text as typed, when it
/// starts with it, else whole; quoted as the word is; and when `finished`, with its open quote
/// closed and a space after it.
fn quote(target: &Target, value: &str, verbatim: bool, finished: bool) -> String {
    let mut quoted = match value.strip_prefix(target.text.as_str()) {
        Some(rest) => format!(
            "{}{}",
            target.raw,
            escape_in(rest, target.quoting, verbatim)
        ),
        None => match target.quoting {
            Quoting::Plain if verbatim => value.to_owned(),
            // A leading `~/` stays as it is, so it still means home.
            Quoting::Plain => match value.strip_prefix('~') {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                    format!("~{}", escape(rest))
                }
                _ => escape(value),
            },
            Quoting::Open(mark) => format!("{mark}{}", escape_in(value, target.quoting, verbatim)),
        },
    };
    if finished {
        if let Quoting::Open(mark) = target.quoting {
            quoted.push(mark);
        }
        quoted.push(' ');
    }
    quoted
}

/// `text` escaped to mean itself where `quoting` says.
fn escape_in(text: &str, quoting: Quoting, verbatim: bool) -> String {
    match quoting {
        _ if verbatim => text.to_owned(),
        Quoting::Plain => escape(text),
        Quoting::Open('\'') => text.replace('\'', "'\\''"),
        Quoting::Open(_) => {
            let mut escaped = String::with_capacity(text.len());
            for c in text.chars() {
                if matches!(c, '"' | '\\' | '$' | '`') {
                    escaped.push('\\');
                }
                escaped.push(c);
            }
            escaped
        }
    }
}

/// The longest start `a` and `b` share, in whole characters.
fn shared_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let len = a
        .char_indices()
        .zip(b.chars())
        .take_while(|((_, x), y)| x == y)
        .last()
        .map_or(0, |((at, c), _)| at + c.len_utf8());
    &a[..len]
}

/// `text` with the characters the shell would treat specially escaped.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() || SPECIAL.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-completion-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file(path: PathBuf, mode: u32) {
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn commands_come_from_the_executables_on_path() {
        let dir = temp_dir("commands");
        let (a, b) = (dir.join("a"), dir.join("b"));
        fs::create_dir_all(a.join("gitdir")).unwrap();
        fs::create_dir_all(&b).unwrap();
        file(a.join("gitk"), 0o755);
        file(a.join("git-lfs"), 0o755);
        file(a.join("gitnotes"), 0o644);
        file(b.join("git"), 0o755);
        file(b.join("gitk"), 0o755);
        let path_env = format!("{}:{}:relative:{}", a.display(), b.display(), a.display());
        let commands = Commands::default();
        let syntax = Syntax::default();
        let complete = |line: &str| {
            complete_line(
                line,
                &syntax,
                &dir,
                &dir,
                Some(&path_env),
                None,
                &commands,
                TIMEOUT,
            )
        };
        assert_eq!(complete("gi").as_deref(), Some("git"));
        assert_eq!(complete("FOO=1 git-").as_deref(), Some("FOO=1 git-lfs"));
        assert_eq!(complete("ls | gitk"), None, "typed in full");
        assert_eq!(complete("gitn"), None, "not executable");
        assert_eq!(complete("gitx"), None);
        // A directory that changes is read again.
        file(a.join("gitxyz"), 0o755);
        assert_eq!(complete("gitx").as_deref(), Some("gitxyz"));
        // Highlighting asks for whole names (SCL-21).
        assert!(commands.find(&path_env, "git") && commands.find(&path_env, "gitxyz"));
        assert!(!commands.find(&path_env, "gitnotes") && !commands.find(&path_env, "gi"));
        assert!(!commands.find(&path_env, "gitdir"), "a directory");
        // Without the shell's PATH, there are no commands to offer.
        assert_eq!(
            complete_line("gi", &syntax, &dir, &dir, None, None, &commands, TIMEOUT),
            None
        );
    }

    #[test]
    fn arguments_complete_from_the_directory() {
        let dir = temp_dir("files");
        fs::create_dir_all(dir.join("src")).unwrap();
        for name in ["main.rs", "make.sh", ".hidden", "my file.txt", "src/lib.rs"] {
            file(dir.join(name), 0o644);
        }
        let commands = Commands::default();
        let syntax = Syntax::default();
        let complete =
            |line: &str| complete_line(line, &syntax, &dir, &dir, None, None, &commands, TIMEOUT);
        assert_eq!(complete("cat sr").as_deref(), Some("cat src/"));
        assert_eq!(complete("cat src").as_deref(), Some("cat src/"));
        assert_eq!(complete("cat src/").as_deref(), Some("cat src/lib.rs"));
        assert_eq!(complete("cat mai").as_deref(), Some("cat main.rs"));
        assert_eq!(
            complete("cat ma"),
            None,
            "nothing shared beyond what was typed"
        );
        assert_eq!(complete("cat my").as_deref(), Some(r"cat my\ file.txt"));
        assert_eq!(complete("cat .h").as_deref(), Some("cat .hidden"));
        assert_eq!(complete("cat ~/sr").as_deref(), Some("cat ~/src/"));
        assert_eq!(complete("./mai").as_deref(), Some("./main.rs"));
        let absolute = format!("cat {}/mai", dir.display());
        assert_eq!(complete(&absolute), Some(format!("{absolute}n.rs")));
        for line in ["cat 'sr", "cat $HO", "cat sr*", "cat ", "cat sr && "] {
            assert_eq!(complete(line), None, "{line:?}");
        }
    }

    #[test]
    fn shared_prefixes_keep_whole_characters() {
        assert_eq!(shared_prefix("café", "cafè"), "caf");
        assert_eq!(shared_prefix("ab", "abc"), "ab");
        assert_eq!(escape("a b'c(d)~/"), r"a\ b\'c\(d\)\~/");
    }

    /// What Tab gives for `line` in `cwd`, which is home too, with the cursor at the end.
    fn tab_in(
        line: &str,
        cwd: &Path,
        names: Option<&ShellNames>,
        path_env: Option<&str>,
    ) -> Option<Completion> {
        let syntax = Syntax::default();
        let request = Request {
            line,
            cursor: line.len(),
            syntax: &syntax,
            cwd,
            home: cwd,
            path_env,
            names,
        };
        let sources = Sources {
            commands: &Commands::default(),
            man_pages: &ManPages::default(),
            abbreviations: &[],
        };
        complete(&request, &sources)
    }

    /// What Tab puts into the line at once, and the menu's candidates otherwise.
    fn tab(line: &str, cwd: &Path) -> (Option<String>, Vec<String>) {
        let completion = tab_in(line, cwd, None, None).unwrap_or_else(|| panic!("{line:?}"));
        let texts = completion.candidates.into_iter().map(|c| c.text).collect();
        (completion.insert, texts)
    }

    fn files_dir(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        for name in [
            "main.rs",
            "make.sh",
            "Makefile",
            ".hidden",
            "my file.txt",
            "src/lib.rs",
        ] {
            file(dir.join(name), 0o644);
        }
        file(dir.join("run.sh"), 0o755);
        dir
    }

    fn only_insert(line: &str, cwd: &Path) -> Option<String> {
        tab(line, cwd).0
    }

    #[test]
    fn tab_inserts_one_candidate_or_a_shared_start_else_lists_them() {
        let dir = files_dir("tab");
        // SCL-31: the one candidate, a space after a finished word and `/` after a directory.
        assert_eq!(only_insert("cat mai", &dir).as_deref(), Some("main.rs "));
        assert_eq!(only_insert("cat sr", &dir).as_deref(), Some("src/"));
        assert_eq!(
            only_insert("cat src/", &dir).as_deref(),
            Some("src/lib.rs ")
        );
        // Several sharing nothing beyond what was typed: the menu, with every candidate.
        let (insert, texts) = tab("cat ma", &dir);
        assert_eq!(insert, None);
        assert_eq!(texts, ["main.rs ", "make.sh "]);
        let completion = tab_in("cat ", &dir, None, None).unwrap();
        assert_eq!((completion.start, completion.end), (4, 4));
        assert_eq!(completion.total, 6, "{:?}", completion.candidates);
        let src = &completion.candidates[5];
        assert_eq!(
            (src.display.as_str(), src.description.as_str(), src.kind),
            ("src/", "Directory", Kind::Directory)
        );
        let run = &completion.candidates[4];
        assert_eq!(
            (run.text.as_str(), run.description.as_str()),
            ("run.sh ", "Executable")
        );
        assert_eq!(only_insert("cat .h", &dir).as_deref(), Some(".hidden "));
        // A word typed in full still gets its space.
        assert_eq!(
            only_insert("cat main.rs", &dir).as_deref(),
            Some("main.rs ")
        );
        // Words the shell expands, and comments, are not completed.
        assert_eq!(tab_in("cat *.r", &dir, None, None), None);
        assert_eq!(tab_in("cat # ma", &dir, None, None), None);
        // Nothing matches: an empty list, so the menu can say so.
        assert_eq!(tab("cat zz", &dir), (None, vec![]));
    }

    #[test]
    fn matching_prefers_the_start_then_any_case_then_anywhere_then_in_order() {
        let dir = files_dir("matching");
        // SCL-34. `Makefile` starts with "ma" only in another case, so it waits.
        assert_eq!(only_insert("cat Ma", &dir).as_deref(), Some("Makefile "));
        assert_eq!(only_insert("cat makef", &dir).as_deref(), Some("Makefile "));
        // Sorted as the directory listing is, uppercase first.
        assert_eq!(
            tab("cat ake", &dir),
            (None, vec!["Makefile ".into(), "make.sh ".into()])
        );
        assert_eq!(only_insert("cat mks", &dir).as_deref(), Some("make.sh "));
        assert_eq!(
            tab("cat AKE", &dir),
            (None, vec![]),
            "an uppercase letter makes case count"
        );
    }

    #[test]
    fn inserted_text_is_quoted_as_the_word_is() {
        let dir = files_dir("quoting");
        assert_eq!(
            only_insert("cat my", &dir).as_deref(),
            Some("my\\ file.txt ")
        );
        assert_eq!(
            only_insert("cat 'my", &dir).as_deref(),
            Some("'my file.txt' ")
        );
        assert_eq!(
            only_insert("cat \"my", &dir).as_deref(),
            Some("\"my file.txt\" ")
        );
        assert_eq!(only_insert("cat 'sr", &dir).as_deref(), Some("'src/"));
        assert_eq!(
            only_insert("cat my\\ f", &dir).as_deref(),
            Some("my\\ file.txt ")
        );
        assert_eq!(only_insert("cat MY", &dir), None);
        assert_eq!(only_insert("cat Y F", &dir), None);
        // A candidate that does not start with the word replaces it whole.
        assert_eq!(
            only_insert("cat y\\ f", &dir).as_deref(),
            Some("my\\ file.txt ")
        );
        assert_eq!(
            only_insert("cat 'y f", &dir).as_deref(),
            Some("'my file.txt' ")
        );
        assert_eq!(escape_in("it's", Quoting::Open('\''), false), "it'\\''s");
        assert_eq!(escape_in("a\"$b", Quoting::Open('"'), false), "a\\\"\\$b");
        // In the middle of the line, the word up to the cursor is completed.
        let syntax = Syntax::default();
        let line = "cat mai more";
        let request = Request {
            line,
            cursor: 7,
            syntax: &syntax,
            cwd: &dir,
            home: &dir,
            path_env: None,
            names: None,
        };
        let sources = Sources {
            commands: &Commands::default(),
            man_pages: &ManPages::default(),
            abbreviations: &[],
        };
        let completion = complete(&request, &sources).unwrap();
        assert_eq!((completion.start, completion.end), (4, 7));
        assert_eq!(completion.insert.as_deref(), Some("main.rs "));
    }

    #[test]
    fn a_directory_of_ten_thousand_entries_completes_in_time() {
        let dir = temp_dir("perf");
        for n in 0..10_000 {
            fs::write(dir.join(format!("f{n:05}")), b"").unwrap();
        }
        for n in 0..500 {
            fs::write(dir.join(format!(".hidden{n}")), b"").unwrap();
        }
        let started = std::time::Instant::now();
        let completion = tab_in("cat f01", &dir, None, None).unwrap();
        let took = started.elapsed();
        assert_eq!(
            (completion.total, completion.candidates.len()),
            (1_000, 1_000)
        );
        let completion = tab_in("cat ", &dir, None, None).unwrap();
        assert_eq!(
            (completion.total, completion.candidates.len()),
            (10_000, MAX_CANDIDATES)
        );
        eprintln!("10,000 entries: {took:?}");
        // PERF-04: the menu within 100 ms, as built for release.
        if !cfg!(debug_assertions) {
            assert!(took < Duration::from_millis(100), "{took:?}");
        }
    }

    #[test]
    fn abbreviated_paths_expand_directory_by_directory() {
        let dir = temp_dir("abbreviated");
        for path in ["usr/local/bin", "usr/lib", "usr/libexec", "Users/me"] {
            fs::create_dir_all(dir.join(path)).unwrap();
        }
        file(dir.join("usr/libexec/bootpd"), 0o755);
        file(dir.join("usr/local/bin/git"), 0o755);
        // SCL-35: `u` is `usr` rather than `Users`, whose case differs; `l` is any of three, and
        // the directory `bin` wins over the file `bootpd`.
        assert_eq!(
            only_insert("ls u/l/b", &dir).as_deref(),
            Some("usr/local/bin/")
        );
        assert_eq!(
            only_insert("ls u/l/b/g", &dir).as_deref(),
            Some("usr/local/bin/git ")
        );
        assert_eq!(
            only_insert("ls ~/u/lo/", &dir).as_deref(),
            Some("~/usr/local/bin/")
        );
        let completion = tab_in("ls u/li/", &dir, None, None).unwrap();
        let shown: Vec<_> = completion
            .candidates
            .iter()
            .map(|c| c.display.as_str())
            .collect();
        assert_eq!(
            shown,
            ["usr/libexec/bootpd"],
            "files when no directory matches"
        );
        assert_eq!(tab("ls x/y/z", &dir), (None, vec![]));
    }

    #[test]
    fn commands_come_from_the_shell_then_path_with_what_each_is() {
        let dir = temp_dir("tab-commands");
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        file(bin.join("twgit"), 0o755);
        file(bin.join("twgitk"), 0o755);
        fs::create_dir_all(dir.join("twdir")).unwrap();
        let names =
            ShellNames::parse("atwg\nftwfun\nbtwbuiltin\natwgitk\noautocd\nvHOME\nvHOST\nvPATH");
        let path_env = bin.display().to_string();
        let candidates = |line: &str| {
            let completion = tab_in(line, &dir, Some(&names), Some(&path_env)).unwrap();
            let found: Vec<_> = completion
                .candidates
                .into_iter()
                .map(|c| format!("{}={}", c.text.trim_end(), c.description))
                .collect();
            (completion.insert, found)
        };
        assert_eq!(
            candidates("tw").1,
            [
                "twbuiltin=Builtin",
                "twfun=Function",
                "twg=Alias",
                "twgit=Command",
                "twgitk=Alias",
                "twdir/=Directory",
            ]
        );
        assert_eq!(candidates("twgi").0.as_deref(), Some("twgit"));
        assert_eq!(candidates("twf").0.as_deref(), Some("twfun "));
        assert_eq!(candidates("sudo -u root twf").0.as_deref(), Some("twfun "));
        assert_eq!(candidates("man twf").0.as_deref(), Some("twfun "));
        // Variables (SCL-30), and variable names where a command takes them.
        assert_eq!(candidates("echo $PA").0.as_deref(), Some("$PATH"));
        assert_eq!(candidates("echo ${PA").0.as_deref(), Some("${PATH}"));
        assert_eq!(candidates("echo \"$PA").0.as_deref(), Some("\"$PATH"));
        assert_eq!(candidates("echo x$PA").0.as_deref(), Some("x$PATH"));
        assert_eq!(
            candidates("echo $HO").1,
            ["$HOME=Variable", "$HOST=Variable"]
        );
        assert_eq!(candidates("unset PA").0.as_deref(), Some("PATH "));
    }

    #[test]
    fn options_come_from_definitions_or_manual_pages() {
        let dir = temp_dir("options");
        let completion = tab_in("cd -", &dir, None, None).unwrap();
        let options: Vec<_> = completion
            .candidates
            .iter()
            .map(|c| (c.text.as_str(), c.kind))
            .collect();
        assert_eq!(options, [("-L ", Kind::Option), ("-P ", Kind::Option)]);
        assert_eq!(completion.insert, None);
        assert_eq!(only_insert("cd -P", &dir).as_deref(), Some("-P "));
        assert_eq!(tab("cd -- -", &dir), (None, vec![]), "no options after --");
        // AT-07: `ls -` lists options, each with a description, from the manual page.
        let path_env = std::env::var("PATH").unwrap_or_default();
        let completion = tab_in("ls -", &dir, None, Some(&path_env)).unwrap();
        if completion.candidates.is_empty() {
            eprintln!("skipped: no manual page for ls");
            return;
        }
        let long = completion.candidates.iter().find(|c| c.display == "-l");
        assert!(
            long.is_some_and(|c| !c.description.is_empty()),
            "{completion:?}"
        );
        assert!(completion
            .candidates
            .iter()
            .all(|c| !c.description.is_empty()));
    }

    #[test]
    fn abbreviations_complete_where_they_expand_with_their_descriptions() {
        let dir = temp_dir("tab-abbreviations");
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        file(bin.join("twcov"), 0o755);
        file(bin.join("twls"), 0o755);
        let path_env = bin.display().to_string();
        let abbreviation = |name: &str, expansion: &str, description: &str| Abbreviation {
            name: name.into(),
            expansion: expansion.into(),
            description: description.into(),
            anywhere: false,
        };
        let abbreviations = [
            abbreviation("twco", "git checkout", "Switch branches"),
            abbreviation("twls", "git ls-files", ""),
        ];
        let syntax = Syntax::default();
        let candidates = |line: &str| {
            let request = Request {
                line,
                cursor: line.len(),
                syntax: &syntax,
                cwd: &dir,
                home: &dir,
                path_env: Some(&path_env),
                names: None,
            };
            let sources = Sources {
                commands: &Commands::default(),
                man_pages: &ManPages::default(),
                abbreviations: &abbreviations,
            };
            let completion = complete(&request, &sources).unwrap();
            let found: Vec<_> = completion
                .candidates
                .into_iter()
                .map(|c| (format!("{}={}", c.text.trim_end(), c.description), c.kind))
                .collect();
            found
        };
        // An abbreviation's description, else its expansion; one named like a command wins.
        assert_eq!(
            candidates("tw"),
            [
                ("twco=Switch branches".to_owned(), Kind::Abbreviation),
                ("twls=git ls-files".to_owned(), Kind::Abbreviation),
                ("twcov=Command".to_owned(), Kind::Command),
            ]
        );
        assert_eq!(candidates("ls | twc")[0].1, Kind::Abbreviation);
        // Not where they wouldn't expand.
        for line in ["sudo twc", "command twc", "\"twc"] {
            assert!(
                candidates(line)
                    .iter()
                    .all(|(_, kind)| *kind != Kind::Abbreviation),
                "{line:?}"
            );
        }
        assert_eq!(
            serde_json::to_value(Kind::Abbreviation).unwrap(),
            "abbreviation"
        );
    }

    #[test]
    fn tools_complete_hosts_targets_and_git_commands() {
        let dir = temp_dir("tools");
        fs::create_dir_all(dir.join(".ssh")).unwrap();
        fs::write(
            dir.join(".ssh/config"),
            "Host web\n  HostName web.example.com\nHost db\n",
        )
        .unwrap();
        fs::write(dir.join("Makefile"), "build: ## Build it\ntest:\n").unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/Makefile"), "deploy:\n").unwrap();
        file(dir.join("key"), 0o600);
        assert_eq!(only_insert("ssh w", &dir).as_deref(), Some("web "));
        assert_eq!(only_insert("ssh me@w", &dir).as_deref(), Some("me@web "));
        assert_eq!(only_insert("ssh -i k", &dir).as_deref(), Some("key "));
        assert_eq!(only_insert("scp w", &dir).as_deref(), Some("web:"));
        assert_eq!(tab("scp web:", &dir), (None, vec![]));
        let hosts = tab_in("ssh ", &dir, None, None).unwrap();
        assert_eq!(hosts.candidates[0].description, "web.example.com");
        assert_eq!(hosts.candidates[1].description, "Host");
        assert_eq!(only_insert("make b", &dir).as_deref(), Some("build "));
        assert_eq!(
            tab_in("make b", &dir, None, None).unwrap().candidates[0].description,
            "Build it"
        );
        assert_eq!(
            only_insert("make -C sub d", &dir).as_deref(),
            Some("deploy ")
        );
        assert_eq!(
            only_insert("make --directory=sub d", &dir).as_deref(),
            Some("deploy ")
        );
        assert_eq!(only_insert("make -C s", &dir).as_deref(), Some("sub/"));
        // git's own commands, with what they do, and those of `git remote`.
        assert_eq!(only_insert("git chec", &dir).as_deref(), Some("checkout "));
        assert_eq!(only_insert("git ch", &dir).as_deref(), Some("che"));
        let (insert, texts) = tab("git sta", &dir);
        assert_eq!(
            (insert, texts),
            (None, vec!["stash ".into(), "status ".into()])
        );
        assert_eq!(
            only_insert("git remote ren", &dir).as_deref(),
            Some("rename ")
        );
        assert_eq!(only_insert("git -C sub ad", &dir).as_deref(), Some("add "));
    }

    /// PERF-04: the completion menu within 100 ms for a directory of 10,000 entries, at the 95th
    /// percentile. Completing and serialising may take half; the rest is for the page.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_completion_in_a_directory_of_ten_thousand_entries() {
        use crate::perf::bench::{report, time};

        let dir = temp_dir("perf-p95");
        for n in 0..10_000 {
            fs::write(dir.join(format!("f{n:05}")), b"").unwrap();
        }
        let mut misses = Vec::new();
        for line in ["cat ", "cat f", "cat f01", "cat f0123"] {
            let complete = || {
                let completion = tab_in(line, &dir, None, None).unwrap();
                serde_json::to_string(&completion).unwrap();
            };
            // Cold: the directory read afresh. Warm: read moments ago, as while typing.
            let cold = time(10, || {
                crate::platform::fs::forget_listings();
                complete();
            });
            let warm = time(30, complete);
            for (stats, when) in [(cold, "read afresh"), (warm, "read moments ago")] {
                let name = format!("complete {line:?} among 10,000 entries, {when}");
                report(&name, &stats);
                if stats.p95 >= Duration::from_millis(50) {
                    misses.push(name);
                }
            }
        }
        assert!(misses.is_empty(), "too slow: {misses:?}");
    }
}
