//! The shell and its environment (SI-01, SI-02).

use std::collections::HashMap;
#[cfg(unix)]
use std::ffi::{c_char, CStr, OsString};
use std::io;
#[cfg(unix)]
use std::mem;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::ptr;

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, Options, Shell};

use super::pty::Spawned;

/// Used when the account names no usable shell. It ships with every supported macOS.
#[cfg(target_os = "macos")]
const FALLBACK_SHELL: &str = "/bin/zsh";
/// Used when the account names no usable shell: every Linux has it.
#[cfg(target_os = "linux")]
const FALLBACK_SHELL: &str = "/bin/sh";
/// Used when no PowerShell can run: every Windows has it.
#[cfg(windows)]
const FALLBACK_SHELL: &str = r"C:\Windows\System32\cmd.exe";
/// A shell's path as this system writes one, for the help that asks for one.
#[cfg(target_os = "macos")]
pub const SHELL_EXAMPLE: &str = "/bin/zsh";
#[cfg(target_os = "linux")]
pub const SHELL_EXAMPLE: &str = "/bin/bash";
#[cfg(windows)]
pub const SHELL_EXAMPLE: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
/// Used when the user's language and region have no UTF-8 locale on this system. Linux has
/// `C.UTF-8` built in; others it may not have generated.
#[cfg(not(target_os = "linux"))]
const FALLBACK_LOCALE: &str = "en_US.UTF-8";
#[cfg(target_os = "linux")]
const FALLBACK_LOCALE: &str = "C.UTF-8";

/// What a new pseudo-terminal runs.
pub enum Command {
    /// A shell, started through `login` as Terminal starts the login shell.
    Shell(ShellCommand),
    /// A program and its arguments, run as they are.
    #[cfg_attr(not(test), allow(dead_code))]
    Program(String, Vec<String>),
    /// A shell run directly rather than through `login`, so variables such as HOME stay as set.
    #[cfg(test)]
    Direct(ShellCommand),
}

/// A shell and how to start it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommand {
    pub path: PathBuf,
    /// argv[0] begins with `-`, which makes it a login shell.
    pub login: bool,
    pub args: Vec<String>,
    /// Variables to set on top of the SI-02 environment, e.g. for shell integration.
    pub env: Vec<(String, String)>,
}

/// What a new pseudo-terminal should run, where, and how big.
pub struct PtySpec {
    pub command: Command,
    pub cwd: PathBuf,
    pub size: WindowSize,
    pub app_version: String,
}

/// Starts a pseudo-terminal running `spec.command` with the SI-02 environment.
///
/// `window_id` only feeds alacritty's `ALACRITTY_WINDOW_ID`/`WINDOWID`, which it always sets.
pub fn spawn_pty(spec: PtySpec, window_id: u64) -> io::Result<Spawned> {
    let (program, args, shell, extra) = match spec.command {
        Command::Program(program, args) => (program, args, None, Vec::new()),
        Command::Shell(command) => {
            #[cfg(unix)]
            let user = account()
                .map(|account| account.user)
                .or_else(|| std::env::var("USER").ok());
            #[cfg(windows)]
            let user: Option<String> = None;
            let (program, args) = login_command(user.as_deref(), &command, hushlogin());
            (program, args, Some(command.path), command.env)
        }
        #[cfg(test)]
        Command::Direct(command) => {
            let (program, args) = login_command(None, &command, false);
            (program, args, Some(command.path), command.env)
        }
    };
    let mut env = shell_env(
        &spec.app_version,
        shell.as_deref(),
        |key| std::env::var_os(key).is_some_and(|value| !value.is_empty()),
        || utf8_locale(&super::locale_identifier(), locale_exists),
    );
    env.extend(extra);
    #[allow(clippy::needless_update)]
    let mut options = Options {
        shell: Some(Shell::new(program, args)),
        working_directory: Some(spec.cwd),
        drain_on_exit: true,
        env,
        ..Options::default()
    };
    // Each argument reaches the program as it is, quoted as Windows programs read their command
    // line.
    #[cfg(windows)]
    {
        options.escape_args = true;
    }
    #[cfg(unix)]
    let _ = &mut options;
    Spawned::new(tty::new(&options, spec.size, window_id)?)
}

/// The shell to run: the one set in Settings (`custom`), else the account's, else the system's
/// own (SI-01). Windows accounts name no shell: PowerShell is theirs.
pub fn login_shell(custom: Option<&Path>) -> io::Result<PathBuf> {
    resolve_shell(custom, account_shell().as_deref(), is_executable)
}

