//! Shell Adapters (ARC-05): everything Twominal knows about particular shells, for the smart
//! command line (§4.6). Each shell it supports has one adapter, in a file of its own, and is
//! listed once in `SHELLS`; supporting another shell means adding its adapter there.
//!
//! An adapter starts its shell with a small integration script, without touching the user's
//! files (C-05). The script reports where prompts and commands begin and end (`markers`), from
//! which the session tells whether the shell waits at its prompt (`prompt`). The adapter also
//! says how to hand the shell a finished command, or the line to go on editing, so that the
//! shell's own history, aliases, functions and job control keep working (SCL-04), and how to have
//! it run a program at the prompt, such as the user's editor or `man`, then take back the line as
//! it was (SCL-63, SCL-64). The script also lists the shell's aliases, functions and builtins
//! (`names`), for highlighting (SCL-21), and the adapter describes how its shell reads a line
//! (`words::Dialect`), where its history file is and how to read it (SCL-46).
//!
//! What the adapters share needs no shell of its own: the markers are Twominal's, each shell's
//! script speaks them, and the lexer reads the constructs a dialect names.
//!
//! zsh and bash have adapters (SCL-01). fish has features of its own, so the smart command line
//! stays out of its way (SCL-08); it is never launched or depended on (C-02). Other shells run as
//! in a plain terminal (SCL-03).

mod bash;
mod fish;
mod builtins;
pub mod markers;
pub mod names;
pub mod prompt;
pub mod words;
mod zsh;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::platform::{self, ShellCommand};
use words::Dialect;

/// Reads a variable of Twominal's own environment, which shells started from it inherit.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// What a shell adapter knows of its shell (ARC-05).
pub trait ShellAdapter: Sync {
    /// The shell's name: the file name it is found by, its scripts' folder, and what editors
    /// call its code.
    fn name(&self) -> &'static str;

    /// The integration scripts, by where they are installed: in the folder named for the shell.
    fn scripts(&self) -> &'static [(&'static str, &'static str)];

    /// How the shell reads a line.
    fn dialect(&self) -> &'static Dialect;

    /// Sets up `command` to start the shell with the integration in `scripts`, which marks what
    /// it reports with `token`, and gives what talks to its line editor.
    fn launch(
        &self,
        command: &mut ShellCommand,
        scripts: &Path,
        token: &str,
        env: Env,
    ) -> Box<dyn LineEditor>;

    /// Where the shell keeps its history unless told otherwise.
    fn history_file(&self, home: &Path, env: Env) -> PathBuf;

    /// The commands in the shell's history file, oldest first, each with when it ran, or 0
    /// where the file doesn't say.
    fn parse_history(&self, bytes: &[u8]) -> Vec<(String, u64)>;
}

/// How to talk to one session's shell's line editor. The text it gets holds no control
/// characters but tab and newline.
pub trait LineEditor: Send {
    /// The bytes that make the shell run `text`.
    fn run(&self, text: &str) -> Vec<u8>;

    /// The bytes that put `before` and `after` on the shell's own line, its cursor between them,
    /// without running anything.
    fn hand_off(&self, before: &str, after: &str) -> Vec<u8>;

    /// The bytes that make the shell run `command` at its prompt with the terminal, such as the
    /// user's editor or `man` (SCL-63, SCL-64). The shell then draws its prompt again, empty,
    /// and reports `Marker::Resumed`.
    fn program(&mut self, command: &str) -> io::Result<Vec<u8>>;

    /// The program run at the prompt finished.
    fn program_finished(&mut self) {}
}

/// What Twominal knows of a shell it can tell by name.
pub enum Known {
    /// A shell the smart command line works with, through its adapter.
    Adapter(&'static dyn ShellAdapter),
    /// A shell with the smart command line's features of its own, by its name: the smart command
    /// line stays out of its way (SCL-08).
    OwnFeatures(&'static str),
}

impl Known {
    /// The shell's name, as its file is called.
    pub fn name(&self) -> &'static str {
        match self {
            Known::Adapter(adapter) => adapter.name(),
            Known::OwnFeatures(name) => name,
        }
    }

    fn adapter(&self) -> Option<&'static dyn ShellAdapter> {
        match self {
            Known::Adapter(adapter) => Some(*adapter),
            Known::OwnFeatures(_) => None,
        }
    }
}

/// Every shell Twominal knows, each through one adapter (ARC-05).
pub static SHELLS: &[Known] = &[
    Known::Adapter(&zsh::Zsh),
    Known::Adapter(&bash::Bash),
    fish::FISH,
];

