//! The zsh adapter. zsh stays a real login shell: Twominal points `ZDOTDIR` at its own `.zshenv`,
//! which gives zsh back the user's `ZDOTDIR` and startup files before loading the integration.
//!
//! The integration binds three keys no keyboard sends. `ESC [ 5000 ~` reads text up to
//! `ESC [ 201 ~`, the end of a bracketed paste, with zsh's own paste reader, and runs it as the
//! line; `ESC [ 5001 ~` reads two such texts and leaves them on the line around the cursor;
//! `ESC [ 5002 ~` reads a command and runs it at the prompt, such as the user's editor or `man`,
//! then draws the prompt again. Reading the text as a paste means no key in it is taken as an
//! editing command.

use std::io;
use std::path::{Path, PathBuf};

use super::builtins::{CD, ECHO, EXPORT, JOBS, KILL, PUSHD, READONLY, TYPE, UNSET, WHENCE, WHERE};
use super::words::Dialect;
use super::{Env, LineEditor, ShellAdapter};
use crate::platform::ShellCommand;

pub struct Zsh;

/// How zsh reads a line.
static DIALECT: Dialect = Dialect {
    keywords: &[
        "!", "{", "}", "[[", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for",
        "function", "if", "select", "then", "time", "until", "while", "repeat", "foreach", "end",
        "nocorrect", "noglob",
    ],
    separators: &[";;", ";&", ";|", ";", "||", "|&", "|", "&&", "&|", "&!", "&"],
    empty_commands: true,
    clobber_forms: true,
    // `interactivecomments` is off unless set.
    comments: false,
    short_forms: true,
    brace_closes_anywhere: true,
    anonymous_functions: true,
    time_is_precommand: false,
    bare_regex: false,
    equals_expansion: true,
    builtins: &[
        &CD, &PUSHD, &ECHO, &EXPORT, &UNSET, &READONLY, &TYPE, &KILL, &JOBS, &WHENCE, &WHERE,
    ],
    precommands: &["command", "builtin", "exec", "noglob", "nocorrect", "time"],
    special_starts: &['%', '^'],
};

impl ShellAdapter for Zsh {
    fn name(&self) -> &'static str {
        "zsh"
    }

    fn scripts(&self) -> &'static [(&'static str, &'static str)] {
        &[
            ("zsh/.zshenv", include_str!("zsh/zshenv.zsh")),
            ("zsh/twominal.zsh", include_str!("zsh/twominal.zsh")),
        ]
    }

    fn dialect(&self) -> &'static Dialect {
        &DIALECT
    }

    /// Starts zsh through the integration's `ZDOTDIR`, remembering the user's own.
    fn launch(
        &self,
        command: &mut ShellCommand,
        scripts: &Path,
        token: &str,
        env: Env,
    ) -> Box<dyn LineEditor> {
        let zdotdir = scripts.join("zsh").to_string_lossy().into_owned();
        command.env.push(("ZDOTDIR".into(), zdotdir));
        if let Some(dir) = user_zdotdir(env) {
            command
                .env
                .push(("TWOMINAL_ZDOTDIR".into(), dir.to_string_lossy().into_owned()));
        }
        command.env.push(("TWOMINAL_TOKEN".into(), token.into()));
        Box::new(ZshEditor)
    }

    /// `.zsh_history` in the user's `ZDOTDIR`, else in their home.
    fn history_file(&self, home: &Path, env: Env) -> PathBuf {
        user_zdotdir(env)
            .unwrap_or_else(|| home.to_owned())
            .join(".zsh_history")
    }

    fn parse_history(&self, bytes: &[u8]) -> Vec<(String, u64)> {
        parse_history(bytes)
    }
}

