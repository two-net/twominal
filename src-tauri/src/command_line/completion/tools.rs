//! Arguments of common tools (SCL-30): git's branches, tags and remotes, the hosts of the user's
//! ssh configuration, and the targets of a Makefile. Each is read with a time limit (SCL-09).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::platform::paths::expand_tilde;
use crate::platform::process::output_with_timeout;

/// Files larger than this are not read for hosts or targets.
const MAX_FILE: u64 = 1 << 20;
/// How deep ssh's `Include`s are followed.
const MAX_INCLUDE_DEPTH: usize = 8;

/// A git ref, by its short name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRef {
    pub name: String,
    pub description: &'static str,
}

/// The repository's branches, then remote branches, then tags, as `git` at `git` lists them
/// in `dir`. Nothing outside a repository: `git` is not even started there, so the stand-in
/// macOS ships without developer tools never asks to install them.
pub fn git_refs(git: &Path, dir: &Path, path_env: Option<&str>, timeout: Duration) -> Vec<GitRef> {
    let Some(out) = run_git(
        git,
        dir,
        path_env,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
        timeout,
    ) else {
        return Vec::new();
    };
    let mut refs = Vec::new();
    for prefix in ["refs/heads/", "refs/remotes/", "refs/tags/"] {
        for line in out.lines() {
            let Some(name) = line.strip_prefix(prefix) else {
                continue;
            };
            // A remote's HEAD only points at one of its branches.
            if prefix == "refs/remotes/" && name.ends_with("/HEAD") {
                continue;
            }
            let description = match prefix {
                "refs/heads/" => "Branch",
                "refs/remotes/" => "Remote branch",
                _ => "Tag",
            };
            refs.push(GitRef {
                name: name.to_owned(),
                description,
            });
        }
    }
    refs
}

