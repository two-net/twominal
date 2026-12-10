//! Shell Adapters (ARC-05): everything Twominal knows about particular shells, for the smart
//! command line (§4.6).
//!
//! An adapter starts its shell with a small integration script, without touching the user's
//! files (C-05). The script reports where prompts and commands begin and end (`markers`), from
//! which the session tells whether the shell waits at its prompt (`prompt`). The adapter also
//! says how to hand the shell a finished command, or the line to go on editing, so that the
//! shell's own history, aliases, functions and job control keep working (SCL-04), and how to have
//! it run a program at the prompt, such as the user's editor or `man`, then take back the line as
//! it was (SCL-63, SCL-64). The script also lists the shell's aliases, functions and builtins
//! (`names`), for highlighting (SCL-21).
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
use std::sync::{Arc, OnceLock};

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
            } else {
                platform::fs::keep_private(&path);
            }
        }
        for sub in ["", "zsh", "bash"] {
            fs::set_permissions(dir.join(sub), fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { dir })
    }
}

/// The scripts, installed in the background as the app starts, so the first window need not
/// wait for the disk (PERF-01). Sessions wait for them, and start without integration if
/// installing failed.
pub struct Installed(Arc<OnceLock<Option<Arc<Scripts>>>>);

impl Installed {
    /// Starts installing the scripts into `dir`.
    pub fn start(dir: PathBuf) -> Self {
        let slot = Arc::new(OnceLock::new());
        let filled = slot.clone();
        let install = move || {
            // A panic counts as failing to install, so sessions never wait for scripts that
            // will never come (REL-02).
            let scripts = std::panic::catch_unwind(|| Scripts::install(dir))
                .unwrap_or_else(|_| Err(std::io::Error::other("a bug stopped it")))
                .map_err(|err| eprintln!("The shell integration couldn’t be installed: {err}"))
                .ok()
                .map(Arc::new);
            let _ = filled.set(scripts);
        };
        if let Err(err) = std::thread::Builder::new()
            .name("shell-integration".into())
            .spawn(install)
        {
            eprintln!("The shell integration couldn’t be installed: {err}");
            let _ = slot.set(None);
        }
        Self(slot)
    }

    /// The scripts once installed, or `None` if that failed.
    pub fn get(&self) -> Option<Arc<Scripts>> {
        self.0.wait().clone()
    }
}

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
    /// Where the session leaves a program for the shell to run at its prompt, for a shell that
    /// can't read one from its keys (bash). In the app's private temporary directory.
    pub program_file: Option<PathBuf>,
}

/// Sets up the shell at `path` as a login shell, with integration when `scripts` are given and
/// it has an adapter. A `private` shell with integration keeps no history file (SCL-45).
pub fn setup(path: PathBuf, scripts: Option<&Scripts>, private: bool) -> Setup {
    let kind = ShellKind::of(&path);
    let mut command = ShellCommand {
        path,
        login: true,
        args: Vec::new(),
        env: Vec::new(),
    };
    let token = platform::random_token();
    let mut program_file = None;
    let adapter = match (kind, scripts) {
        (ShellKind::Zsh, Some(scripts)) => {
            let user_zdotdir = std::env::var("ZDOTDIR").ok().filter(|dir| !dir.is_empty());
            zsh::launch(&mut command, &scripts.dir, &token, user_zdotdir);
            Some(Adapter::Zsh)
        }
        (ShellKind::Bash, Some(scripts)) => {
            // Named by a token of its own: the session's is never shown to programs.
            program_file = platform::fs::private_temp_dir(&std::env::temp_dir())
                .ok()
                .map(|dir| dir.join(format!("program-{}.bash", platform::random_token())));
            bash::launch(&mut command, &scripts.dir, &token, program_file.as_deref());
            Some(Adapter::Bash)
        }
        _ => None,
    };
    if private && adapter.is_some() {
        command.env.push(("TWOMINAL_PRIVATE".into(), "1".into()));
    }
    Setup {
        command,
        integration: adapter.map(|adapter| Integration {
            adapter,
            token,
            program_file,
        }),
        off: kind == ShellKind::Fish,
    }
}

