//! Twominal's own completion definitions (SCL-33, A-03): what the arguments of common commands
//! are, git's subcommands, and the options of shell builtins, whose manual page is one page for
//! all of them. Everything else comes from the files, the shell and the manual pages.

/// What a command's arguments are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Args {
    Files,
    Directories,
    /// Names of commands, as for `man` and `which`.
    Commands,
    /// Names of variables, without the `$`, as for `export` and `unset`.
    Variables,
    /// ssh hosts, then anything.
    Hosts,
    /// ssh hosts followed by `:`, or local files, as for `scp`.
    RemoteFiles,
    /// make targets.
    Targets,
    Git,
}

pub fn arguments(command: &str) -> Args {
    match command {
        "cd" | "pushd" | "rmdir" => Args::Directories,
        "man" | "which" | "type" | "whence" | "where" | "whatis" => Args::Commands,
        "export" | "unset" | "readonly" => Args::Variables,
        "ssh" | "sftp" | "mosh" | "ssh-copy-id" | "autossh" => Args::Hosts,
        "scp" | "rsync" => Args::RemoteFiles,
        "make" | "gmake" => Args::Targets,
        "git" => Args::Git,
        _ => Args::Files,
    }
}

/// Commands that run the command after them, with the letters of their options that take the
/// next word as a value. Assignments such as `FOO=1` may come before that command too.
pub fn precommand(command: &str) -> Option<&'static str> {
    Some(match command {
        "sudo" => "CDghpRrTtUu",
        "env" => "CPSu",
        "nice" => "n",
        "xargs" => "EILJnPRSs",
        "caffeinate" => "tw",
        "nohup" | "time" | "command" | "builtin" | "exec" | "noglob" | "nocorrect" => "",
        _ => return None,
    })
}

/// The options of `option` that take the next word as a value, for commands whose positional
/// arguments Twominal completes: ssh's and make's.
pub fn takes_value(command: &str, option: &str) -> bool {
    let letters = match command {
        "ssh" | "autossh" => "BbcDEeFIiJLlmOoPpQRSWw",
        "sftp" => "BbcDFiJloPRS",
        "scp" => "cDFiJloPpSX",
        "mosh" => "p",
        "ssh-copy-id" => "Fifopt",
        "make" | "gmake" => "CfIjloW",
        _ => return false,
    };
    let mut chars = option.chars();
    chars.next() == Some('-')
        && chars
            .next()
            .is_some_and(|c| letters.contains(c) && chars.next().is_none())
}

/// Built-in option definitions: each option's spellings and what it does.
pub type Options = &'static [(&'static [&'static str], &'static str)];

/// Options of builtins that zsh and bash share. Their manual page is the one page for all
/// builtins, which documents none of them.
pub fn options(command: &str) -> Option<Options> {
    Some(match command {
        "cd" | "pushd" => &[
            (&["-L"], "Follow symbolic links (the default)"),
            (
                &["-P"],
                "Use the physical directory, resolving symbolic links",
            ),
        ],
        "echo" => &[
            (&["-n"], "Do not print the trailing newline"),
            (&["-e"], "Interpret backslash escapes"),
            (&["-E"], "Do not interpret backslash escapes"),
        ],
        "export" => &[(&["-p"], "List exported variables")],
        "unset" => &[(&["-f"], "Unset functions"), (&["-v"], "Unset variables")],
        "type" => &[
            (&["-a"], "List every place the name is found"),
            (&["-p"], "Print the file that would run"),
        ],
        "kill" => &[
            (&["-l"], "List signal names"),
            (&["-s"], "Send the named signal"),
        ],
        "jobs" => &[
            (&["-l"], "List process IDs too"),
            (&["-p"], "List process group IDs only"),
        ],
        _ => return None,
    })
}

