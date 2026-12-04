//! Which word Tab completes, and what it names (SCL-30): the word that ends at the cursor, read
//! with the shell's own syntax (`shell::words`, ARC-05). A word holds a variable, a command, a
//! file, or an argument of some command; a command run through `sudo` and the like counts as
//! the command.

use super::builtin::{self, Git};
use crate::shell::words::{lex, Lexed, Role, Syntax, TokenKind, Word};

/// The word being completed: the part of the line from its start to the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Where it starts, in bytes. It ends at the cursor.
    pub start: usize,
    /// As typed, quotes and all.
    pub raw: String,
    /// Without its quotes and backslashes.
    pub text: String,
    pub quoting: Quoting,
    /// It has quotes or backslashes.
    pub quoted: bool,
    /// It has something the shell expands, other than a leading `~/`.
    pub expands: bool,
    pub what: What,
    /// It is where an abbreviation expands (SCL-50): the name of the command, unquoted, and not
    /// run through `command`, `builtin` or `exec`. `What::Command` also covers the command that
    /// `sudo` and the like run, where none does.
    pub command_position: bool,
}

/// How text added to the word is quoted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quoting {
    /// With backslashes.
    Plain,
    /// Inside the quote, `'` or `"`, still open at the cursor.
    Open(char),
}

/// What the word names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// A variable: the text from its last `$`.
    Variable,
    /// A command to run.
    Command,
    /// A file, after the first `lead` bytes of the text, which stay as they are: a
    /// redirection's file, or an assignment's value after `NAME=`.
    File { lead: usize },
    /// An argument of `command`, which has the arguments `args` before this one.
    Argument { command: String, args: Vec<String> },
}

/// The word of `line` that ends at byte `cursor`, read as `syntax`. When the cursor follows a
/// blank or an operator, it is a word with nothing typed yet. `None` where no word goes, as in
/// a comment, or where a word's role can't be told.
pub fn target(line: &str, cursor: usize, syntax: &Syntax) -> Option<Target> {
    let before = line.get(..cursor)?;
    let lexed = lex(before, syntax);
    if let Some(index) = innermost_ending_at(&lexed, before.len()) {
        return Some(read(before, &lexed, index, false));
    }
    // Nothing typed of it yet: a stand-in shows what kind of word would go here.
    let probe = format!("{before}x");
    let lexed = lex(&probe, syntax);
    let index = innermost_ending_at(&lexed, probe.len())?;
    (lexed.words[index].start == before.len()).then(|| read(&probe, &lexed, index, true))
}

/// The innermost word that ends at `end`: a word inside a substitution comes after the word
/// that holds it.
fn innermost_ending_at(lexed: &Lexed, end: usize) -> Option<usize> {
    lexed.words.iter().rposition(|word| word.end == end)
}

fn read(line: &str, lexed: &Lexed, index: usize, probe: bool) -> Target {
    let word = &lexed.words[index];
    let (raw, text) = if probe {
        (String::new(), String::new())
    } else {
        (line[word.start..word.end].to_owned(), word.text.clone())
    };
    // The opening quote of a word still open at the cursor is marked as an error.
    let quoting = lexed
        .tokens
        .iter()
        .filter(|token| token.kind == TokenKind::Error)
        .filter(|token| token.start >= word.start && token.end <= word.end)
        .find_map(|token| match &line[token.start..token.end] {
            "'" => Some(Quoting::Open('\'')),
            "\"" => Some(Quoting::Open('"')),
            _ => None,
        })
        .filter(|_| !probe)
        .unwrap_or(Quoting::Plain);
    let what = if variable_at(&text).is_some() {
        What::Variable
    } else if word.command {
        What::Command
    } else {
        match word.role {
            Role::Redirect | Role::Other => What::File { lead: 0 },
            Role::Assignment => What::File {
                lead: text.find('=').map_or(0, |at| at + 1),
            },
            Role::Argument => argument(lexed, index),
            _ => What::File { lead: 0 },
        }
    };
    let command_position = word.role == Role::Command
        && !word.after_precommand
        && quoting == Quoting::Plain
        && (probe || !word.quoted);
    Target {
        start: word.start,
        quoted: word.quoted && !probe,
        expands: word.expands && !probe,
        raw,
        text,
        quoting,
        what,
        command_position,
    }
}

/// The word of `line` that byte `cursor` is in, or ends: the innermost, as for `target`.
pub fn word_at(line: &str, cursor: usize, syntax: &Syntax) -> Option<Word> {
    lex(line, syntax)
        .words
        .into_iter()
        .rev()
        .find(|word| word.start <= cursor && cursor <= word.end)
}

/// A command, as ⌥H and ⌥W look it up (SCL-64).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandAt {
    /// The name the shell looks the command up by: `git`, `ll`.
    pub command: String,
    /// What to call it: `git commit` for git's subcommand.
    pub name: String,
    /// The name of its manual page: `git-commit`.
    pub page: String,
}