/// A shell's own history file, with the commands in it, oldest first, each with when it ran, or 0
/// where the file doesn't say: what Twominal offers to import (SCL-46).
pub struct ShellHistory {
    pub shell: &'static str,
    pub path: PathBuf,
    pub commands: Vec<(String, u64)>,
}

/// Reads the commands in a shell's history file, as `ShellHistory` holds them.
type ParseHistory = fn(&[u8]) -> Vec<(String, u64)>;

/// The history files zsh and bash keep unless told otherwise, with what they hold. zsh keeps
/// its file in `zdotdir`, else in `home`. Files that are missing or hold no command are left out.
///
/// The file written longest ago comes first. Neither shell times its commands unless told to,
/// so this order is what tells an old `.bash_history` from the shell in use today.
pub fn histories(home: &Path, zdotdir: Option<&Path>) -> Vec<ShellHistory> {
    let zdotdir = zdotdir.unwrap_or(home);
    let files: [(&str, PathBuf, ParseHistory); 2] = [
        ("zsh", zdotdir.join(".zsh_history"), zsh::parse_history),
        ("bash", home.join(".bash_history"), bash::parse_history),
    ];
    let mut found: Vec<_> = files
        .into_iter()
        .filter_map(|(shell, path, parse)| {
            let commands = parse(&fs::read(&path).ok()?);
            let written = fs::metadata(&path).and_then(|meta| meta.modified()).ok();
            (!commands.is_empty()).then_some((
                written,
                ShellHistory {
                    shell,
                    path,
                    commands,
                },
            ))
        })
        .collect();
    found.sort_by_key(|(written, _)| *written);
    found.into_iter().map(|(_, history)| history).collect()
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

    /// The bytes that make the shell run `command` at its prompt with the terminal, such as the
    /// user's editor or `man` (SCL-63, SCL-64). The shell then draws its prompt again, empty,
    /// and reports `Marker::Resumed`. bash reads the command from `file`, written here first.
    pub fn program(self, command: &str, file: Option<&Path>) -> io::Result<Vec<u8>> {
        let command = clean(command);
        match self {
            Self::Zsh => Ok(zsh::program(&command)),
            Self::Bash => {
                let file = file.ok_or_else(|| io::Error::other("bash has no program file"))?;
                platform::fs::write_private_atomic(file, command.as_bytes())?;
                Ok(bash::program())
            }
        }
    }

    /// The name editors know the shell's code by, for the file ⌥E edits.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zsh => "zsh",
            Self::Bash => "bash",
        }
    }
}

