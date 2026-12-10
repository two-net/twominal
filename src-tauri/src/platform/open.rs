//! Opening links and file paths with the OS default handler (SI-09).
//!
//! Clicking must never run code: executables and app bundles are revealed in Finder instead of
//! launched, and only web and mail links are handed to other apps. Showing the target before
//! opening and requiring ⌘-click (SEC-06) are up to the caller.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::paths::expand_tilde;

/// URL schemes handed to the default app.
const URL_SCHEMES: &[&str] = &["http", "https", "mailto", "ftp"];
/// Bundles and files that run code when opened.
const LAUNCHERS: &[&str] = &["app", "command", "tool", "terminal", "workflow", "fileloc"];

/// What opening a target does.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Hand the URL to the default app for its scheme.
    Url(String),
    /// Open the file or folder with its default app.
    Open(PathBuf),
    /// Select it in Finder rather than run it.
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
    let opened = std::process::Command::new("/usr/bin/open")
        .arg("-t")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if opened {
        Ok(())
    } else {
        Err(format!("Couldn’t open {}.", path.display()))
    }
}

/// Selects a file in Finder.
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
    Ok(PathBuf::from(decoded))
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
    let executable = meta.is_file() && meta.permissions().mode() & 0o111 != 0;
    Ok(if launcher || executable {
        Action::Reveal(path.to_owned())
    } else {
        Action::Open(path.to_owned())
    })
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
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn perform(_action: &super::Action) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twominal-open-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Demo.app")).unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        fs::write(dir.join("my file.md"), b"").unwrap();
        fs::write(dir.join("build.command"), b"").unwrap();
        fs::write(dir.join("run"), b"").unwrap();
        fs::set_permissions(dir.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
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
        assert_eq!(
            classify("notes.txt"),
            Ok(Action::Open(dir.join("notes.txt")))
        );
        assert_eq!(classify("."), Ok(Action::Open(dir.join("."))));
        assert_eq!(
            classify("Demo.app"),
            Ok(Action::Reveal(dir.join("Demo.app")))
        );
        assert_eq!(
            classify("build.command"),
            Ok(Action::Reveal(dir.join("build.command")))
        );
        assert_eq!(classify("run"), Ok(Action::Reveal(dir.join("run"))));
        assert!(classify("missing.txt")
            .unwrap_err()
            .contains("doesn’t exist"));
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