/// The command at byte `cursor` of `line`: the one the word there names, or the one it is an
/// argument of, past `sudo` and the like. A git subcommand, or an argument of one, is that
/// subcommand. `None` where the cursor is in no command, such as on an empty line.
pub fn command_at(line: &str, cursor: usize, syntax: &Syntax) -> Option<CommandAt> {
    let end = word_at(line, cursor, syntax).map_or(cursor, |word| word.end);
    let target = target(line, end, syntax)?;
    let command = match target.what {
        What::Command if !target.text.is_empty() && !target.expands => {
            let name = target.text.rsplit('/').next().unwrap_or(&target.text);
            return Some(CommandAt {
                command: name.to_owned(),
                name: name.to_owned(),
                page: name.to_owned(),
            });
        }
        What::Argument { command, mut args } => {
            if command == "git" {
                if !target.text.is_empty() {
                    args.push(target.text);
                }
                if let (Git::Argument { subcommand, .. }, _) = builtin::git(&args) {
                    if !subcommand.is_empty() {
                        return Some(CommandAt {
                            name: format!("git {subcommand}"),
                            page: format!("git-{subcommand}"),
                            command,
                        });
                    }
                }
            }
            command
        }
        _ => return None,
    };
    Some(CommandAt {
        name: command.clone(),
        page: command.clone(),
        command,
    })
}

/// Where the variable at the end of `text` starts, if it ends with one: `$`, `$NA` or `${NA`.
pub fn variable_at(text: &str) -> Option<usize> {
    let at = text.rfind('$')?;
    let name = &text[at + 1..];
    let name = name.strip_prefix('{').unwrap_or(name);
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        .then_some(at)
}

/// The command whose argument word `index` is, and the arguments before it. Words inside an
/// earlier substitution belong to another command.
fn argument(lexed: &Lexed, index: usize) -> What {
    let words = &lexed.words;
    let target = &words[index];
    let inside = |outer: &Word, inner: &Word| outer.start <= inner.start && inner.end <= outer.end;
    let mut args = Vec::new();
    for i in (0..index).rev() {
        let word = &words[i];
        if inside(word, target) {
            break;
        }
        if words[..i]
            .iter()
            .any(|outer| inside(outer, word) && !inside(outer, target))
        {
            continue;
        }
        match word.role {
            Role::Command => {
                args.reverse();
                return command_of(word.text.clone(), args);
            }
            Role::Argument => args.push(word.text.clone()),
            // A redirection's file, or a descriptor, between the arguments.
            Role::Redirect | Role::Other => {}
            _ => break,
        }
    }
    What::File { lead: 0 }
}