/// `word` quoted for zsh and bash alike, so it reaches a program as it is: words of only plain
/// characters as they are, others in single quotes.
pub fn quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// `text` without control characters other than tab and newline. They could end a hand-over
/// early, or reach the shell as keys and signals rather than text. Line ends become newlines.
pub(crate) fn clean(text: &str) -> String {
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
    fn words_are_quoted_for_either_shell() {
        assert_eq!(quote("git-commit"), "git-commit");
        assert_eq!(quote("/tmp/x/command-1.zsh"), "/tmp/x/command-1.zsh");
        assert_eq!(quote("my file"), "'my file'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
        assert_eq!(quote("$HOME;`x`"), "'$HOME;`x`'");
    }

    #[test]
    fn programs_go_to_zsh_with_their_key_and_to_bash_through_its_file() {
        assert_eq!(
            Adapter::Zsh.program("man ls", None).unwrap(),
            b"\x1b[5002~man ls\x1b[201~"
        );
        let file = temp_dir("program").join("program.bash");
        assert_eq!(
            Adapter::Bash.program("man\x1b ls", Some(&file)).unwrap(),
            b"\x1b[5002~"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "man ls");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Adapter::Bash.program("man ls", None).is_err());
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
        let setup = setup(PathBuf::from("/bin/zsh"), Some(&scripts), false);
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
        assert_eq!(env("TWOMINAL_PRIVATE"), None);
        assert!(!setup.off);
    }

    #[test]
    fn bash_starts_with_the_init_file() {
        let scripts = Scripts {
            dir: PathBuf::from("/data/shell-integration"),
        };
        let setup = setup(PathBuf::from("/bin/bash"), Some(&scripts), false);
        assert_eq!(setup.integration.unwrap().adapter, Adapter::Bash);
        assert!(!setup.command.login);
        assert_eq!(
            setup.command.args,
            ["--init-file", "/data/shell-integration/bash/twominal.bash"]
        );
    }

    #[test]
    fn private_shells_are_told_so_through_the_integration() {
        let scripts = Scripts {
            dir: PathBuf::from("/data"),
        };
        for shell in ["/bin/zsh", "/bin/bash"] {
            let setup = setup(PathBuf::from(shell), Some(&scripts), true);
            assert!(
                setup
                    .command
                    .env
                    .contains(&("TWOMINAL_PRIVATE".into(), "1".into())),
                "{shell}"
            );
        }
        let setup = setup(PathBuf::from("/bin/sh"), Some(&scripts), true);
        assert!(setup.command.env.is_empty(), "nothing to read it");
    }

    #[test]
    fn shell_history_files_are_found_in_home() {
        let home = temp_dir("histories");
        let zdotdir = home.join("zsh");
        fs::create_dir_all(&zdotdir).unwrap();
        assert!(histories(&home, None).is_empty());
        fs::write(home.join(".bash_history"), "ls\nmake\n").unwrap();
        fs::write(home.join(".zsh_history"), "").unwrap();
        let found = histories(&home, None);
        assert_eq!(found.len(), 1, "an empty file is left out");
        assert_eq!(found[0].shell, "bash");
        assert_eq!(found[0].path, home.join(".bash_history"));
        assert_eq!(found[0].commands, [("ls".into(), 0), ("make".into(), 0)]);
        // zsh's file is in its ZDOTDIR.
        fs::write(zdotdir.join(".zsh_history"), ": 1:0;pwd\n").unwrap();
        let found = histories(&home, Some(&zdotdir));
        let zsh = found.iter().find(|file| file.shell == "zsh").unwrap();
        assert_eq!(zsh.path, zdotdir.join(".zsh_history"));
        assert_eq!(zsh.commands, [("pwd".into(), 1)]);
    }

    #[test]
    fn shell_history_files_come_oldest_first() {
        let home = temp_dir("histories-order");
        fs::create_dir_all(&home).unwrap();
        let written = |name: &str, secs: u64| {
            let path = home.join(name);
            fs::write(&path, "ls\n").unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        // Bash given up years ago for zsh: its commands come first, so zsh's count as newer.
        written(".zsh_history", 1_700_000_000);
        written(".bash_history", 1_500_000_000);
        let shells =
            |found: Vec<ShellHistory>| found.iter().map(|file| file.shell).collect::<Vec<_>>();
        assert_eq!(shells(histories(&home, None)), ["bash", "zsh"]);
        written(".bash_history", 1_800_000_000);
        assert_eq!(shells(histories(&home, None)), ["zsh", "bash"]);
    }

    #[test]
    fn other_shells_start_plain() {
        let scripts = Scripts {
            dir: PathBuf::from("/data"),
        };
        for (shell, off) in [("/opt/homebrew/bin/fish", true), ("/bin/sh", false)] {
            let setup = setup(PathBuf::from(shell), Some(&scripts), false);
            assert!(setup.integration.is_none(), "{shell}");
            assert_eq!(setup.off, off, "{shell}");
            assert!(setup.command.login && setup.command.env.is_empty());
        }
        // Without scripts, e.g. with the smart command line turned off, nothing is added.
        let setup = setup(PathBuf::from("/bin/zsh"), None, true);
        assert!(setup.integration.is_none());
        assert!(setup.command.env.is_empty() && setup.command.args.is_empty());
    }

    #[test]
    fn tokens_differ() {
        assert_ne!(platform::random_token(), platform::random_token());
    }
}
