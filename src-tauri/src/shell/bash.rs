//! The bash adapter. bash runs the integration as its `--init-file`, which reads the login files
//! itself first; a login shell would ignore the init file. This works the same in every bash
//! from the 3.2 that ships with macOS onwards.
//!
//! bash 3.2 cannot set its line from a function, so commands are typed into readline. Tabs and
//! newlines are quoted with ⌃V, so readline inserts them rather than completing or running, and
//! the whole command reaches bash as one line, recorded as one history entry.
//!
//! A program to run at the prompt, such as the user's editor or `man` (SCL-63, SCL-64), goes
//! through a file: the function a key runs (`bind -x`) can't read what follows the key, which
//! readline may already have taken. The session names the file at launch.

use std::path::Path;

use crate::platform::ShellCommand;

/// The scripts, by where they are installed.
pub const FILES: &[(&str, &str)] = &[("bash/twominal.bash", include_str!("bash/twominal.bash"))];

/// readline's quoted-insert.
const QUOTE: char = '\x16';
/// The cursor-left key.
const LEFT: &str = "\x1b[D";

/// Starts bash with the integration as its init file. argv[0] does not begin with `-`: as a
/// login shell, bash would not read it.
pub fn launch(command: &mut ShellCommand, scripts: &Path, token: &str, program: Option<&Path>) {
    command.login = false;
    let init = scripts.join("bash/twominal.bash");
    command.args = vec!["--init-file".into(), init.to_string_lossy().into_owned()];
    command.env.push(("TWOMINAL_TOKEN".into(), token.into()));
    if let Some(program) = program {
        let program = program.to_string_lossy().into_owned();
        command.env.push(("TWOMINAL_PROGRAM".into(), program));
    }
}

/// `text` as keys that make readline insert it as it is.
fn typed(text: &str) -> String {
    let mut keys = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\t' || c == '\n' {
            keys.push(QUOTE);
        }
        keys.push(c);
    }
    keys
}

/// Runs `text`, which holds no control characters but tab and newline.
pub fn run(text: &str) -> Vec<u8> {
    format!("{}\r", typed(text)).into_bytes()
}

/// Leaves `before` and `after` on readline's line with the cursor between them.
pub fn hand_off(before: &str, after: &str) -> Vec<u8> {
    let mut keys = typed(before);
    keys.push_str(&typed(after));
    keys.push_str(&LEFT.repeat(after.chars().count()));
    keys.into_bytes()
}

/// Runs the command in the session's program file at the prompt.
pub fn program() -> Vec<u8> {
    b"\x1b[5002~".to_vec()
}

/// The commands in a bash history file, oldest first, each with when it ran. With
/// `HISTTIMEFORMAT` set, bash writes `#<seconds>` before each command, and the lines up to the
/// next such line are one command, as readline reads them back. Without, each line is a command,
/// and when it ran isn't known (0).
pub fn parse_history(bytes: &[u8]) -> Vec<(String, u64)> {
    let text = String::from_utf8_lossy(bytes);
    let stamp = |line: &str| {
        let digits = line.strip_prefix('#')?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u64>().ok()
    };
    let mut commands: Vec<(String, u64)> = Vec::new();
    let mut timed = false;
    for line in text.lines() {
        if let Some(time) = stamp(line) {
            commands.push((String::new(), time));
            timed = true;
            continue;
        }
        match commands.last_mut() {
            Some((command, _)) if timed => {
                if !command.is_empty() {
                    command.push('\n');
                }
                command.push_str(line);
            }
            _ => commands.push((line.to_owned(), 0)),
        }
    }
    commands.retain(|(command, _)| !command.is_empty());
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_and_newlines_are_quoted() {
        assert_eq!(run("printf 'a\tb'"), b"printf 'a\x16\tb'\r");
        assert_eq!(run("for x\ndo :\ndone"), b"for x\x16\ndo :\x16\ndone\r");
    }

    #[test]
    fn the_cursor_is_moved_back_over_the_text_after_it() {
        assert_eq!(
            hand_off("git ch", "é x"),
            b"git ch\xc3\xa9 x\x1b[D\x1b[D\x1b[D"
        );
        assert_eq!(hand_off("ls", ""), b"ls");
    }

    #[test]
    fn history_files_are_read_with_or_without_times() {
        assert_eq!(
            parse_history(b"ls -l\ngit status\n#not a stamp\n"),
            [
                ("ls -l".into(), 0),
                ("git status".into(), 0),
                ("#not a stamp".into(), 0),
            ]
        );
        assert_eq!(
            parse_history(b"#1700000000\nmake\n#1700000005\nfor x in a\ndo :\ndone\n#1700000009\n"),
            [
                ("make".into(), 1_700_000_000),
                ("for x in a\ndo :\ndone".into(), 1_700_000_005),
            ]
        );
        assert!(parse_history(b"").is_empty());
    }
}