/// The repository's remotes.
pub fn git_remotes(
    git: &Path,
    dir: &Path,
    path_env: Option<&str>,
    timeout: Duration,
) -> Vec<String> {
    run_git(git, dir, path_env, &["remote"], timeout)
        .map(|out| out.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn run_git(
    git: &Path,
    dir: &Path,
    path_env: Option<&str>,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    if !in_repository(dir) {
        return None;
    }
    let mut command = Command::new(git);
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(path) = path_env {
        command.env("PATH", path);
    }
    let out = output_with_timeout(command, timeout).ok()?;
    String::from_utf8(out).ok()
}

/// Whether `dir` is in a git repository's working tree.
fn in_repository(dir: &Path) -> bool {
    dir.ancestors().any(|dir| dir.join(".git").exists())
}

/// The hosts named in the user's ssh configuration, each with the `HostName` it stands for, if
/// it gives one. Patterns, such as `*.example.com` or `!bastion`, are not hosts to connect to.
pub fn ssh_hosts(home: &Path) -> Vec<(String, Option<String>)> {
    let mut hosts = Vec::new();
    let mut seen = HashSet::new();
    read_ssh_config(&home.join(".ssh/config"), home, 0, &mut hosts, &mut seen);
    hosts
}

fn read_ssh_config(
    path: &Path,
    home: &Path,
    depth: usize,
    hosts: &mut Vec<(String, Option<String>)>,
    seen: &mut HashSet<String>,
) {
    let Some(text) = read_small(path) else { return };
    // The hosts the block being read declared.
    let mut block: Vec<usize> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or((line, ""));
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        match key.to_ascii_lowercase().as_str() {
            "host" => {
                block.clear();
                for name in value.split_whitespace().map(|name| name.trim_matches('"')) {
                    if name.is_empty() || name.contains(['*', '?', '!']) {
                        continue;
                    }
                    if seen.insert(name.to_owned()) {
                        hosts.push((name.to_owned(), None));
                        block.push(hosts.len() - 1);
                    }
                }
            }
            "match" => block.clear(),
            "hostname" => {
                for &host in &block {
                    hosts[host]
                        .1
                        .get_or_insert_with(|| value.trim_matches('"').to_owned());
                }
            }
            "include" if depth < MAX_INCLUDE_DEPTH => {
                for pattern in value.split_whitespace().map(|p| p.trim_matches('"')) {
                    for file in include_files(pattern, home) {
                        read_ssh_config(&file, home, depth + 1, hosts, seen);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The files an `Include` names: relative to `~/.ssh`, with `*` and `?` in the file name.
fn include_files(pattern: &str, home: &Path) -> Vec<PathBuf> {
    let path = home.join(".ssh").join(expand_tilde(pattern, home));
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|file| wildcard(name, file))
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

/// Whether `text` matches `pattern`, where `*` stands for any run of characters and `?` for one.
fn wildcard(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    // The pattern positions that match the text so far.
    let mut states = vec![false; pattern.len() + 1];
    states[0] = true;
    let close = |states: &mut Vec<bool>| {
        for i in 0..pattern.len() {
            if states[i] && pattern[i] == '*' {
                states[i + 1] = true;
            }
        }
    };
    close(&mut states);
    for &c in &text {
        let mut next = vec![false; pattern.len() + 1];
        for i in 0..pattern.len() {
            if !states[i] {
                continue;
            }
            match pattern[i] {
                '*' => next[i] = true,
                '?' => next[i + 1] = true,
                p if p == c => next[i + 1] = true,
                _ => {}
            }
        }
        close(&mut next);
        states = next;
    }
    states[pattern.len()]
}

/// The Makefile make would read in `dir`, or `file` there when `-f` names one.
pub fn makefile(dir: &Path, file: Option<&str>, home: &Path) -> Option<PathBuf> {
    match file {
        Some(file) => Some(dir.join(expand_tilde(file, home))),
        None => ["GNUmakefile", "makefile", "Makefile"]
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file()),
    }
}

/// The targets a Makefile's rules name, in order, each with the `## comment` that follows its
/// rule, if any. Pattern rules, targets made of variables, and special targets such as
/// `.PHONY` are left out.
pub fn make_targets(path: &Path) -> Vec<(String, Option<String>)> {
    let Some(text) = read_small(path) else {
        return Vec::new();
    };
    let mut targets: Vec<(String, Option<String>)> = Vec::new();
    let mut continued = false;
    let mut defining = false;
    for line in text.lines() {
        let was_continued = std::mem::replace(&mut continued, line.ends_with('\\'));
        // A variable's text between `define` and `endef`.
        let directive = line.split_whitespace().next();
        if defining {
            defining = directive != Some("endef");
            continue;
        }
        if directive == Some("define") {
            defining = true;
            continue;
        }
        // Recipes, continuations, comments and directives indented under a conditional.
        if was_continued || line.starts_with([' ', '\t', '#']) {
            continue;
        }
        let Some(colon) = line.find(':') else {
            continue;
        };
        let (names, rest) = (&line[..colon], &line[colon + 1..]);
        // An assignment, `:=` or `::=`, or one with a colon in its value.
        if names.contains('=') || rest.starts_with('=') || rest.starts_with(":=") {
            continue;
        }
        let comment = rest
            .split_once("##")
            .map(|(_, comment)| comment.trim().to_owned())
            .filter(|comment| !comment.is_empty());
        for name in names.split_whitespace() {
            if name.starts_with('.') || name.contains(['%', '$']) {
                continue;
            }
            if !targets.iter().any(|(known, _)| known == name) {
                targets.push((name.to_owned(), comment.clone()));
            }
        }
    }
    targets
}

fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-tools-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ssh_hosts_come_from_the_config_and_its_includes() {
        let home = temp_dir("ssh");
        fs::create_dir_all(home.join(".ssh/config.d")).unwrap();
        fs::write(
            home.join(".ssh/config"),
            "# hosts\nInclude config.d/*.conf\nHost web web2 *.internal !bastion\n  HostName web.example.com\n\
             Host=db\n  hostname = 10.0.0.5\nMatch host x\n  HostName ignored\nHost \"quoted\"\n",
        )
        .unwrap();
        fs::write(
            home.join(".ssh/config.d/work.conf"),
            "Host work\n  HostName work.example\n",
        )
        .unwrap();
        fs::write(home.join(".ssh/config.d/skip.txt"), "Host skipped\n").unwrap();
        assert_eq!(
            ssh_hosts(&home),
            [
                ("work".to_owned(), Some("work.example".to_owned())),
                ("web".to_owned(), Some("web.example.com".to_owned())),
                ("web2".to_owned(), Some("web.example.com".to_owned())),
                ("db".to_owned(), Some("10.0.0.5".to_owned())),
                ("quoted".to_owned(), None),
            ]
        );
        assert!(ssh_hosts(&home.join("nowhere")).is_empty());
    }

    #[test]
    fn wildcards_match_names() {
        assert!(wildcard("*.conf", "work.conf") && wildcard("a?c", "abc") && wildcard("*", ""));
        assert!(!wildcard("*.conf", "work.txt") && !wildcard("a?c", "ac"));
        assert!(wildcard("*a*b", "xxaxxb") && !wildcard("*a*b", "xxbxa"));
    }

    #[test]
    fn make_targets_are_the_names_of_rules() {
        let dir = temp_dir("make");
        fs::write(
            dir.join("Makefile"),
            "CC := cc\nFLAGS = a:b\n.PHONY: all test\nall: build ## Build everything\n\n\
             build test: deps\n\t@echo $@: done\n%.o: %.c\n$(OUT): x\nclean::\n\trm -f x\n\
             define LONG\nnot: a target\nendef\nlong \\\n  continued: x\ninstall:## Install it\n",
        )
        .unwrap();
        let path = makefile(&dir, None, &dir).unwrap();
        let names: Vec<_> = make_targets(&path);
        assert_eq!(
            names,
            [
                ("all".to_owned(), Some("Build everything".to_owned())),
                ("build".to_owned(), None),
                ("test".to_owned(), None),
                ("clean".to_owned(), None),
                ("install".to_owned(), Some("Install it".to_owned())),
            ]
        );
        assert_eq!(
            makefile(&dir, Some("other.mk"), &dir),
            Some(dir.join("other.mk"))
        );
        assert_eq!(makefile(&dir.join("none"), None, &dir), None);
    }

    #[test]
    fn git_lists_branches_tags_and_remotes() {
        let Some(git) = [
            "/opt/homebrew/bin/git",
            "/usr/local/bin/git",
            "/usr/bin/git",
        ]
        .iter()
        .map(PathBuf::from)
        .find(|git| {
            git.is_file()
                && Command::new(git)
                    .arg("--version")
                    .output()
                    .is_ok_and(|out| out.status.success())
        }) else {
            eprintln!("skipped: no working git");
            return;
        };
        let dir = temp_dir("git");
        let git_in = |args: &[&str]| {
            let status = Command::new(&git)
                .arg("-C")
                .arg(&dir)
                .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap()
                .status;
            assert!(status.success(), "git {args:?}");
        };
        git_in(&["init", "-q", "-b", "main"]);
        git_in(&["commit", "-q", "--allow-empty", "-m", "first"]);
        git_in(&["branch", "feature"]);
        git_in(&["tag", "v1"]);
        git_in(&["remote", "add", "origin", "https://example.com/repo.git"]);
        git_in(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_in(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        let timeout = Duration::from_secs(10);
        let refs = git_refs(&git, &dir.join(".git/.."), None, timeout);
        let names: Vec<_> = refs
            .iter()
            .map(|r| (r.name.as_str(), r.description))
            .collect();
        assert_eq!(
            names,
            [
                ("feature", "Branch"),
                ("main", "Branch"),
                ("origin/main", "Remote branch"),
                ("v1", "Tag"),
            ]
        );
        assert_eq!(git_remotes(&git, &dir, None, timeout), ["origin"]);
        // Outside a repository git is not run at all.
        assert!(git_refs(&git, &std::env::temp_dir(), None, timeout).is_empty());
    }
}
