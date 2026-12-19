//! The git branch a directory is on, for its title (UI-03). Read from the repository's files, so
//! `git` is never started: a title is brought up to date every second, and the stand-in macOS
//! ships without developer tools would ask to install them.

use std::path::Path;

use crate::platform::fs::read_small;

/// Larger files are not git's `HEAD`, nor its link to a repository kept elsewhere.
const MAX_FILE: u64 = 4096;
/// How much of a commit's hash stands for it, as `git` shortens it.
const SHORT_HASH: usize = 7;

/// The branch of the repository `dir` is in, or the start of the commit's hash when it is on
/// none. This reads files, which may be on a slow file system.
pub fn branch(dir: &Path) -> Option<String> {
    parse_head(&dir.ancestors().find_map(read_head)?)
}

/// The `HEAD` of the repository whose working tree is at `dir`. In a linked worktree or a
/// submodule, `.git` is a file that names the directory kept elsewhere.
fn read_head(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    let git = match read_small(&git, MAX_FILE) {
        Some(link) => dir.join(link.strip_prefix("gitdir:")?.trim()),
        None => git,
    };
    read_small(&git.join("HEAD"), MAX_FILE)
}

fn parse_head(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(name) = head.strip_prefix("ref:") {
        let name = name.trim();
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        // What `HEAD` holds in a repository that keeps its refs in tables, not files.
        return (!name.is_empty() && name != ".invalid").then(|| name.to_owned());
    }
    (head.len() >= 40 && head.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| head[..SHORT_HASH].to_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    const HASH: &str = "6109d1e0c2f4b6a8d0e1f2a3b4c5d6e7f8091a2b";

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("twominal-branch-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn a_directory_anywhere_in_a_repository_has_its_branch() {
        let dir = temp_dir("repository");
        write(dir.join(".git/HEAD"), "ref: refs/heads/fix/tabs\n");
        fs::create_dir_all(dir.join("src/js")).unwrap();
        assert_eq!(branch(&dir).as_deref(), Some("fix/tabs"));
        assert_eq!(branch(&dir.join("src/js")).as_deref(), Some("fix/tabs"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn outside_a_repository_there_is_none() {
        let dir = temp_dir("none");
        assert_eq!(branch(&dir), None);
        assert_eq!(branch(&dir.join("gone")), None);
        // Not a repository, whatever its name.
        fs::create_dir(dir.join(".git")).unwrap();
        assert_eq!(branch(&dir), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn worktrees_and_submodules_have_their_own() {
        let dir = temp_dir("links");
        write(dir.join("repo/.git/HEAD"), "ref: refs/heads/main\n");
        let linked = dir.join("repo/.git/worktrees/side");
        write(linked.join("HEAD"), "ref: refs/heads/side\n");
        write(
            dir.join("side/.git"),
            &format!("gitdir: {}\n", linked.display()),
        );
        write(
            dir.join("repo/.git/modules/sub/HEAD"),
            "ref: refs/heads/sub\n",
        );
        write(dir.join("repo/sub/.git"), "gitdir: ../.git/modules/sub\n");
        assert_eq!(branch(&dir.join("side")).as_deref(), Some("side"));
        assert_eq!(branch(&dir.join("repo/sub")).as_deref(), Some("sub"));
        assert_eq!(branch(&dir.join("repo")).as_deref(), Some("main"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_commit_on_no_branch_shows_the_start_of_its_hash() {
        assert_eq!(parse_head(&format!("{HASH}\n")).as_deref(), Some("6109d1e"));
    }

    #[test]
    fn a_head_that_names_nothing_shows_nothing() {
        for head in ["", "ref: ", "ref: refs/heads/.invalid\n", "6109d1e", "héad"] {
            assert_eq!(parse_head(head), None, "{head:?}");
        }
    }
}
