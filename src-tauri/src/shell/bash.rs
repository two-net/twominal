//! The bash adapter. bash runs the integration as its `--init-file`, which reads the login files
//! itself first; a login shell would ignore the init file. This works the same in every bash
//! from the 3.2 that ships with macOS onwards.
//!
//! bash 3.2 cannot set its line from a function, so commands are typed into readline. Tabs and
//! newlines are quoted with ⌃V, so readline inserts them rather than completing or running, and
//! the whole command reaches bash as one line, recorded as one history entry.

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
pub fn launch(command: &mut ShellCommand, scripts: &Path, token: &str) {
    command.login = false;
    let init = scripts.join("bash/twominal.bash");
    command.args = vec!["--init-file".into(), init.to_string_lossy().into_owned()];
    command.env.push(("TWOMINAL_TOKEN".into(), token.into()));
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
}
