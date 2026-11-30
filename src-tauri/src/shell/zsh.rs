//! The zsh adapter. zsh stays a real login shell: Twominal points `ZDOTDIR` at its own `.zshenv`,
//! which gives zsh back the user's `ZDOTDIR` and startup files before loading the integration.
//!
//! The integration binds two keys no keyboard sends. `ESC [ 5000 ~` reads text up to
//! `ESC [ 201 ~`, the end of a bracketed paste, with zsh's own paste reader, and runs it as the
//! line; `ESC [ 5001 ~` reads two such texts and leaves them on the line around the cursor.
//! Reading the text as a paste means no key in it is taken as an editing command.

use std::path::Path;

use crate::platform::ShellCommand;

/// The scripts, by where they are installed.
pub const FILES: &[(&str, &str)] = &[
    ("zsh/.zshenv", include_str!("zsh/zshenv.zsh")),
    ("zsh/twominal.zsh", include_str!("zsh/twominal.zsh")),
];

const PASTE_END: &str = "\x1b[201~";

/// Starts zsh through the integration's `ZDOTDIR`, remembering the user's own.
pub fn launch(
    command: &mut ShellCommand,
    scripts: &Path,
    token: &str,
    user_zdotdir: Option<String>,
) {
    let zdotdir = scripts.join("zsh").to_string_lossy().into_owned();
    command.env.push(("ZDOTDIR".into(), zdotdir));
    if let Some(dir) = user_zdotdir {
        command.env.push(("TWOMINAL_ZDOTDIR".into(), dir));
    }
    command.env.push(("TWOMINAL_TOKEN".into(), token.into()));
}

/// Runs `text`, which holds no control characters but tab and newline.
pub fn run(text: &str) -> Vec<u8> {
    format!("\x1b[5000~{text}{PASTE_END}").into_bytes()
}

/// Leaves `before` and `after` on zsh's line with the cursor between them.
pub fn hand_off(before: &str, after: &str) -> Vec<u8> {
    format!("\x1b[5001~{before}{PASTE_END}{after}{PASTE_END}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_users_zdotdir_is_kept_for_the_integration_to_restore() {
        let mut command = ShellCommand {
            path: PathBuf::from("/bin/zsh"),
            login: true,
            args: Vec::new(),
            env: Vec::new(),
        };
        launch(
            &mut command,
            Path::new("/d"),
            "t",
            Some("/home/me/.config/zsh".into()),
        );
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
        assert_eq!(run("ls\t-l"), b"\x1b[5000~ls\t-l\x1b[201~");
        assert_eq!(
            hand_off("git ch", " main"),
            b"\x1b[5001~git ch\x1b[201~ main\x1b[201~"
        );
    }
}