/// The user's own `ZDOTDIR`, if they set one.
fn user_zdotdir(env: Env) -> Option<PathBuf> {
    env("ZDOTDIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

const PASTE_END: &str = "\x1b[201~";

/// zsh's line editor, reached through the three keys the integration binds.
struct ZshEditor;

impl LineEditor for ZshEditor {
    /// Runs `text`, which holds no control characters but tab and newline.
    fn run(&self, text: &str) -> Vec<u8> {
        format!("\x1b[5000~{text}{PASTE_END}").into_bytes()
    }

    /// Leaves `before` and `after` on zsh's line with the cursor between them.
    fn hand_off(&self, before: &str, after: &str) -> Vec<u8> {
        format!("\x1b[5001~{before}{PASTE_END}{after}{PASTE_END}").into_bytes()
    }

    /// Runs `command` at the prompt, then takes back the line as it was.
    fn program(&mut self, command: &str) -> io::Result<Vec<u8>> {
        Ok(format!("\x1b[5002~{command}{PASTE_END}").into_bytes())
    }
}

/// zsh's marker for a byte it stores changed: the byte that follows is the original XOR 32.
const META: u8 = 0x83;

/// The commands in a zsh history file, oldest first, each with when it started: the extended
/// format (`: <start>:<elapsed>;<command>`) says, the plain one doesn't (0). zsh ends each line
/// of a command but the last with a backslash. Bytes zsh stores "metafied" are restored first,
/// and text that isn't UTF-8 is kept as well as it can be.
fn parse_history(bytes: &[u8]) -> Vec<(String, u64)> {
    let mut plain = Vec::with_capacity(bytes.len());
    let mut bytes = bytes.iter();
    while let Some(&byte) = bytes.next() {
        match byte {
            META => plain.extend(bytes.next().map(|next| next ^ 32)),
            _ => plain.push(byte),
        }
    }
    let text = String::from_utf8_lossy(&plain);
    let mut lines = text.lines();
    let mut commands = Vec::new();
    while let Some(line) = lines.next() {
        let mut command = line.to_owned();
        while command.ends_with('\\') {
            let Some(next) = lines.next() else { break };
            command.pop();
            command.push('\n');
            command.push_str(next);
        }
        commands.push(extended(&command).unwrap_or((command, 0)));
    }
    commands
}

/// The command and its start time in a line of the extended history format.
fn extended(line: &str) -> Option<(String, u64)> {
    let (stamp, command) = line.strip_prefix(": ")?.split_once(';')?;
    let (start, elapsed) = stamp.split_once(':')?;
    elapsed.trim().parse::<u64>().ok()?;
    Some((command.to_owned(), start.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_zdotdir_is_kept_for_the_integration_to_restore() {
        let mut command = ShellCommand {
            path: PathBuf::from("/bin/zsh"),
            login: true,
            args: Vec::new(),
            env: Vec::new(),
        };
        let env = |name: &str| (name == "ZDOTDIR").then(|| "/home/me/.config/zsh".into());
        Zsh.launch(&mut command, Path::new("/d"), "t", &env);
        assert_eq!(
            command.env,
            [
                ("ZDOTDIR".into(), "/d/zsh".into()),
                ("TWOMINAL_ZDOTDIR".into(), "/home/me/.config/zsh".into()),
                ("TWOMINAL_TOKEN".into(), "t".into()),
            ]
        );
    }

    #[test]
    fn commands_travel_as_pastes() {
        assert_eq!(ZshEditor.run("ls\t-l"), b"\x1b[5000~ls\t-l\x1b[201~");
        assert_eq!(
            ZshEditor.hand_off("git ch", " main"),
            b"\x1b[5001~git ch\x1b[201~ main\x1b[201~"
        );
    }

    #[test]
    fn history_files_are_read_in_both_formats() {
        // `→` is 0xe2 0x86 0x92; zsh stores the last two metafied.
        let mut file = b": 1700000000:0;git checkout main\n".to_vec();
        file.extend(b": 1700000005:2;for x in a b\\\ndo echo $x\\\ndone\n");
        file.extend(b": 1700000009:0;echo \xe2\x83\xa6\x83\xb2\n");
        file.extend(b"ls -l\n");
        file.extend(b": not a stamp;x\n");
        assert_eq!(
            parse_history(&file),
            [
                ("git checkout main".into(), 1_700_000_000),
                ("for x in a b\ndo echo $x\ndone".into(), 1_700_000_005),
                ("echo →".into(), 1_700_000_009),
                ("ls -l".into(), 0),
                (": not a stamp;x".into(), 0),
            ]
        );
        assert!(parse_history(b"").is_empty());
    }
}
