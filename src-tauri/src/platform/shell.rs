//! The shell and its environment (SI-01, SI-02).

use std::collections::HashMap;
use std::ffi::{c_char, CStr, OsString};
use std::io;
use std::mem;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::ptr;

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, Options, Pty, Shell};

/// Used when the account names no usable shell. It ships with every supported macOS.
const FALLBACK_SHELL: &str = "/bin/zsh";
/// Used when the user's language and region have no UTF-8 locale on this system.
const FALLBACK_LOCALE: &str = "en_US.UTF-8";

/// What a new pseudo-terminal runs.
pub enum Launch {
    /// The user's login shell, or this shell instead when Settings override it.
    LoginShell(Option<PathBuf>),
    /// A program and its arguments, run as they are.
    #[cfg_attr(not(test), allow(dead_code))]
    Program(String, Vec<String>),
}

/// What a new pseudo-terminal should run, where, and how big.
pub struct PtySpec {
    pub launch: Launch,
    pub cwd: PathBuf,
    pub size: WindowSize,
    pub app_version: String,
}

/// Starts a pseudo-terminal running `spec.launch` with the SI-02 environment.
///
/// `window_id` only feeds alacritty's `ALACRITTY_WINDOW_ID`/`WINDOWID`, which it always sets.
pub fn spawn_pty(spec: PtySpec, window_id: u64) -> io::Result<Pty> {
    let (program, args, shell) = match spec.launch {
        Launch::Program(program, args) => (program, args, None),
        Launch::LoginShell(custom) => {
            let account = account();
            let shell = resolve_shell(
                custom.as_deref(),
                account.as_ref().map(|account| account.shell.as_path()),
                is_executable,
            )?;
            let user = account
                .map(|account| account.user)
                .or_else(|| std::env::var("USER").ok());
            let (program, args) = login_command(user.as_deref(), &shell, hushlogin());
            (program, args, Some(shell))
        }
    };
    let options = Options {
        shell: Some(Shell::new(program, args)),
        working_directory: Some(spec.cwd),
        drain_on_exit: true,
        env: shell_env(
            &spec.app_version,
            shell.as_deref(),
            |key| std::env::var_os(key).is_some_and(|value| !value.is_empty()),
            || utf8_locale(&super::locale_identifier(), locale_exists),
        ),
    };
    tty::new(&options, spec.size, window_id)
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

fn locale_exists(name: &str) -> bool {
    Path::new("/usr/share/locale").join(name).is_dir()
}

/// The user's record in the account database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub user: String,
    pub home: PathBuf,
    pub shell: PathBuf,
}

/// Looks the current user up in the account database rather than in inherited variables, so
/// the shell is the one set for the account (SI-01).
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
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| account().map(|account| account.home))
        .unwrap_or_else(|| PathBuf::from("/"))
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
pub fn account_shell() -> Option<PathBuf> {
    account()
        .map(|account| account.shell)
        .filter(|shell| shell.is_absolute() && is_executable(shell))
}

/// The runnable absolute paths in an `/etc/shells` file, in order. `#` starts a comment.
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

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Whether the user asked not to see the login banner.
fn hushlogin() -> bool {
    home_dir().join(".hushlogin").exists()
}

/// Runs `shell` as a login shell through `login`, as Terminal does, so the session is registered
/// for `who` and `last` and `.hushlogin` is honoured.
#[cfg(target_os = "macos")]
fn login_command(user: Option<&str>, shell: &Path, hushlogin: bool) -> (String, Vec<String>) {
    let shell = shell.to_string_lossy().into_owned();
    let Some(user) = user else {
        return (shell, vec!["-l".into()]);
    };
    // -f: no password for the user already logged in. -l: keep the working directory and
    // argv[0]. -p: keep the environment. -q: as if `.hushlogin` existed, which `login` itself only
    // looks for in the working directory.
    let flags = if hushlogin { "-qflp" } else { "-flp" };
    // zsh's `exec -a` gives the shell an argv[0] of `-<name>`, which makes any shell a login
    // shell. `login` resets SHELL to the account's shell, so it is set again here. The path
    // travels as `$0`, so it is never parsed as shell code.
    let script = r#"export SHELL="$0"; exec -a "-${0:t}" "$0""#;
    (
        "/usr/bin/login".into(),
        vec![
            flags.into(),
            user.into(),
            "/bin/zsh".into(),
            "-fc".into(),
            script.into(),
            shell,
        ],
    )
}

#[cfg(not(target_os = "macos"))]
fn login_command(_user: Option<&str>, shell: &Path, _hushlogin: bool) -> (String, Vec<String>) {
    (shell.to_string_lossy().into_owned(), vec!["-l".into()])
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

    #[test]
    fn system_locale_exists() {
        assert!(locale_exists(FALLBACK_LOCALE));
    }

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

    #[test]
    fn available_shells_start_with_the_accounts() {
        let shells = available_shells();
        let account = account_shell().expect("the account's shell runs");
        assert_eq!(shells.first(), Some(&account));
        assert!(shells.contains(&PathBuf::from("/bin/zsh")), "{shells:?}");
    }

    #[test]
    fn executables_are_recognised() {
        assert!(is_executable(Path::new("/bin/sh")));
        assert!(!is_executable(Path::new("/etc/shells")));
        assert!(!is_executable(Path::new("/bin")));
    }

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
        let (program, args) = login_command(Some("two"), Path::new("/opt/my shells/fish"), false);
        assert_eq!(program, "/usr/bin/login");
        assert_eq!(
            args,
            [
                "-flp",
                "two",
                "/bin/zsh",
                "-fc",
                r#"export SHELL="$0"; exec -a "-${0:t}" "$0""#,
                "/opt/my shells/fish"
            ]
        );
        let (_, args) = login_command(Some("two"), Path::new("/bin/zsh"), true);
        assert_eq!(args[0], "-qflp");

        let (program, args) = login_command(None, Path::new("/bin/zsh"), false);
        assert_eq!(
            (program.as_str(), args),
            ("/bin/zsh", vec!["-l".to_owned()])
        );
    }
}