/// 128 random bits as hex, from the OS's random source.
pub fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if fill_random(&mut bytes).is_err() {
        // Never expected; the time and process still make a token no program can guess at once.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or_default();
        bytes = (nanos ^ (u128::from(std::process::id()) << 64)).to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(unix)]
fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
    use std::io::Read;
    std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(bytes))
}

#[cfg(windows)]
fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    // SAFETY: the buffer outlives the call, which fills exactly it.
    unsafe { BCryptGenRandom(None, bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(io::Error::from)
}

/// The SI-02 variables. `SHELL` names the shell actually run; a UTF-8 locale is added only when
/// the user has set none.
fn shell_env(
    app_version: &str,
    shell: Option<&Path>,
    is_set: impl Fn(&str) -> bool,
    locale: impl FnOnce() -> String,
) -> HashMap<String, String> {
    let mut env = HashMap::from([
        ("TERM".into(), "xterm-256color".into()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "Twominal".into()),
        ("TERM_PROGRAM_VERSION".into(), app_version.into()),
    ]);
    if let Some(shell) = shell {
        env.insert("SHELL".into(), shell.to_string_lossy().into_owned());
    }
    if !["LANG", "LC_ALL", "LC_CTYPE"].into_iter().any(is_set) {
        env.insert("LANG".into(), locale());
    }
    env
}

/// The UTF-8 locale for a macOS locale identifier such as `de_DE`, `zh-Hans_CN` or
/// `en_US@rg=gbzzzz`, if the system has it.
fn utf8_locale(identifier: &str, exists: impl Fn(&str) -> bool) -> String {
    // A region override follows `@`; a script follows the language after `-`.
    let base = identifier.split('@').next().unwrap_or_default();
    let (language, region) = base.split_once('_').unwrap_or((base, ""));
    let language = language.split('-').next().unwrap_or_default();
    let valid = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphabetic());
    if valid(language) && valid(region) {
        let candidate = format!("{language}_{region}.UTF-8");
        if exists(&candidate) {
            return candidate;
        }
    }
    FALLBACK_LOCALE.into()
}

#[cfg(target_os = "macos")]
fn locale_exists(name: &str) -> bool {
    Path::new("/usr/share/locale").join(name).is_dir()
}

/// Linux keeps its locales in an archive: the C library tells whether it has one.
#[cfg(target_os = "linux")]
fn locale_exists(name: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(name) else {
        return false;
    };
    // SAFETY: the name is a valid C string; a locale made is freed at once.
    unsafe {
        let locale = libc::newlocale(libc::LC_CTYPE_MASK, name.as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return false;
        }
        libc::freelocale(locale);
    }
    true
}

/// Windows programs don't read POSIX locales: those that do, such as Git's, bring their own.
#[cfg(windows)]
fn locale_exists(_name: &str) -> bool {
    false
}

/// The user's record in the account database.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub user: String,
    pub home: PathBuf,
    pub shell: PathBuf,
}

/// Looks the current user up in the account database rather than in inherited variables, so
/// the shell is the one set for the account (SI-01).
#[cfg(unix)]
pub fn account() -> Option<Account> {
    let uid = unsafe { libc::getuid() };
    let mut entry: libc::passwd = unsafe { mem::zeroed() };
    let mut result = ptr::null_mut();
    let mut buf = vec![0 as c_char; 4096];
    loop {
        let err =
            unsafe { libc::getpwuid_r(uid, &mut entry, buf.as_mut_ptr(), buf.len(), &mut result) };
        if err == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if err != 0 || result.is_null() {
            return None;
        }
        break;
    }
    let field = |ptr: *const c_char| {
        (!ptr.is_null()).then(|| unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec())
    };
    let path = |bytes: Vec<u8>| PathBuf::from(OsString::from_vec(bytes));
    Some(Account {
        user: String::from_utf8(field(entry.pw_name)?).ok()?,
        home: path(field(entry.pw_dir)?),
        shell: path(field(entry.pw_shell)?),
    })
}

/// The user's home directory.
#[cfg(unix)]
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| account().map(|account| account.home))
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The user's profile folder, `C:\Users\<name>`.
#[cfg(windows)]
pub fn home_dir() -> PathBuf {
    ["USERPROFILE", "HOME"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|home| home.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\"))
}

/// Picks the shell to run: the one set in Settings, else the account's, else zsh. A shell set in
/// Settings that cannot run is an error the user should see, not something to paper over.
fn resolve_shell(
    custom: Option<&Path>,
    account_shell: Option<&Path>,
    is_executable: impl Fn(&Path) -> bool,
) -> io::Result<PathBuf> {
    if let Some(shell) = custom {
        if shell.is_absolute() && is_executable(shell) {
            return Ok(shell.to_owned());
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "The shell {} set in Settings isn’t an executable file.",
                shell.display()
            ),
        ));
    }
    Ok(account_shell
        .filter(|shell| shell.is_absolute() && is_executable(shell))
        .map_or_else(|| PathBuf::from(FALLBACK_SHELL), Path::to_owned))
}

