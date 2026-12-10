//! Links in the terminal (TERM-11, SEC-06): what a link the session found opens, decided before
//! it is shown, so what is shown is what opens; and what a ⌘-click on it does.

use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

use crate::platform;
use crate::session::FoundLink;
use crate::term_core::links::{self, Target};
use crate::term_core::Span;

/// How long looking up a link's file may take, so a slow file system can't hold up the terminal.
const LINK_TIMEOUT: Duration = Duration::from_millis(200);

/// A link the user can ⌘-click: what opens, the cells to underline, and what opening it does,
/// decided before it is shown so what is shown is what opens (SEC-06).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub target: String,
    pub span: Option<Span>,
    /// It is shown in the Finder rather than opened: an app, or a program that would run.
    pub reveals: bool,
    /// Why it doesn't open, when it doesn't.
    pub refused: Option<String>,
}

/// Decides what a found link opens. URLs open as they are, explicit hyperlinks with a scheme
/// too. A path opens by its absolute path, relative to the session's directory as it is now,
/// when the link is shown, so a change of directory before the click can't change what opens;
/// a path in text must exist to be a link.
pub fn resolve_link(found: FoundLink, cwd: Option<PathBuf>) -> Option<Link> {
    let target = if found.explicit && platform::open::has_scheme(&found.text) {
        found.text
    } else if found.explicit {
        let home = platform::home_dir();
        let path = platform::paths::expand_tilde(&found.text, &home);
        cwd.unwrap_or(home)
            .join(path)
            .to_string_lossy()
            .into_owned()
    } else {
        match links::classify(&found.text)? {
            Target::Url(url) => url,
            Target::Path(path) => {
                let home = platform::home_dir();
                let path = platform::paths::expand_tilde(&path, &home);
                let path = cwd.unwrap_or(home).join(path);
                if !platform::fs::exists(&path) {
                    return None;
                }
                path.to_string_lossy().into_owned()
            }
        }
    };
    Some(Link {
        target,
        span: found.span,
        reveals: false,
        refused: None,
    })
}

/// Resolves a found link and decides what opening it does, before it is shown (SEC-06): for
/// ⌘-hover, ⌘-click and `gx` alike. Files are looked up with a deadline, so a slow file system
/// can't hold up the terminal; past it, there is no link.
pub fn check_link(found: FoundLink, cwd: Option<PathBuf>, home: PathBuf) -> Option<Link> {
    platform::fs::with_deadline(LINK_TIMEOUT, move || {
        let mut link = resolve_link(found, cwd.clone())?;
        let cwd = cwd.unwrap_or_else(|| home.clone());
        match platform::open::classify(&link.target, &cwd, &home) {
            Ok(action) => link.reveals = matches!(action, platform::open::Action::Reveal(_)),
            Err(err) => link.refused = Some(err),
        }
        Some(link)
    })
    .flatten()
}

/// What a ⌘-click does.
#[derive(Debug, PartialEq, Eq)]
pub enum Click {
    Open(String),
    /// The link there isn't the one shown: it is shown instead.
    Show(Box<Link>),
}

/// What a ⌘-click on `link` does, its bubble having shown `shown` (SEC-06): it opens only the
/// target shown, and only one that opens.
pub fn click(link: Link, shown: &str) -> Result<Click, String> {
    if link.target != shown {
        return Ok(Click::Show(Box::new(link)));
    }
    match link.refused {
        Some(refused) => Err(refused),
        None => Ok(Click::Open(link.target)),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn links_open_urls_and_existing_paths_only() {
        let found = |text: &str, explicit| FoundLink {
            explicit,
            text: text.into(),
            span: None,
        };
        let dir = std::env::temp_dir().join(format!("twominal-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), b"").unwrap();
        let target = |text: &str, explicit| {
            resolve_link(found(text, explicit), Some(dir.clone())).map(|link| link.target)
        };
        assert_eq!(
            target("https://example.com", false).as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            target("src/main.rs:12:5", false),
            Some(dir.join("src/main.rs").to_string_lossy().into_owned())
        );
        assert_eq!(target("src/missing.rs", false), None);
        assert_eq!(
            target("x-custom:thing", true).as_deref(),
            Some("x-custom:thing"),
            "explicit links show their real target"
        );
        // An explicit link to a path is absolute once shown, so a change of directory before
        // the click can't change what opens.
        assert_eq!(
            target("src/main.rs", true),
            Some(dir.join("src/main.rs").to_string_lossy().into_owned())
        );

        // What opening does is known before the link is shown (SEC-06).
        let checked = |text: &str, explicit| {
            check_link(found(text, explicit), Some(dir.clone()), dir.clone()).unwrap()
        };
        let link = checked("https://example.com/", true);
        assert_eq!((link.reveals, link.refused), (false, None));
        for refused in ["javascript:alert(1)", "data:text/html,hi", "x-custom:thing"] {
            let link = checked(refused, true);
            assert_eq!(link.target, refused);
            assert!(
                link.refused
                    .as_deref()
                    .is_some_and(|why| why.contains("doesn’t open")),
                "{link:?}"
            );
        }
        // Even with a file of the name there.
        std::fs::write(dir.join("javascript:alert(1)"), b"").unwrap();
        assert!(checked("javascript:alert(1)", true).refused.is_some());
        let link = checked("src/gone.rs", true);
        assert!(link
            .refused
            .is_some_and(|why| why.contains("doesn’t exist")));
        std::fs::write(dir.join("run"), b"").unwrap();
        std::fs::set_permissions(
            dir.join("run"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        assert!(
            checked("run", false).reveals,
            "a program is shown, never run"
        );

        // A click opens only what was shown: a link that changed since is shown instead.
        let link = checked("src/main.rs", true);
        let shown = link.target.clone();
        assert_eq!(click(link.clone(), &shown), Ok(Click::Open(shown.clone())));
        let moved = check_link(
            found("src/main.rs", true),
            Some(dir.join("src")),
            dir.clone(),
        );
        assert_eq!(
            click(moved.clone().unwrap(), &shown),
            Ok(Click::Show(Box::new(moved.unwrap())))
        );
        let refused = checked("javascript:alert(1)", true);
        assert!(click(refused, "javascript:alert(1)").is_err());
    }
}
