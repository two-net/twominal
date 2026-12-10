//! Opening links and file paths with the OS default handler (SI-09).
//!
//! Clicking must never run code: executables, app bundles and other launchers are revealed in
//! the file manager instead of launched, and only web and mail links are handed to other apps.
//! Showing the target before opening and requiring ⌘-click (SEC-06) are up to the caller.

use std::fs;
use std::path::{Path, PathBuf};

use super::paths::expand_tilde;

/// URL schemes handed to the default app.
const URL_SCHEMES: &[&str] = &["http", "https", "mailto", "ftp"];
/// Bundles and files that run code when opened.
#[cfg(target_os = "macos")]
const LAUNCHERS: &[&str] = &["app", "command", "tool", "terminal", "workflow", "fileloc"];
/// Files that run code when opened, executable or not: desktop entries and AppImages.
#[cfg(target_os = "linux")]
const LAUNCHERS: &[&str] = &["desktop", "appimage"];
/// Files that run code, or a program they name, when opened. Windows files have no execute bit:
/// their extension alone says.
#[cfg(target_os = "windows")]
const LAUNCHERS: &[&str] = &[
    "exe",
    "com",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "msi",
    "msp",
    "scr",
    "pif",
    "cpl",
    "lnk",
    "url",
    "hta",
    "jar",
    "reg",
    "appref-ms",
    "msc",
];

/// What opening a target does.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Hand the URL to the default app for its scheme.
    Url(String),
    /// Open the file or folder with its default app.
    Open(PathBuf),
    /// Select it in the file manager rather than run it.
    Reveal(PathBuf),
}

/// Opens a link or path. Relative paths start from `cwd`, the directory of the session the
/// target appeared in.
pub fn open(target: &str, cwd: &Path, home: &Path) -> Result<(), String> {
    let action = classify(target, cwd, home)?;
    if imp::perform(&action) {
        Ok(())
    } else {
        Err(format!("Couldn’t open {target}"))
    }
}

/// Opens a text file in the user's default text editor, as `open -t` does, whatever app its
/// extension would open in.
pub fn open_text_file(path: &Path) -> Result<(), String> {
    if imp::open_text_file(path) {
        Ok(())
    } else {
        Err(format!("Couldn’t open {}.", path.display()))
    }
}

/// Selects a file in the file manager: Finder, Explorer, or the desktop's own.
pub fn reveal(path: &Path) -> Result<(), String> {
    if imp::perform(&Action::Reveal(path.to_owned())) {
        Ok(())
    } else {
        Err(format!("Couldn’t show {}.", path.display()))
    }
}

/// Decides what opening `target`, a link already resolved, should do, without doing it. Any
/// target with a scheme is a link, so one of a scheme it doesn't open, such as `javascript:` or
/// `data:`, is refused rather than taken for a file name (SEC-06).
pub fn classify(target: &str, cwd: &Path, home: &Path) -> Result<Action, String> {
    let target = target.trim();
    if let Some(scheme) = uri_scheme(target) {
        let scheme = scheme.to_ascii_lowercase();
        if scheme == "file" {
            return classify_path(&file_url_path(target)?);
        }
        if URL_SCHEMES.contains(&scheme.as_str()) && url_scheme(target).is_some() {
            return Ok(Action::Url(target.to_owned()));
        }
        return Err(format!("Twominal doesn’t open {scheme}: links."));
    }
    if target.is_empty() {
        return Err("Nothing to open.".into());
    }
    classify_path(&cwd.join(expand_tilde(target, home)))
}

/// Whether `target` starts with a scheme, as a URI does: an explicit hyperlink without one is a
/// path.
pub fn has_scheme(target: &str) -> bool {
    uri_scheme(target).is_some()
}

/// The scheme of any URI, `scheme:…`, as RFC 3986 spells one; a single letter is a drive.
fn uri_scheme(target: &str) -> Option<&str> {
    let (scheme, _) = target.split_once(':')?;
    let valid = scheme.len() > 1
        && scheme.chars().next()?.is_ascii_alphabetic()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some(scheme)
}

