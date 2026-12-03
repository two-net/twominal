//! What a shell would run for a command name besides the programs on its `PATH`, and the options
//! that change how it reads a line, as its integration reports them (SCL-21). The smart command
//! line's highlighting tells a valid command from an unknown one with them.

use std::collections::HashSet;

/// A shell's aliases, functions and builtins, and the options that matter to highlighting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellNames {
    pub aliases: HashSet<String>,
    /// Functions, except completion's own, whose names start with `_`.
    pub functions: HashSet<String>,
    pub builtins: HashSet<String>,
    /// zsh's suffix aliases: the extensions of files it opens when their name is run.
    pub suffix_aliases: HashSet<String>,
    /// A directory's name runs as `cd` to it.
    pub autocd: bool,
    /// `#` starts a comment at the prompt.
    pub comments: bool,
    /// The shell cut the list short, so a name missing from it may still exist.
    pub truncated: bool,
}

impl ShellNames {
    /// Reads the list the integration scripts send: one name per line after a letter for its
    /// kind (`a` alias, `f` function, `b` builtin, `s` suffix alias), `o` and the name of an
    /// option that is on, and `t` when the list was cut short. Unknown lines are skipped. Lines
    /// may end with CR LF, as the terminal's output processing turns the newlines into.
    pub fn parse(list: &str) -> Self {
        let mut names = Self::default();
        for line in list.lines() {
            let mut chars = line.chars();
            let Some(kind) = chars.next() else { continue };
            let name = chars.as_str();
            let set = match kind {
                'a' => &mut names.aliases,
                'f' => &mut names.functions,
                'b' => &mut names.builtins,
                's' => &mut names.suffix_aliases,
                'o' => {
                    match name {
                        "autocd" => names.autocd = true,
                        "interactivecomments" => names.comments = true,
                        _ => {}
                    }
                    continue;
                }
                't' => {
                    names.truncated = true;
                    continue;
                }
                _ => continue,
            };
            if !name.is_empty() {
                set.insert(name.to_owned());
            }
        }
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_by_kind() {
        let names = ShellNames::parse("oautocd\r\nall\r\nfgit_branch\nb.\nb[\nstxt\nxodd\n\na\nt");
        assert!(names.aliases.contains("ll") && names.aliases.len() == 1);
        assert!(names.functions.contains("git_branch"));
        assert!(names.builtins.contains(".") && names.builtins.contains("["));
        assert!(names.suffix_aliases.contains("txt"));
        assert!(names.autocd && !names.comments && names.truncated);
        assert_eq!(ShellNames::parse(""), ShellNames::default());
    }
}