/// The adapter whose dialect reads lines no shell claims, such as the commands in the history.
pub static FALLBACK: &dyn ShellAdapter = &bash::Bash;

/// What Twominal knows of the shell at `path`, by its file name, among `shells`.
fn recognise(shells: &'static [Known], path: &Path) -> Option<&'static Known> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let name = name.trim_start_matches('-');
    shells.iter().find(|known| known.name() == name)
}

/// How zsh and bash read a line, for tests elsewhere that need a shell's own syntax.
#[cfg(test)]
pub mod testing {
    use super::words::Syntax;
    use super::ShellAdapter;

    pub fn zsh() -> Syntax {
        Syntax::of(super::zsh::Zsh.dialect())
    }

    pub fn bash() -> Syntax {
        Syntax::of(super::bash::Bash.dialect())
    }

    /// Both, by name.
    pub fn both() -> [(&'static str, Syntax); 2] {
        [("zsh", zsh()), ("bash", bash())]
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
        Self::install_in(SHELLS, dir)
    }

    fn install_in(shells: &'static [Known], dir: PathBuf) -> io::Result<Self> {
        let adapters = shells.iter().filter_map(Known::adapter);
        for adapter in adapters.clone() {
            for (name, content) in adapter.scripts() {
                platform::fs::write_private_if_changed(&dir.join(name), content.as_bytes())?;
            }
        }
        platform::fs::make_private_dir(&dir)?;
        for adapter in adapters {
            platform::fs::make_private_dir(&dir.join(adapter.name()))?;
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

/// A shell started with integration, and its line editor.
pub struct Integration {
    pub adapter: &'static dyn ShellAdapter,
    /// Marks the shell's own markers; only the shell knows it.
    pub token: String,
    editor: Box<dyn LineEditor>,
}

impl std::fmt::Debug for Integration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Integration")
            .field("adapter", &self.adapter.name())
            .finish_non_exhaustive()
    }
}

impl Integration {
    /// The bytes that make the shell run `text`.
    pub fn run(&self, text: &str) -> Vec<u8> {
        self.editor.run(&clean(text))
    }

    /// The bytes that put `before` and `after` on the shell's own line, its cursor between
    /// them, without running anything.
    pub fn hand_off(&self, before: &str, after: &str) -> Vec<u8> {
        self.editor.hand_off(&clean(before), &clean(after))
    }

    /// The bytes that make the shell run `command` at its prompt (SCL-63, SCL-64).
    pub fn program(&mut self, command: &str) -> io::Result<Vec<u8>> {
        self.editor.program(&clean(command))
    }

    /// The program run at the prompt finished.
    pub fn program_finished(&mut self) {
        self.editor.program_finished();
    }
}

/// Sets up the shell at `path` as a login shell, with integration when `scripts` are given and
/// it has an adapter. A `private` shell with integration keeps no history file (SCL-45).
pub fn setup(path: PathBuf, scripts: Option<&Scripts>, private: bool) -> Setup {
    setup_in(SHELLS, path, scripts, private, &platform::env_var)
}

fn setup_in(
    shells: &'static [Known],
    path: PathBuf,
    scripts: Option<&Scripts>,
    private: bool,
    env: Env,
) -> Setup {
    let known = recognise(shells, &path);
    let mut command = ShellCommand {
        path,
        login: true,
        args: Vec::new(),
        env: Vec::new(),
    };
    let integration = match (known.and_then(Known::adapter), scripts) {
        (Some(adapter), Some(scripts)) => {
            let token = platform::random_token();
            let editor = adapter.launch(&mut command, &scripts.dir, &token, env);
            if private {
                command.env.push(("TWOMINAL_PRIVATE".into(), "1".into()));
            }
            Some(Integration {
                adapter,
                token,
                editor,
            })
        }
        _ => None,
    };
    Setup {
        command,
        integration,
        off: matches!(known, Some(Known::OwnFeatures(_))),
    }
}

/// A shell's own history file, with the commands in it, oldest first, each with when it ran, or 0
/// where the file doesn't say: what Twominal offers to import (SCL-46).
pub struct ShellHistory {
    pub shell: &'static str,
    pub path: PathBuf,
    pub commands: Vec<(String, u64)>,
}

/// The history files the shells keep unless told otherwise, with what they hold. Files that are
/// missing or hold no command are left out.
///
/// The file written longest ago comes first. Shells don't time their commands unless told to,
/// so this order is what tells an old history file from the shell in use today.
pub fn histories(home: &Path) -> Vec<ShellHistory> {
    histories_in(SHELLS, home, &platform::env_var)
}

fn histories_in(shells: &'static [Known], home: &Path, env: Env) -> Vec<ShellHistory> {
    let mut found: Vec<_> = shells
        .iter()
        .filter_map(Known::adapter)
        .filter_map(|adapter| {
            let path = adapter.history_file(home, env);
            let (bytes, written) = platform::fs::read_with_time(&path).ok()?;
            let commands = adapter.parse_history(&bytes);
            (!commands.is_empty()).then_some((
                written,
                ShellHistory {
                    shell: adapter.name(),
                    path,
                    commands,
                },
            ))
        })
        .collect();
    found.sort_by_key(|(written, _)| *written);
    found.into_iter().map(|(_, history)| history).collect()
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
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn shells_are_told_apart_by_name() {
        let name = |path: &str| recognise(SHELLS, Path::new(path)).map(Known::name);
        assert_eq!(name("/bin/zsh"), Some("zsh"));
        assert_eq!(name("-zsh"), Some("zsh"));
        assert_eq!(name("/opt/homebrew/bin/bash"), Some("bash"));
        assert_eq!(name("/opt/homebrew/bin/fish"), Some("fish"));
        assert_eq!(name("/bin/sh"), None);
        assert_eq!(name("/bin/zshell"), None);
    }

    /// Every shell Twominal knows is one complete adapter, or one it stays out of the way of
    /// (ARC-05).
    #[test]
    fn every_shell_is_one_adapter() {
        let names: Vec<&str> = SHELLS.iter().map(Known::name).collect();
        let unique: std::collections::BTreeSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "{names:?}");
        let scripts = Scripts {
            dir: PathBuf::from("/data"),
        };
        for known in SHELLS {
            let name = known.name();
            for path in [format!("/x/{name}"), format!("-{name}")] {
                let setup = setup(PathBuf::from(path), Some(&scripts), false);
                match known {
                    Known::Adapter(adapter) => {
                        let integration = setup.integration.expect(name);
                        assert_eq!(integration.adapter.name(), name);
                        assert!(setup
                            .command
                            .env
                            .contains(&("TWOMINAL_TOKEN".into(), integration.token.clone())));
                        assert!(!setup.off);
                        assert!(!adapter.scripts().is_empty(), "{name}");
                        for (path, _) in adapter.scripts() {
                            assert!(path.starts_with(&format!("{name}/")), "{path}");
                        }
                        for line in ["ls -la | grep x", "for x in a b; do echo $x; done", "{ a; }"] {
                            words::lex(line, &words::Syntax::of(adapter.dialect()));
                        }
                    }
                    Known::OwnFeatures(_) => {
                        assert!(setup.integration.is_none() && setup.off, "{name}");
                    }
                }
            }
        }
        assert!(SHELLS.iter().any(|known| matches!(known, Known::Adapter(a) if a.name() == FALLBACK.name())));
    }

    /// A shell Twominal doesn't know yet, as its adapter would describe it.
    struct Ksh;

    struct KshEditor;

    impl LineEditor for KshEditor {
        fn run(&self, text: &str) -> Vec<u8> {
            format!("{text}\r").into_bytes()
        }
        fn hand_off(&self, before: &str, after: &str) -> Vec<u8> {
            format!("{before}{after}").into_bytes()
        }
        fn program(&mut self, command: &str) -> io::Result<Vec<u8>> {
            Ok(format!("{command}\r").into_bytes())
        }
    }

    impl ShellAdapter for Ksh {
        fn name(&self) -> &'static str {
            "ksh"
        }
        fn scripts(&self) -> &'static [(&'static str, &'static str)] {
            &[("ksh/twominal.ksh", "# integration")]
        }
        fn dialect(&self) -> &'static words::Dialect {
            FALLBACK.dialect()
        }
        fn launch(
            &self,
            command: &mut ShellCommand,
            scripts: &Path,
            token: &str,
            _env: Env,
        ) -> Box<dyn LineEditor> {
            let rc = scripts.join("ksh/twominal.ksh").to_string_lossy().into_owned();
            command.env.push(("ENV".into(), rc));
            command.env.push(("TWOMINAL_TOKEN".into(), token.into()));
            Box::new(KshEditor)
        }
        fn history_file(&self, home: &Path, _env: Env) -> PathBuf {
            home.join(".sh_history")
        }
        fn parse_history(&self, bytes: &[u8]) -> Vec<(String, u64)> {
            String::from_utf8_lossy(bytes)
                .lines()
                .map(|line| (line.to_owned(), 0))
                .collect()
        }
    }

    static WITH_KSH: &[Known] = &[Known::Adapter(&zsh::Zsh), Known::Adapter(&Ksh)];

    /// Supporting another shell means adding its adapter to the list, and nothing else (ARC-05).
    #[test]
    fn a_new_shell_needs_only_its_adapter() {
        let dir = temp_dir("new-shell");
        let scripts = Scripts::install_in(WITH_KSH, dir.clone()).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("ksh/twominal.ksh")).unwrap(),
            "# integration"
        );
        let mut setup = setup_in(WITH_KSH, PathBuf::from("/bin/ksh"), Some(&scripts), false, &no_env);
        let integration = setup.integration.as_mut().unwrap();
        assert_eq!(integration.adapter.name(), "ksh");
        assert_eq!(integration.run("ls\x1b"), b"ls\r", "cleaned first");
        assert_eq!(integration.program("man ls").unwrap(), b"man ls\r");
        fs::write(dir.join(".sh_history"), "make\n").unwrap();
        let found = histories_in(WITH_KSH, &dir, &no_env);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].shell, "ksh");
        assert_eq!(found[0].commands, [("make".into(), 0)]);
    }

    #[cfg(unix)]
    #[test]
    fn programs_go_to_zsh_with_their_key_and_to_bash_through_its_file() {
        let scripts = Scripts {
            dir: PathBuf::from("/data"),
        };
        let mut zsh = setup(PathBuf::from("/bin/zsh"), Some(&scripts), false)
            .integration
            .unwrap();
        assert_eq!(zsh.program("man ls").unwrap(), b"\x1b[5002~man ls\x1b[201~");
        let bash = setup(PathBuf::from("/bin/bash"), Some(&scripts), false);
        let file = bash
            .command
            .env
            .iter()
            .find(|(key, _)| key == "TWOMINAL_PROGRAM")
            .map(|(_, file)| PathBuf::from(file))
            .unwrap();
        let mut bash = bash.integration.unwrap();
        assert_eq!(bash.program("man\x1b ls").unwrap(), b"\x1b[5002~");
        assert_eq!(fs::read_to_string(&file).unwrap(), "man ls");
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        bash.program_finished();
        assert!(!file.exists(), "removed once the program finished");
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

    #[cfg(unix)]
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
        let setup = setup_in(SHELLS, PathBuf::from("/bin/zsh"), Some(&scripts), false, &no_env);
        let integration = setup.integration.unwrap();
        assert_eq!(integration.adapter.name(), "zsh");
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
        assert_eq!(setup.integration.unwrap().adapter.name(), "bash");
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
        assert!(histories_in(SHELLS, &home, &no_env).is_empty());
        fs::write(home.join(".bash_history"), "ls\nmake\n").unwrap();
        fs::write(home.join(".zsh_history"), "").unwrap();
        let found = histories_in(SHELLS, &home, &no_env);
        assert_eq!(found.len(), 1, "an empty file is left out");
        assert_eq!(found[0].shell, "bash");
        assert_eq!(found[0].path, home.join(".bash_history"));
        assert_eq!(found[0].commands, [("ls".into(), 0), ("make".into(), 0)]);
        // zsh's file is in its ZDOTDIR.
        fs::write(zdotdir.join(".zsh_history"), ": 1:0;pwd\n").unwrap();
        let env = |name: &str| (name == "ZDOTDIR").then(|| zdotdir.clone().into_os_string());
        let found = histories_in(SHELLS, &home, &env);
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
        assert_eq!(shells(histories_in(SHELLS, &home, &no_env)), ["bash", "zsh"]);
        written(".bash_history", 1_800_000_000);
        assert_eq!(shells(histories_in(SHELLS, &home, &no_env)), ["zsh", "bash"]);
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
        // Without scripts, e.g. with the smart command line turned off, nothing is added, but
        // fish still has features of its own.
        let setup = setup(PathBuf::from("/bin/zsh"), None, true);
        assert!(setup.integration.is_none());
        assert!(setup.command.env.is_empty() && setup.command.args.is_empty());
        assert!(super::setup(PathBuf::from("/usr/local/bin/fish"), None, false).off);
    }

    #[test]
    fn tokens_differ() {
        assert_ne!(platform::random_token(), platform::random_token());
    }
}
