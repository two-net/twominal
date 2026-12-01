//! Completion candidates, as far as autosuggestions need them (SCL-10). For the word in command
//! position, the candidates are command names from the shell's `PATH`. For any other word, they
//! are files and directories. When no history entry fits, the line is completed as Tab will
//! complete it (SCL-31): with the one candidate, or with what all the candidates share. Tab
//! completion itself is still to come (#11).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use super::history::resolve;
use crate::platform::fs::{list_dir, list_dir_blocking, with_deadline, Kind};
use crate::shell::words::words;

/// Directories with more entries than this give no candidates, since the ones read might not
/// be all that match.
const MAX_ENTRIES: usize = 10_000;
/// Characters a shell treats specially, escaped with a backslash in a completed name.
const SPECIAL: &str = "'\"\\$`&|;<>()*?[]{}!#~^";

/// The executables in each directory of `PATH`, read again only when a directory changes.
/// Clones share them.
#[derive(Clone, Default)]
pub struct Commands(Arc<Mutex<HashMap<PathBuf, Cached>>>);

struct Cached {
    modified: SystemTime,
    names: Arc<[String]>,
}

impl Commands {
    /// The executables in the directories of `path_env` whose names start with `prefix`,
    /// sorted, each once. `None` if they were not all read within `timeout`; a slow directory
    /// is still cached once read, for the next keystroke (SCL-09).
    fn starting_with(
        &self,
        path_env: &str,
        prefix: &str,
        timeout: Duration,
    ) -> Option<Vec<String>> {
        let commands = self.clone();
        let (path_env, prefix) = (path_env.to_owned(), prefix.to_owned());
        with_deadline(timeout, move || {
            let mut seen = HashSet::new();
            let mut found = BTreeSet::new();
            for dir in std::env::split_paths(&path_env) {
                // Relative entries depend on the shell's directory; they are left out.
                if !dir.is_absolute() || !seen.insert(dir.clone()) {
                    continue;
                }
                let names = commands.names(&dir);
                found.extend(
                    names
                        .iter()
                        .filter(|name| name.starts_with(&prefix))
                        .cloned(),
                );
            }
            found.into_iter().collect()
        })
    }

    /// The executables in `dir`, from the cache while `dir` is unchanged.
    fn names(&self, dir: &Path) -> Arc<[String]> {
        let Ok(modified) = std::fs::metadata(dir).and_then(|meta| meta.modified()) else {
            return Arc::from([]);
        };
        if let Some(cached) = self.0.lock().unwrap().get(dir) {
            if cached.modified == modified {
                return cached.names.clone();
            }
        }
        let names: Arc<[String]> = match list_dir_blocking(dir, MAX_ENTRIES) {
            Ok(listing) => listing
                .entries
                .into_iter()
                .filter(|entry| entry.kind == Kind::File && entry.executable)
                .map(|entry| entry.name)
                .collect(),
            Err(_) => Arc::from([]),
        };
        let cached = Cached {
            modified,
            names: names.clone(),
        };
        self.0.lock().unwrap().insert(dir.to_owned(), cached);
        names
    }
}

/// `line` with its last word completed, or `None`. That word must end the line and hold no
/// quotes or expansions. A command name is looked up in `path_env`; anything else in the
/// directory the word names, from `cwd`. Hidden files count only when the word's last part
/// starts with a dot.
pub fn complete(
    line: &str,
    cwd: &Path,
    home: &Path,
    path_env: Option<&str>,
    commands: &Commands,
    timeout: Duration,
) -> Option<String> {
    let word = words(line).pop().filter(|word| word.end == line.len())?;
    if word.quoted || word.expands || word.text.is_empty() {
        return None;
    }
    let typed = word.text.as_str();
    let (base, candidates): (&str, Vec<(String, bool)>) = if word.command && !typed.contains('/') {
        let names = commands.starting_with(path_env?, typed, timeout)?;
        (typed, names.into_iter().map(|name| (name, false)).collect())
    } else {
        let (dir, base) = match typed.rfind('/') {
            Some(slash) => typed.split_at(slash + 1),
            None => ("", typed),
        };
        let listing = list_dir(resolve(dir, cwd, home), MAX_ENTRIES, timeout).ok()?;
        if listing.truncated {
            return None;
        }
        let hidden = base.starts_with('.');
        let candidates = listing
            .entries
            .into_iter()
            .filter(|entry| {
                entry.name.starts_with(base) && (hidden || !entry.name.starts_with('.'))
            })
            .map(|entry| (entry.name, entry.kind == Kind::Dir))
            .collect();
        (base, candidates)
    };
    let rest = extension(base, &candidates)?;
    Some(format!("{line}{}", escape(&rest)))
}