/// The scheme of `scheme://…` or `mailto:…`. Anything else, such as `src/main.rs:12`, is a path.
fn url_scheme(target: &str) -> Option<&str> {
    let (scheme, rest) = target.split_once(':')?;
    let valid = scheme.chars().next()?.is_ascii_alphabetic()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    (valid && (rest.starts_with("//") || scheme.eq_ignore_ascii_case("mailto"))).then_some(scheme)
}

/// The local path of a `file:` URL.
fn file_url_path(url: &str) -> Result<PathBuf, String> {
    let rest = &url["file:".len()..];
    let path = match rest.strip_prefix("//") {
        Some(authority_and_path) => {
            let (host, path) = authority_and_path
                .find('/')
                .map_or((authority_and_path, ""), |i| authority_and_path.split_at(i));
            if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
                return Err(format!("{url} is on another computer."));
            }
            path
        }
        None => rest,
    };
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let decoded = percent_decode(path).ok_or_else(|| format!("{url} isn’t a valid file link."))?;
    if !decoded.starts_with('/') {
        return Err(format!("{url} isn’t a valid file link."));
    }
    Ok(PathBuf::from(drive_path(&decoded)))
}

/// A `file:` URL's path as Windows names it: `/C:/x` is `C:/x`. Other systems take it as it is.
fn drive_path(path: &str) -> &str {
    let drive = matches!(path.as_bytes(), [b'/', letter, b':', ..] if letter.is_ascii_alphabetic());
    if cfg!(windows) && drive {
        &path[1..]
    } else {
        path
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn classify_path(path: &Path) -> Result<Action, String> {
    let meta = fs::metadata(path).map_err(|_| format!("{} doesn’t exist.", path.display()))?;
    let launcher = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| LAUNCHERS.iter().any(|l| l.eq_ignore_ascii_case(ext)));
    Ok(if launcher || executable(&meta) {
        Action::Reveal(path.to_owned())
    } else {
        Action::Open(path.to_owned())
    })
}

/// Whether a file runs when opened: any of its execute bits is set.
#[cfg(unix)]
fn executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

/// Windows files have no execute bit: `LAUNCHERS` says by extension which run.
#[cfg(windows)]
fn executable(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSString, NSURL};

    use super::Action;

    pub fn perform(action: &Action) -> bool {
        let workspace = NSWorkspace::sharedWorkspace();
        let file_url = |path: &std::path::Path| {
            NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
        };
        match action {
            Action::Url(url) => NSURL::URLWithString(&NSString::from_str(url))
                .is_some_and(|url| workspace.openURL(&url)),
            Action::Open(path) => workspace.openURL(&file_url(path)),
            Action::Reveal(path) => {
                workspace.activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[
                    file_url(path),
                ]));
                true
            }
        }
    }

    pub fn open_text_file(path: &std::path::Path) -> bool {
        std::process::Command::new("/usr/bin/open")
            .arg("-t")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::path::Path;

    use gio::prelude::*;

    use super::Action;

    /// How long the file manager has to answer before it is taken to be starting up to show
    /// the file: the call is on its way, whether or not this waits.
    const FILE_MANAGER_TIMEOUT_MS: i32 = 500;

    pub fn perform(action: &Action) -> bool {
        match action {
            Action::Url(url) => launch(url),
            Action::Open(path) => launch(&uri(path)),
            Action::Reveal(path) => {
                show_items(path) || path.parent().is_some_and(|folder| launch(&uri(folder)))
            }
        }
    }

    /// Opens the file in the default app for plain text, else in its own.
    pub fn open_text_file(path: &Path) -> bool {
        let file = gio::File::for_path(path);
        gio::AppInfo::default_for_type("text/plain", false).is_some_and(|editor| {
            editor
                .launch(std::slice::from_ref(&file), gio::AppLaunchContext::NONE)
                .is_ok()
        }) || launch(&file.uri())
    }

    fn uri(path: &Path) -> String {
        gio::File::for_path(path).uri().into()
    }

    /// Hands `uri` to its default app.
    fn launch(uri: &str) -> bool {
        gio::AppInfo::launch_default_for_uri(uri, gio::AppLaunchContext::NONE).is_ok()
    }

    /// Asks the file manager to select `path`, by the freedesktop.org file manager interface.
    fn show_items(path: &Path) -> bool {
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
            return false;
        };
        let items = (vec![uri(path)], "").to_variant();
        let reply = bus.call_sync(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1",
            "ShowItems",
            Some(&items),
            None,
            gio::DBusCallFlags::NONE,
            FILE_MANAGER_TIMEOUT_MS,
            gio::Cancellable::NONE,
        );
        match reply {
            Ok(_) => true,
            Err(err) => err.matches(gio::IOErrorEnum::TimedOut),
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use windows::core::{w, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::UI::Shell::{
        AssocQueryStringW, ShellExecuteW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::Action;
    use crate::platform::dialogs::Apartment;

    pub fn perform(action: &Action) -> bool {
        match action {
            Action::Url(url) => shell_open(&HSTRING::from(url.as_str())),
            Action::Open(path) => shell_open(&HSTRING::from(path.as_os_str())),
            Action::Reveal(path) => {
                let path = path.to_string_lossy().replace('/', "\\");
                // Explorer reads its arguments itself: the quotes must be exactly these.
                Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{path}\""))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok()
            }
        }
    }

    /// Opens the file in the program that opens `.txt` files, else in Notepad: a Store app's
    /// program can't be started by its path.
    pub fn open_text_file(path: &Path) -> bool {
        let start = |editor: &str| {
            Command::new(editor)
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
        };
        text_editor().is_some_and(|editor| start(&editor)) || start("notepad.exe")
    }

    /// Opens a file, folder or link as double-clicking it in Explorer would.
    fn shell_open(target: &HSTRING) -> bool {
        // Shell extensions that open a file may need COM.
        let _com = Apartment::enter();
        // SAFETY: the strings outlive the call, which needs no window.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                target,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // Above 32 means it worked; at or below, it is an error code.
        result.0 as isize > 32
    }

    /// The program that opens `.txt` files.
    fn text_editor() -> Option<String> {
        let mut len = 0u32;
        // SAFETY: the first call writes only the length; the second at most `len` units.
        unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_EXECUTABLE,
                w!(".txt"),
                PCWSTR::null(),
                None,
                &mut len,
            )
            .ok()
            .ok()?;
            let mut buf = vec![0u16; len as usize];
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_EXECUTABLE,
                w!(".txt"),
                PCWSTR::null(),
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
            )
            .ok()
            .ok()?;
            let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
            let editor = String::from_utf16_lossy(&buf[..end]);
            (!editor.is_empty()).then_some(editor)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twominal-open-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Demo.app")).unwrap();
        for file in [
            "notes.txt",
            "my file.md",
            "build.command",
            "run",
            "app.desktop",
            "Tool.AppImage",
            "setup.EXE",
            "a.lnk",
            "x.appref-ms",
        ] {
            fs::write(dir.join(file), b"").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    #[test]
    fn web_and_mail_links_are_opened_and_others_refused() {
        let classify = |target| classify(target, Path::new("/"), Path::new("/"));
        for url in [
            "https://example.com/a?b#c",
            "HTTP://x",
            "mailto:me@example.com",
            "ftp://h/f",
        ] {
            assert_eq!(classify(url), Ok(Action::Url(url.into())), "{url}");
        }
        for url in [
            "javascript://alert(1)",
            "x-apple.systempreferences://",
            "vscode://file/x",
            // Whatever a file of the name in the directory, a scheme makes it a link (SEC-06).
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "tel:+15555550100",
            "x-man-page:ls",
            "http:example.com",
        ] {
            assert!(classify(url).unwrap_err().contains("doesn’t open"), "{url}");
        }
        assert!(classify("   ").is_err());
    }

    #[test]
    fn paths_open_but_anything_that_runs_is_revealed() {
        let dir = temp_dir("kinds");
        let classify = |target| classify(target, &dir, Path::new("/"));
        let opens = |name: &str| Ok(Action::Open(dir.join(name)));
        let reveals = |name: &str| Ok(Action::Reveal(dir.join(name)));
        assert_eq!(classify("notes.txt"), opens("notes.txt"));
        assert_eq!(classify("."), opens("."));
        assert!(classify("missing.txt")
            .unwrap_err()
            .contains("doesn’t exist"));

        #[cfg(target_os = "macos")]
        {
            assert_eq!(classify("Demo.app"), reveals("Demo.app"));
            assert_eq!(classify("build.command"), reveals("build.command"));
        }
        #[cfg(unix)]
        assert_eq!(classify("run"), reveals("run"), "executable");
        #[cfg(target_os = "linux")]
        {
            assert_eq!(classify("app.desktop"), reveals("app.desktop"));
            assert_eq!(classify("Tool.AppImage"), reveals("Tool.AppImage"));
        }
        #[cfg(windows)]
        {
            assert_eq!(classify("setup.EXE"), reveals("setup.EXE"));
            assert_eq!(classify("a.lnk"), reveals("a.lnk"));
            assert_eq!(classify("x.appref-ms"), reveals("x.appref-ms"));
            assert_eq!(classify("run"), opens("run"), "no extension runs nothing");
        }
        #[cfg(not(windows))]
        assert_eq!(classify("setup.EXE"), opens("setup.EXE"));
    }

    #[test]
    fn paths_expand_tilde_and_ignore_cwd_when_absolute() {
        let dir = temp_dir("tilde");
        let notes = dir.join("notes.txt");
        assert_eq!(
            classify("~/notes.txt", Path::new("/"), &dir),
            Ok(Action::Open(notes.clone()))
        );
        assert_eq!(
            classify(
                notes.to_str().unwrap(),
                Path::new("/nowhere"),
                Path::new("/")
            ),
            Ok(Action::Open(notes))
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_links_are_decoded_and_must_be_local() {
        let dir = temp_dir("file-links");
        let url = format!("file://{}/my%20file.md", dir.display());
        assert_eq!(
            classify(&url, Path::new("/"), Path::new("/")),
            Ok(Action::Open(dir.join("my file.md")))
        );
        let local = format!("file://localhost{}/run", dir.display());
        assert_eq!(
            classify(&local, Path::new("/"), Path::new("/")),
            Ok(Action::Reveal(dir.join("run")))
        );
        assert!(classify("file://server/share/x", Path::new("/"), Path::new("/")).is_err());
        assert!(classify("file:///bad%zz", Path::new("/"), Path::new("/")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn file_links_name_a_drive_and_must_be_local() {
        let dir = temp_dir("file-links");
        let slashed = dir.to_string_lossy().replace('\\', "/");
        let url = format!("file:///{slashed}/my%20file.md");
        let Ok(Action::Open(path)) = classify(&url, Path::new("/"), Path::new("/")) else {
            panic!("{url} should open");
        };
        assert_eq!(
            fs::canonicalize(path).ok(),
            fs::canonicalize(dir.join("my file.md")).ok()
        );
        assert!(classify("file://server/share/x", Path::new("/"), Path::new("/")).is_err());
    }

    #[test]
    fn a_file_link_names_a_drive_on_windows_alone() {
        let drive = if cfg!(windows) { "C:/x" } else { "/C:/x" };
        assert_eq!(drive_path("/C:/x"), drive);
        assert_eq!(drive_path("/tmp/x"), "/tmp/x");
        assert_eq!(drive_path("/1:/x"), "/1:/x");
    }

    #[test]
    fn paths_with_colons_are_not_links() {
        assert_eq!(url_scheme("src/main.rs:12"), None);
        assert_eq!(url_scheme("main.rs:12"), None);
        assert_eq!(url_scheme("C:/x"), None);
        assert_eq!(url_scheme("https://x"), Some("https"));
        assert!(has_scheme("javascript:alert(1)") && has_scheme("file:/x"));
        assert!(!has_scheme("/tmp/a:b") && !has_scheme("src/x.rs") && !has_scheme("C:/x"));
    }
}