/// git's commands, as `git help` describes them.
pub const GIT_SUBCOMMANDS: &[(&str, &str)] = &[
    ("add", "Add file contents to the index"),
    ("am", "Apply a series of patches from a mailbox"),
    ("apply", "Apply a patch to files and/or to the index"),
    (
        "bisect",
        "Use binary search to find the commit that introduced a bug",
    ),
    (
        "blame",
        "Show what revision and author last modified each line of a file",
    ),
    ("branch", "List, create, or delete branches"),
    ("checkout", "Switch branches or restore working tree files"),
    (
        "cherry-pick",
        "Apply the changes introduced by some existing commits",
    ),
    ("clean", "Remove untracked files from the working tree"),
    ("clone", "Clone a repository into a new directory"),
    ("commit", "Record changes to the repository"),
    ("config", "Get and set repository or global options"),
    (
        "describe",
        "Give an object a human readable name based on an available ref",
    ),
    (
        "diff",
        "Show changes between commits, commit and working tree, etc",
    ),
    ("fetch", "Download objects and refs from another repository"),
    ("format-patch", "Prepare patches for e-mail submission"),
    (
        "gc",
        "Cleanup unnecessary files and optimize the local repository",
    ),
    ("grep", "Print lines matching a pattern"),
    ("help", "Display help information about Git"),
    (
        "init",
        "Create an empty Git repository or reinitialize an existing one",
    ),
    ("log", "Show commit logs"),
    ("merge", "Join two or more development histories together"),
    ("mv", "Move or rename a file, a directory, or a symlink"),
    (
        "pull",
        "Fetch from and integrate with another repository or a local branch",
    ),
    ("push", "Update remote refs along with associated objects"),
    ("range-diff", "Compare two commit ranges"),
    ("rebase", "Reapply commits on top of another base tip"),
    ("reflog", "Manage reflog information"),
    ("remote", "Manage set of tracked repositories"),
    ("reset", "Reset current HEAD to the specified state"),
    ("restore", "Restore working tree files"),
    ("revert", "Revert some existing commits"),
    (
        "rm",
        "Remove files from the working tree and from the index",
    ),
    ("show", "Show various types of objects"),
    (
        "sparse-checkout",
        "Reduce your working tree to a subset of tracked files",
    ),
    (
        "stash",
        "Stash the changes in a dirty working directory away",
    ),
    ("status", "Show the working tree status"),
    ("submodule", "Initialize, update or inspect submodules"),
    ("switch", "Switch branches"),
    (
        "tag",
        "Create, list, delete or verify a tag object signed with GPG",
    ),
    ("worktree", "Manage multiple working trees"),
];

const GIT_REMOTE_SUBCOMMANDS: &[(&str, &str)] = &[
    ("add", "Add a remote"),
    ("get-url", "Show a remote's URL"),
    ("prune", "Delete stale remote-tracking branches"),
    ("remove", "Remove a remote"),
    ("rename", "Rename a remote"),
    ("set-branches", "Change the branches a remote tracks"),
    ("set-head", "Set a remote's default branch"),
    ("set-url", "Change a remote's URL"),
    ("show", "Show information about a remote"),
    ("update", "Fetch updates for remotes"),
];

const GIT_STASH_SUBCOMMANDS: &[(&str, &str)] = &[
    ("apply", "Apply a stash"),
    ("branch", "Create a branch from a stash"),
    ("clear", "Remove all stashes"),
    ("drop", "Remove a stash"),
    ("list", "List stashes"),
    ("pop", "Apply a stash and remove it"),
    ("push", "Stash the changes"),
    ("show", "Show the changes in a stash"),
];

/// git's options that take the next word as a value, before its command.
const GIT_VALUE_OPTIONS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--config-env",
];

