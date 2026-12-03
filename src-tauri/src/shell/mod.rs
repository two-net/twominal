//! Shell Adapters (ARC-05): everything Twominal knows about particular shells, for the smart
//! command line (§4.6).
//!
//! An adapter starts its shell with a small integration script, without touching the user's
//! files (C-05). The script reports where prompts and commands begin and end (`markers`), from
//! which the session tells whether the shell waits at its prompt (`prompt`). The adapter also
//! says how to hand the shell a finished command, or the line to go on editing, so that the
//! shell's own history, aliases, functions and job control keep working (SCL-04). The script
//! also lists the shell's aliases, functions and builtins (`names`), for highlighting (SCL-21).
//! zsh and bash read a line much alike, so they share one lexer (`words`), told which of them
//! it reads for.
//!
//! zsh and bash have adapters (SCL-01). fish has features of its own, so the smart command line
//! stays out of its way (SCL-08); it is never launched or depended on (C-02). Other shells run as
//! in a plain terminal (SCL-03).

mod bash;
pub mod markers;
pub mod names;
pub mod prompt;
pub mod words;
mod zsh;

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::platform::{self, ShellCommand};

/// The shells Twominal tells apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Zsh,
    Bash,
    Fish,
    Other,
}

impl ShellKind {
    /// The kind of the shell at `path`, by its file name.
    pub fn of(path: &Path) -> Self {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        match name.trim_start_matches('-') {
            "zsh" => Self::Zsh,
            "bash" => Self::Bash,
            "fish" => Self::Fish,
            _ => Self::Other,
        }
    }
}

/// The integration scripts, installed where shells can read them.
#[derive(Debug)]
pub struct Scripts {
    dir: PathBuf,
}

impl Scripts {
    /// Writes the scripts into `dir`, readable by the user only, so no one else can change what
    /// their shells run. Files already up to date are left alone.
    pub fn install(dir: PathBuf) -> io::Result<Self> {
        for (name, content) in zsh::FILES.iter().chain(bash::FILES) {
            let path = dir.join(name);
            if fs::read(&path).ok().as_deref() != Some(content.as_bytes()) {
                platform::fs::write_private_atomic(&path, content.as_bytes())?;
            }
        }
        for sub in ["", "zsh", "bash"] {
            fs::set_permissions(dir.join(sub), fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { dir })
    }
}

/// The scripts as installed when the app started, if that worked; sessions start without
/// integration otherwise.
pub struct Installed(pub Option<Arc<Scripts>>);

/// How a session's shell runs, and what the smart command line can do with it.
pub struct Setup {
    pub command: ShellCommand,
    pub integration: Option<Integration>,
    /// The shell has these features itself (fish): the smart command line is off for it.
    pub off: bool,
}

/// A shell started with integration.
#[derive(Clone, Debug)]
pub struct Integration {
    pub adapter: Adapter,
    /// Marks the shell's own markers; only the shell knows it.
    pub token: String,
}

/// Sets up the shell at `path` as a login shell, with integration when `scripts` are given and
/// it has an adapter.
pub fn setup(path: PathBuf, scripts: Option<&Scripts>) -> Setup {
    let kind = ShellKind::of(&path);
    let mut command = ShellCommand {
        path,
        login: true,
        args: Vec::new(),
        env: Vec::new(),
    };
    let token = platform::random_token();
    let adapter = match (kind, scripts) {
        (ShellKind::Zsh, Some(scripts)) => {
            let user_zdotdir = std::env::var("ZDOTDIR").ok().filter(|dir| !dir.is_empty());
            zsh::launch(&mut command, &scripts.dir, &token, user_zdotdir);
            Some(Adapter::Zsh)
        }
        (ShellKind::Bash, Some(scripts)) => {
            bash::launch(&mut command, &scripts.dir, &token);
            Some(Adapter::Bash)
        }
        _ => None,
    };
    Setup {
        command,
        integration: adapter.map(|adapter| Integration { adapter, token }),
        off: kind == ShellKind::Fish,
    }
}

/// How to talk to one kind of shell's line editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adapter {
    Zsh,
    Bash,
}

impl Adapter {
    /// The bytes that make the shell run `text`.
    pub fn run(self, text: &str) -> Vec<u8> {
        let text = clean(text);
        match self {
            Self::Zsh => zsh::run(&text),
            Self::Bash => bash::run(&text),
        }
    }

    /// The bytes that put `before` and `after` on the shell's own line, its cursor between
    /// them, without running anything.
    pub fn hand_off(self, before: &str, after: &str) -> Vec<u8> {
        let (before, after) = (clean(before), clean(after));
        match self {
            Self::Zsh => zsh::hand_off(&before, &after),
            Self::Bash => bash::hand_off(&before, &after),
        }
    }
}