/// What completing `base` adds to it, given the candidates that start with it and whether each
/// is a directory: the rest of the one candidate, with `/` after a directory, or what all of
/// them share beyond `base`.
fn extension(base: &str, candidates: &[(String, bool)]) -> Option<String> {
    let rest = match candidates {
        [] => return None,
        [(name, dir)] => format!("{}{}", &name[base.len()..], if *dir { "/" } else { "" }),
        [(first, _), others @ ..] => {
            let common = others.iter().fold(first.as_str(), |common, (name, _)| {
                shared_prefix(common, name)
            });
            common[base.len()..].to_owned()
        }
    };
    // A name with a newline or other control character cannot be typed as text.
    (!rest.is_empty() && !rest.chars().any(char::is_control)).then_some(rest)
}

/// The longest start `a` and `b` share, in whole characters.
fn shared_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let len = a
        .char_indices()
        .zip(b.chars())
        .take_while(|((_, x), y)| x == y)
        .last()
        .map_or(0, |((at, c), _)| at + c.len_utf8());
    &a[..len]
}

/// `text` with the characters the shell would treat specially escaped.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() || SPECIAL.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-completion-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file(path: PathBuf, mode: u32) {
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn commands_come_from_the_executables_on_path() {
        let dir = temp_dir("commands");
        let (a, b) = (dir.join("a"), dir.join("b"));
        fs::create_dir_all(a.join("gitdir")).unwrap();
        fs::create_dir_all(&b).unwrap();
        file(a.join("gitk"), 0o755);
        file(a.join("git-lfs"), 0o755);
        file(a.join("gitnotes"), 0o644);
        file(b.join("git"), 0o755);
        file(b.join("gitk"), 0o755);
        let path_env = format!("{}:{}:relative:{}", a.display(), b.display(), a.display());
        let commands = Commands::default();
        let complete = |line: &str| complete(line, &dir, &dir, Some(&path_env), &commands, TIMEOUT);
        assert_eq!(complete("gi").as_deref(), Some("git"));
        assert_eq!(complete("FOO=1 git-").as_deref(), Some("FOO=1 git-lfs"));
        assert_eq!(complete("ls | gitk"), None, "typed in full");
        assert_eq!(complete("gitn"), None, "not executable");
        assert_eq!(complete("gitx"), None);
        // A directory that changes is read again.
        file(a.join("gitxyz"), 0o755);
        assert_eq!(complete("gitx").as_deref(), Some("gitxyz"));
        // Without the shell's PATH, there are no commands to offer.
        assert_eq!(
            super::complete("gi", &dir, &dir, None, &commands, TIMEOUT),
            None
        );
    }

    #[test]
    fn arguments_complete_from_the_directory() {
        let dir = temp_dir("files");
        fs::create_dir_all(dir.join("src")).unwrap();
        for name in ["main.rs", "make.sh", ".hidden", "my file.txt", "src/lib.rs"] {
            file(dir.join(name), 0o644);
        }
        let commands = Commands::default();
        let complete = |line: &str| complete(line, &dir, &dir, None, &commands, TIMEOUT);
        assert_eq!(complete("cat sr").as_deref(), Some("cat src/"));
        assert_eq!(complete("cat src").as_deref(), Some("cat src/"));
        assert_eq!(complete("cat src/").as_deref(), Some("cat src/lib.rs"));
        assert_eq!(complete("cat mai").as_deref(), Some("cat main.rs"));
        assert_eq!(
            complete("cat ma"),
            None,
            "nothing shared beyond what was typed"
        );
        assert_eq!(complete("cat my").as_deref(), Some(r"cat my\ file.txt"));
        assert_eq!(complete("cat .h").as_deref(), Some("cat .hidden"));
        assert_eq!(complete("cat ~/sr").as_deref(), Some("cat ~/src/"));
        assert_eq!(complete("./mai").as_deref(), Some("./main.rs"));
        let absolute = format!("cat {}/mai", dir.display());
        assert_eq!(complete(&absolute), Some(format!("{absolute}n.rs")));
        for line in ["cat 'sr", "cat $HO", "cat sr*", "cat ", "cat sr && "] {
            assert_eq!(complete(line), None, "{line:?}");
        }
    }

    #[test]
    fn shared_prefixes_keep_whole_characters() {
        assert_eq!(shared_prefix("café", "cafè"), "caf");
        assert_eq!(shared_prefix("ab", "abc"), "ab");
        assert_eq!(escape("a b'c(d)~/"), r"a\ b\'c\(d\)\~/");
    }
}