/// The shells the user can choose from when theirs won't start (SPL-09): the account's shell,
/// then the ones listed in `/etc/shells` that can run.
#[cfg(unix)]
pub fn available_shells() -> Vec<PathBuf> {
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let mut shells: Vec<PathBuf> = account_shell().into_iter().collect();
    for shell in parse_shells(&listed, is_executable) {
        if !shells.contains(&shell) {
            shells.push(shell);
        }
    }
    shells
}

/// The shell set for the user's account, if it can run.
#[cfg(unix)]
pub fn account_shell() -> Option<PathBuf> {
    account()
        .map(|account| account.shell)
        .filter(|shell| shell.is_absolute() && is_executable(shell))
}

/// The shells the user can choose from when theirs won't start (SPL-09): PowerShell, Windows
/// PowerShell and Command Prompt, then Git's Unix shell and WSL where installed.
#[cfg(windows)]
pub fn available_shells() -> Vec<PathBuf> {
    let system = windows_dir().join("System32");
    let program_files = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let candidates = [
        on_path("pwsh.exe"),
        Some(system.join(r"WindowsPowerShell\v1.0\powershell.exe")),
        Some(system.join("cmd.exe")),
        Some(program_files.join(r"Git\bin\bash.exe")),
        Some(system.join("wsl.exe")),
    ];
    let mut shells = Vec::new();
    for shell in candidates.into_iter().flatten() {
        if is_executable(&shell) && !shells.contains(&shell) {
            shells.push(shell);
        }
    }
    shells
}

/// The shell a Windows account has: PowerShell, the newest that runs.
#[cfg(windows)]
pub fn account_shell() -> Option<PathBuf> {
    available_shells().into_iter().find(|shell| {
        shell.file_stem().is_some_and(|stem| {
            stem.eq_ignore_ascii_case("pwsh") || stem.eq_ignore_ascii_case("powershell")
        })
    })
}

/// `%SystemRoot%`, where Windows is.
#[cfg(windows)]
fn windows_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// The first `name` in the folders of Twominal's own `PATH`.
#[cfg(windows)]
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