/// `text` without control characters other than tab and newline. They could end a hand-over
/// early, or reach the shell as keys and signals rather than text. Line ends become newlines.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\r' { '\n' } else { c })
        .filter(|&c| c == '\t' || c == '\n' || !c.is_control())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_are_told_apart_by_name() {
        assert_eq!(ShellKind::of(Path::new("/bin/zsh")), ShellKind::Zsh);
        assert_eq!(ShellKind::of(Path::new("-zsh")), ShellKind::Zsh);
        assert_eq!(
            ShellKind::of(Path::new("/opt/homebrew/bin/bash")),
            ShellKind::Bash
        );
        assert_eq!(
            ShellKind::of(Path::new("/opt/homebrew/bin/fish")),
            ShellKind::Fish
        );
        assert_eq!(ShellKind::of(Path::new("/bin/sh")), ShellKind::Other);
        assert_eq!(ShellKind::of(Path::new("/bin/zshell")), ShellKind::Other);
    }

    #[test]
    fn only_text_reaches_the_shell() {
        assert_eq!(clean("a\tb\r\nc\rd"), "a\tb\nc\nd");
        assert_eq!(clean("x\x1b[201~\x03\x7f\u{9b}y"), "x[201~y");
        assert_eq!(clean("héllo 👋 世界"), "héllo 👋 世界");
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-shell-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn scripts_install_privately() {
        let dir = temp_dir("install");
        Scripts::install(dir.clone()).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        for name in ["zsh/.zshenv", "zsh/twominal.zsh", "bash/twominal.bash"] {
            assert_eq!(mode(&dir.join(name)), 0o600, "{name}");
        }
        for sub in ["", "zsh", "bash"] {
            assert_eq!(mode(&dir.join(sub)), 0o700, "{sub:?}");
        }
        // A changed script is put right; installing again is harmless.
        fs::write(dir.join("zsh/twominal.zsh"), "changed").unwrap();
        fs::set_permissions(dir.join("zsh"), fs::Permissions::from_mode(0o755)).unwrap();
        Scripts::install(dir.clone()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("zsh/twominal.zsh")).unwrap(),
            include_str!("zsh/twominal.zsh")
        );
        assert_eq!(mode(&dir.join("zsh")), 0o700);
    }

    #[test]
    fn zsh_starts_as_a_login_shell_through_its_zdotdir() {
        let scripts = Scripts {
            dir: PathBuf::from("/data/shell-integration"),
        };
        let setup = setup(PathBuf::from("/bin/zsh"), Some(&scripts));
        let integration = setup.integration.unwrap();
        assert_eq!(integration.adapter, Adapter::Zsh);
        assert_eq!(integration.token.len(), 32);
        assert!(setup.command.login);
        assert!(setup.command.args.is_empty());
        let env = |key: &str| {
            setup
                .command
                .env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            env("ZDOTDIR").as_deref(),
            Some("/data/shell-integration/zsh")
        );
        assert_eq!(env("TWOMINAL_TOKEN"), Some(integration.token));
        assert!(!setup.off);
    }

    #[test]
    fn bash_starts_with_the_init_file() {
        let scripts = Scripts {
            dir: PathBuf::from("/data/shell-integration"),
        };
        let setup = setup(PathBuf::from("/bin/bash"), Some(&scripts));
        assert_eq!(setup.integration.unwrap().adapter, Adapter::Bash);
        assert!(!setup.command.login);
        assert_eq!(
            setup.command.args,
            ["--init-file", "/data/shell-integration/bash/twominal.bash"]
        );
    }

    #[test]
    fn other_shells_start_plain() {
        let scripts = Scripts {
            dir: PathBuf::from("/data"),
        };
        for (shell, off) in [("/opt/homebrew/bin/fish", true), ("/bin/sh", false)] {
            let setup = setup(PathBuf::from(shell), Some(&scripts));
            assert!(setup.integration.is_none(), "{shell}");
            assert_eq!(setup.off, off, "{shell}");
            assert!(setup.command.login && setup.command.env.is_empty());
        }
        // Without scripts, e.g. with the smart command line turned off, nothing is added.
        let setup = setup(PathBuf::from("/bin/zsh"), None);
        assert!(setup.integration.is_none());
        assert!(setup.command.env.is_empty() && setup.command.args.is_empty());
    }

    #[test]
    fn tokens_differ() {
        assert_ne!(platform::random_token(), platform::random_token());
    }
}