/// What an argument of `command` is, after `args`: past `sudo` and the like, an argument of the
/// command they run, or that command itself.
fn command_of(mut command: String, mut args: Vec<String>) -> What {
    loop {
        let name = command.rsplit('/').next().unwrap_or(&command).to_owned();
        let Some(takes) = builtin::precommand(&name) else {
            return What::Argument {
                command: name,
                args,
            };
        };
        let mut i = 0;
        while let Some(arg) = args.get(i) {
            let mut letters = arg.chars().skip(1);
            if arg.starts_with('-') && arg.len() > 1 {
                let value = letters.next().is_some_and(|c| takes.contains(c)) && arg.len() == 2;
                i += if value { 2 } else { 1 };
            } else if arg.contains('=') {
                i += 1;
            } else {
                break;
            }
        }
        match i.cmp(&args.len()) {
            std::cmp::Ordering::Less => {
                command = args[i].clone();
                args.drain(..=i);
            }
            std::cmp::Ordering::Equal => return What::Command,
            // The word is an option's value, such as sudo's user.
            std::cmp::Ordering::Greater => return What::File { lead: 0 },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::Adapter;

    fn at_end(line: &str) -> Option<Target> {
        target(line, line.len(), &Syntax::of(Adapter::Zsh))
    }

    #[test]
    fn the_command_at_the_cursor_is_the_one_its_word_belongs_to() {
        // The cursor marked with `@`.
        let at = |marked: &str| {
            let cursor = marked.find('@').unwrap();
            let line = marked.replacen('@', "", 1);
            command_at(&line, cursor, &Syntax::of(Adapter::Zsh))
                .map(|found| (found.command, found.name, found.page))
        };
        let found = |command: &str, name: &str, page: &str| {
            Some((command.to_owned(), name.to_owned(), page.to_owned()))
        };
        assert_eq!(at("l@s -la"), found("ls", "ls", "ls"));
        assert_eq!(at("ls -la@ ~"), found("ls", "ls", "ls"));
        assert_eq!(at("ls | gr@ep x"), found("grep", "grep", "grep"));
        assert_eq!(
            at("sudo -u root apt in@stall x"),
            found("apt", "apt", "apt")
        );
        assert_eq!(at("su@do apt"), found("sudo", "sudo", "sudo"));
        assert_eq!(at("/usr/bin/fi@nd ."), found("find", "find", "find"));
        // git's subcommands have pages of their own.
        assert_eq!(
            at("git commit -m @x"),
            found("git", "git commit", "git-commit")
        );
        assert_eq!(at("git com@mit"), found("git", "git commit", "git-commit"));
        assert_eq!(at("git -C src lo@g"), found("git", "git log", "git-log"));
        assert_eq!(at("gi@t"), found("git", "git", "git"));
        assert_eq!(at("git @"), found("git", "git", "git"));
        // No command: an empty line, a variable, a comment.
        assert_eq!(at("@"), None);
        assert_eq!(at("echo $HO@ME"), None);
        assert_eq!(at("$ED@ITOR x"), None);
    }

    fn what(line: &str) -> What {
        at_end(line).unwrap_or_else(|| panic!("{line:?}")).what
    }

    fn argument(command: &str, args: &[&str]) -> What {
        What::Argument {
            command: command.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    #[test]
    fn the_word_at_the_cursor_and_what_it_names() {
        assert_eq!(what("gi"), What::Command);
        assert_eq!(what(""), What::Command);
        assert_eq!(what("ls | gr"), What::Command);
        assert_eq!(what("FOO=1 gi"), What::Command);
        assert_eq!(what("if tr"), What::Command);
        assert_eq!(what("ls -"), argument("ls", &[]));
        assert_eq!(what("ls -l sr"), argument("ls", &["-l"]));
        assert_eq!(what("git checkout "), argument("git", &["checkout"]));
        assert_eq!(what("/usr/bin/git ch"), argument("git", &[]));
        assert_eq!(what("echo $HO"), What::Variable);
        assert_eq!(what("echo \"$"), What::Variable);
        assert_eq!(what("echo ${HO"), What::Variable);
        assert_eq!(what("cat > ou"), What::File { lead: 0 });
        assert_eq!(what("FOO=sr"), What::File { lead: 4 });
        // A command inside a substitution, and after one.
        assert_eq!(what("echo $(git ch"), argument("git", &[]));
        assert_eq!(what("echo $(git ch) fo"), argument("echo", &["$(git ch)"]));
        assert_eq!(what("ls > out sr"), argument("ls", &[]));
        // A comment, where the shell reads one: zsh only with `interactivecomments`.
        assert_eq!(target("ls # comm", 9, &Syntax::of(Adapter::Bash)), None);
        assert_eq!(what("ls # comm"), argument("ls", &["#"]));
    }

    #[test]
    fn precommands_run_the_command_after_them() {
        assert_eq!(what("sudo gi"), What::Command);
        assert_eq!(what("sudo "), What::Command);
        assert_eq!(what("sudo -u root gi"), What::Command);
        assert_eq!(what("sudo -u ro"), What::File { lead: 0 });
        assert_eq!(what("sudo -E git ch"), argument("git", &[]));
        assert_eq!(what("env FOO=1 make "), argument("make", &[]));
        assert_eq!(what("nohup sudo git push or"), argument("git", &["push"]));
        assert_eq!(what("command gi"), What::Command);
    }

    #[test]
    fn abbreviations_go_only_where_the_shell_runs_the_word_itself() {
        let position = |line: &str| at_end(line).unwrap().command_position;
        for line in ["", "gc", "ls | g", "ls; ", "FOO=1 g", "if g"] {
            assert!(position(line), "{line:?}");
        }
        for line in ["sudo g", "command g", "echo g", "'gc", "\"gc", "g\\c", "if"] {
            assert!(!position(line), "{line:?}");
        }
    }

    #[test]
    fn typed_text_quoting_and_offsets() {
        let found = at_end("cat 'my fi").unwrap();
        assert_eq!((found.start, found.raw.as_str()), (4, "'my fi"));
        assert_eq!(found.text, "my fi");
        assert_eq!(found.quoting, Quoting::Open('\''));
        assert!(found.quoted);
        let found = at_end("cat my\\ fi").unwrap();
        assert_eq!(
            (found.text.as_str(), found.quoting),
            ("my fi", Quoting::Plain)
        );
        let found = at_end("cat \"a b").unwrap();
        assert_eq!(found.quoting, Quoting::Open('"'));
        let found = at_end("cat ").unwrap();
        assert_eq!(
            (found.start, found.raw.as_str(), found.text.as_str()),
            (4, "", "")
        );
        assert!(!found.quoted && !found.expands);
        let found = at_end("ls ~/Doc").unwrap();
        assert!(!found.expands);
        assert!(at_end("ls *.t").unwrap().expands);
        // In the middle of a line, the word ends at the cursor.
        let line = "cat sr more";
        let found = target(line, 6, &Syntax::default()).unwrap();
        assert_eq!((found.start, found.text.as_str()), (4, "sr"));
        assert_eq!(variable_at("a$B_1"), Some(1));
        assert_eq!(variable_at("${"), Some(0));
        assert_eq!(variable_at("$HOME/x"), None);
    }
}