/// The runnable absolute paths in an `/etc/shells` file, in order. `#` starts a comment.
#[cfg(unix)]
fn parse_shells(text: &str, is_executable: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut shells = Vec::new();
    for line in text.lines() {
        let entry = line.split('#').next().unwrap_or_default().trim();
        let path = PathBuf::from(entry);
        if path.is_absolute() && is_executable(&path) && !shells.contains(&path) {
            shells.push(path);
        }
    }
    shells
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Whether `path` is a program Windows runs: a file whose extension says so.
#[cfg(windows)]
fn is_executable(path: &Path) -> bool {
    let runs = path.extension().is_some_and(|ext| {
        ["exe", "com", "bat", "cmd"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    });
    runs && path.is_file()
}

/// Whether the user asked not to see the login banner.
fn hushlogin() -> bool {
    cfg!(unix) && home_dir().join(".hushlogin").exists()
}

/// Runs the shell through `login`, as Terminal does, so the session is registered for `who` and
/// `last` and `.hushlogin` is honoured. A login shell gets an argv[0] of `-<name>`.
#[cfg(target_os = "macos")]
fn login_command(
    user: Option<&str>,
    command: &ShellCommand,
    hushlogin: bool,
) -> (String, Vec<String>) {
    let shell = command.path.to_string_lossy().into_owned();
    let Some(user) = user else {
        let mut args = command.args.clone();
        if command.login {
            args.insert(0, "-l".into());
        }
        return (shell, args);
    };
    let name = command
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| shell.clone());
    let argv0 = if command.login {
        format!("-{name}")
    } else {
        name
    };
    // -f: no password for the user already logged in. -l: keep the working directory and
    // argv[0]. -p: keep the environment. -q: as if `.hushlogin` existed, which `login` itself only
    // looks for in the working directory.
    let flags = if hushlogin { "-qflp" } else { "-flp" };
    // zsh's `exec -a` sets the shell's argv[0]. `login` resets SHELL to the account's shell, so
    // it is set again here. The path, argv[0] and arguments travel as `$0`, `$1` and the rest,
    // so they are never parsed as shell code.
    let script = r#"export SHELL="$0"; exec -a "$1" "$0" "${@[2,-1]}""#;
    let mut args = vec![
        flags.into(),
        user.into(),
        "/bin/zsh".into(),
        "-fc".into(),
        script.into(),
        shell,
        argv0,
    ];
    args.extend(command.args.iter().cloned());
    ("/usr/bin/login".into(), args)
}

/// Linux runs the shell itself, with `-l` for a login shell, as its terminals do.
#[cfg(target_os = "linux")]
fn login_command(
    _user: Option<&str>,
    command: &ShellCommand,
    _hushlogin: bool,
) -> (String, Vec<String>) {
    let mut args = command.args.clone();
    if command.login {
        args.insert(0, "-l".into());
    }
    (command.path.to_string_lossy().into_owned(), args)
}

/// Windows runs the shell itself. Only Unix shells, such as Git's, know `-l`; PowerShell and
/// Command Prompt start as they always do. The program's path is quoted, as it may hold spaces
/// (`C:\Program Files\…`), and its arguments are quoted by alacritty.
#[cfg(windows)]
fn login_command(
    _user: Option<&str>,
    command: &ShellCommand,
    _hushlogin: bool,
) -> (String, Vec<String>) {
    let mut args = command.args.clone();
    let stem = command
        .path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if command.login && matches!(stem.as_str(), "sh" | "bash" | "zsh") {
        args.insert(0, "-l".into());
    }
    (format!("\"{}\"", command.path.display()), args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_env_follows_si_02() {
        let env = shell_env(
            "1.2.3",
            Some(Path::new("/bin/zsh")),
            |_| false,
            || "de_DE.UTF-8".into(),
        );
        assert_eq!(env["TERM"], "xterm-256color");
        assert_eq!(env["COLORTERM"], "truecolor");
        assert_eq!(env["TERM_PROGRAM"], "Twominal");
        assert_eq!(env["TERM_PROGRAM_VERSION"], "1.2.3");
        assert_eq!(env["SHELL"], "/bin/zsh");
        assert_eq!(env["LANG"], "de_DE.UTF-8");
    }

    #[test]
    fn existing_locale_is_kept() {
        let env = shell_env("1.2.3", None, |key| key == "LC_CTYPE", || unreachable!());
        assert!(!env.contains_key("LANG"));
        assert!(
            !env.contains_key("SHELL"),
            "programs keep the inherited SHELL"
        );
    }

    #[test]
    fn locale_follows_language_and_region() {
        let all = |_: &str| true;
        assert_eq!(utf8_locale("de_DE", all), "de_DE.UTF-8");
        assert_eq!(utf8_locale("en_US@rg=gbzzzz", all), "en_US.UTF-8");
        assert_eq!(utf8_locale("zh-Hans_CN", all), "zh_CN.UTF-8");
        assert_eq!(
            utf8_locale("fr_CA", |name| name == "fr_FR.UTF-8"),
            FALLBACK_LOCALE
        );
        assert_eq!(utf8_locale("en", all), FALLBACK_LOCALE);
        assert_eq!(utf8_locale("", all), FALLBACK_LOCALE);
        assert_eq!(utf8_locale("../x_y", all), FALLBACK_LOCALE);
    }

    #[cfg(unix)]
    #[test]
    fn system_locale_exists() {
        assert!(locale_exists(FALLBACK_LOCALE));
    }

    #[cfg(unix)]
    #[test]
    fn shell_comes_from_settings_then_account_then_zsh() {
        let runs = |path: &Path| path != Path::new("/gone");
        let resolve = |custom: Option<&str>, account: Option<&str>| {
            resolve_shell(custom.map(Path::new), account.map(Path::new), runs)
        };
        assert_eq!(
            resolve(Some("/bin/fish"), Some("/bin/bash")).unwrap(),
            Path::new("/bin/fish")
        );
        assert_eq!(
            resolve(None, Some("/bin/bash")).unwrap(),
            Path::new("/bin/bash")
        );
        assert_eq!(
            resolve(None, Some("/gone")).unwrap(),
            Path::new(FALLBACK_SHELL)
        );
        assert_eq!(
            resolve(None, Some("bash")).unwrap(),
            Path::new(FALLBACK_SHELL)
        );
        assert_eq!(resolve(None, None).unwrap(), Path::new(FALLBACK_SHELL));

        let err = resolve(Some("/gone"), Some("/bin/bash")).unwrap_err();
        assert!(err.to_string().contains("/gone"), "{err}");
        assert!(
            resolve(Some("fish"), None).is_err(),
            "relative paths are not searched"
        );
    }

    #[cfg(unix)]
    #[test]
    fn shells_list_skips_comments_relative_paths_and_what_cannot_run() {
        let text = "# List of acceptable shells\n\n/bin/bash\n  /bin/zsh  # default\nfish\n\
                    /gone\n/bin/bash\n";
        let runs = |path: &Path| path != Path::new("/gone");
        assert_eq!(
            parse_shells(text, runs),
            [PathBuf::from("/bin/bash"), PathBuf::from("/bin/zsh")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn available_shells_start_with_the_accounts() {
        let shells = available_shells();
        let account = account_shell().expect("the account's shell runs");
        assert_eq!(shells.first(), Some(&account));
        assert!(
            shells.contains(&PathBuf::from(FALLBACK_SHELL)),
            "{shells:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn executables_are_recognised() {
        assert!(is_executable(Path::new("/bin/sh")));
        assert!(!is_executable(Path::new("/etc/shells")));
        assert!(!is_executable(Path::new("/bin")));
    }

    #[cfg(unix)]
    #[test]
    fn account_matches_the_current_user() {
        let account = account().expect("the current user has an account");
        assert!(account.home.is_absolute());
        assert!(account.shell.is_absolute());
        assert!(!account.user.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn login_wraps_the_shell_like_terminal_does() {
        let shell = |path: &str, login: bool, args: &[&str]| ShellCommand {
            path: PathBuf::from(path),
            login,
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: Vec::new(),
        };
        let script = r#"export SHELL="$0"; exec -a "$1" "$0" "${@[2,-1]}""#;
        let (program, args) =
            login_command(Some("two"), &shell("/opt/my shells/fish", true, &[]), false);
        assert_eq!(program, "/usr/bin/login");
        assert_eq!(
            args,
            [
                "-flp",
                "two",
                "/bin/zsh",
                "-fc",
                script,
                "/opt/my shells/fish",
                "-fish"
            ]
        );
        let (_, args) = login_command(Some("two"), &shell("/bin/zsh", true, &[]), true);
        assert_eq!(args[0], "-qflp");

        // A shell that must not be a login shell keeps its plain name, and gets its arguments.
        let bash = shell("/bin/bash", false, &["--init-file", "/x/y z"]);
        let (_, args) = login_command(Some("two"), &bash, false);
        assert_eq!(args[5..], ["/bin/bash", "bash", "--init-file", "/x/y z"]);

        let (program, args) = login_command(None, &shell("/bin/zsh", true, &[]), false);
        assert_eq!(
            (program.as_str(), args),
            ("/bin/zsh", vec!["-l".to_owned()])
        );
        let (_, args) = login_command(None, &bash, false);
        assert_eq!(args, ["--init-file", "/x/y z"]);
    }

    /// The wrapper itself, run as `login` would run it.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_login_wrapper_passes_argv0_and_arguments_untouched() {
        let shell = ShellCommand {
            path: PathBuf::from("/bin/sh"),
            login: true,
            args: [
                "-c",
                r#"printf '%s|' "$0" "$@""#,
                "zero",
                "a b",
                "$HOME",
                "",
            ]
            .map(String::from)
            .to_vec(),
            env: Vec::new(),
        };
        let (_, args) = login_command(Some("two"), &shell, false);
        let output = std::process::Command::new(&args[2])
            .args(&args[3..])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "zero|a b|$HOME||");
    }

    #[cfg(windows)]
    #[test]
    fn windows_offers_powershell_and_command_prompt() {
        let shells = available_shells();
        assert!(
            shells.iter().any(|shell| shell.ends_with("cmd.exe")),
            "{shells:?}"
        );
        let account = account_shell().expect("every Windows has PowerShell");
        assert!(account.is_absolute());
        assert_eq!(login_shell(None).unwrap(), account);
        assert!(login_shell(Some(Path::new(r"C:\nowhere\shell.exe"))).is_err());
        assert!(is_executable(Path::new(FALLBACK_SHELL)));
        assert!(!is_executable(&home_dir()));
    }

    #[cfg(windows)]
    #[test]
    fn windows_shells_are_quoted_and_only_unix_ones_log_in() {
        let shell = |path: &str| ShellCommand {
            path: PathBuf::from(path),
            login: true,
            args: vec!["-NoLogo".into()],
            env: Vec::new(),
        };
        let (program, args) = login_command(
            None,
            &shell(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            false,
        );
        assert_eq!(program, r#""C:\Program Files\PowerShell\7\pwsh.exe""#);
        assert_eq!(args, ["-NoLogo"]);
        let (_, args) = login_command(None, &shell(r"C:\Program Files\Git\bin\bash.exe"), false);
        assert_eq!(args, ["-l", "-NoLogo"]);
    }

    #[test]
    fn tokens_are_random_hex() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