/// What a word of a git command line is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Git {
    /// git's own command, or with a `-`, git's own options.
    Subcommand,
    /// An argument of `subcommand`.
    Argument { subcommand: String, want: GitWant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitWant {
    /// Branches and tags.
    Refs,
    Remotes,
    Files,
    RefsAndFiles,
    /// The commands of `git remote` or `git stash`.
    Subcommands(&'static [(&'static str, &'static str)]),
    Nothing,
}

/// What the word after git's arguments `args` is, and the directory `-C` names, if any.
pub fn git(args: &[String]) -> (Git, Option<String>) {
    let mut dir = None;
    let mut words = args.iter();
    let subcommand = loop {
        let Some(arg) = words.next() else {
            return (Git::Subcommand, dir);
        };
        if GIT_VALUE_OPTIONS.contains(&arg.as_str()) {
            let value = words.next();
            if arg == "-C" {
                dir = value.cloned();
            }
            match value {
                Some(_) => continue,
                // The word being completed is the option's value.
                None => {
                    let want = if arg == "-C" {
                        GitWant::Files
                    } else {
                        GitWant::Nothing
                    };
                    let subcommand = String::new();
                    return (Git::Argument { subcommand, want }, dir);
                }
            }
        }
        if !arg.starts_with('-') {
            break arg.clone();
        }
    };
    let rest: Vec<&String> = words.collect();
    let ended = rest.iter().any(|arg| *arg == "--");
    // The positional arguments before the word being completed.
    let before = rest.iter().filter(|arg| !arg.starts_with('-')).count();
    let want = match subcommand.as_str() {
        _ if ended => GitWant::Files,
        "checkout" | "switch" | "merge" | "rebase" | "cherry-pick" | "branch" | "log" | "show"
        | "reset" | "revert" | "tag" | "describe" | "range-diff" | "format-patch" => GitWant::Refs,
        "diff" => GitWant::RefsAndFiles,
        "push" | "pull" | "fetch" if before == 0 => GitWant::Remotes,
        "push" | "pull" | "fetch" => GitWant::Refs,
        "remote" if before == 0 => GitWant::Subcommands(GIT_REMOTE_SUBCOMMANDS),
        "remote" => GitWant::Remotes,
        "stash" if before == 0 => GitWant::Subcommands(GIT_STASH_SUBCOMMANDS),
        "stash" => GitWant::Nothing,
        "help" => GitWant::Subcommands(GIT_SUBCOMMANDS),
        _ => GitWant::Files,
    };
    (Git::Argument { subcommand, want }, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_of(args: &[&str]) -> (Git, Option<String>) {
        git(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    fn want(subcommand: &str, want: GitWant) -> Git {
        Git::Argument {
            subcommand: subcommand.into(),
            want,
        }
    }

    #[test]
    fn git_words_are_its_commands_then_their_arguments() {
        assert_eq!(git_of(&[]), (Git::Subcommand, None));
        assert_eq!(git_of(&["--no-pager"]), (Git::Subcommand, None));
        assert_eq!(
            git_of(&["-C", "../other"]),
            (Git::Subcommand, Some("../other".into()))
        );
        assert_eq!(
            git_of(&["-C", "x", "checkout"]),
            (want("checkout", GitWant::Refs), Some("x".into()))
        );
        assert_eq!(git_of(&["-C"]).0, want("", GitWant::Files));
        assert_eq!(git_of(&["push"]).0, want("push", GitWant::Remotes));
        assert_eq!(
            git_of(&["push", "-u", "origin"]).0,
            want("push", GitWant::Refs)
        );
        assert_eq!(
            git_of(&["remote"]).0,
            want("remote", GitWant::Subcommands(GIT_REMOTE_SUBCOMMANDS))
        );
        assert_eq!(
            git_of(&["remote", "rename"]).0,
            want("remote", GitWant::Remotes)
        );
        assert_eq!(git_of(&["add"]).0, want("add", GitWant::Files));
        assert_eq!(
            git_of(&["checkout", "main", "--"]).0,
            want("checkout", GitWant::Files)
        );
        assert_eq!(git_of(&["diff"]).0, want("diff", GitWant::RefsAndFiles));
    }

    #[test]
    fn options_with_values_are_known_by_letter() {
        assert!(takes_value("ssh", "-i") && takes_value("make", "-C"));
        assert!(!takes_value("ssh", "-v") && !takes_value("ssh", "-iid"));
        assert!(!takes_value("cat", "-i") && !takes_value("ssh", "i"));
        assert_eq!(precommand("sudo"), Some("CDghpRrTtUu"));
        assert_eq!(precommand("git"), None);
        assert!(GIT_SUBCOMMANDS.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
