//! Abbreviations (SCL-50, SCL-51): a word the user defined gives way to its expansion when Space
//! or ↩ follows it. Whether a word expands is read with the shell's own syntax (`shell::words`,
//! ARC-05): it must be typed as the name reads, unquoted, and stand where a command goes, unless
//! the abbreviation may expand anywhere. A command run through `command`, `builtin` or `exec`
//! never expands, as those skip aliases and functions on purpose.
//!
//! The page applies an expansion a Space asks for as soon as the answer comes, so it shows on
//! the line before anything runs; ↩ has the command expanded on its way to the shell, which
//! shows it in full on its prompt line as it runs it.

use std::ops::Range;

use crate::settings::Abbreviation;
use crate::shell::words::{ends_word, lex, Role, Syntax};

/// The abbreviation to expand in `line` where a word ends at byte `end`: the word's range and
/// its expansion. Nothing may follow the word but a blank or an operator, so the cursor inside
/// a word expands nothing.
pub fn expansion_at<'a>(
    line: &str,
    end: usize,
    syntax: &Syntax,
    abbreviations: &'a [Abbreviation],
) -> Option<(Range<usize>, &'a str)> {
    if abbreviations.is_empty() {
        return None;
    }
    let before = line.get(..end)?;
    if line.as_bytes().get(end).is_some_and(|&c| !ends_word(c)) {
        return None;
    }
    let lexed = lex(before, syntax);
    // The innermost word that ends there: one inside a substitution comes after the word
    // that holds it.
    let word = lexed.words.iter().rev().find(|word| word.end == end)?;
    if word.quoted || word.expands {
        return None;
    }
    let name = &before[word.start..end];
    let abbreviation = abbreviations.iter().find(|a| a.name == name)?;
    let command = word.role == Role::Command && !word.after_precommand;
    (command || abbreviation.anywhere).then_some((word.start..end, abbreviation.expansion.as_str()))
}

/// `line` with the abbreviation that ends at each of `ends` expanded. The last is expanded
/// first, so each of the others is still where it was.
pub fn expand_all(
    line: &str,
    ends: &[usize],
    syntax: &Syntax,
    abbreviations: &[Abbreviation],
) -> String {
    let mut ends = ends.to_vec();
    ends.sort_unstable();
    ends.dedup();
    let mut line = line.to_owned();
    for &end in ends.iter().rev() {
        if let Some((range, expansion)) = expansion_at(&line, end, syntax, abbreviations) {
            line.replace_range(range, expansion);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::Adapter;

    fn abbreviations() -> Vec<Abbreviation> {
        let abbreviation = |name: &str, expansion: &str, anywhere| Abbreviation {
            name: name.into(),
            expansion: expansion.into(),
            description: String::new(),
            anywhere,
        };
        vec![
            abbreviation("gco", "git checkout", false),
            abbreviation("L", "| less", true),
            abbreviation("if", "nope", false),
        ]
    }

    /// The line `marked` shows, with `¦` where the word ends, after expanding there.
    fn expanded(marked: &str, syntax: &Syntax) -> String {
        let end = marked.find('¦').expect("a ¦ marks the end");
        let line = marked.replacen('¦', "", 1);
        expand_all(&line, &[end], syntax, &abbreviations())
    }

    #[test]
    fn expands_where_a_command_goes() {
        for adapter in [Adapter::Zsh, Adapter::Bash] {
            let syntax = Syntax::of(adapter);
            for (marked, expected) in [
                // AT-09: Space after it.
                ("gco¦ ", "git checkout "),
                // ↩ at the end of the line.
                ("gco¦", "git checkout"),
                ("ls; gco¦ ", "ls; git checkout "),
                ("ls | gco¦ ", "ls | git checkout "),
                ("ls && gco¦ main", "ls && git checkout main"),
                ("if true; then gco¦ ", "if true; then git checkout "),
                ("FOO=1 gco¦ ", "FOO=1 git checkout "),
                ("(gco¦)", "(git checkout)"),
                ("gco¦;ls", "git checkout;ls"),
                ("gco¦|less", "git checkout|less"),
                ("ls\ngco¦ ", "ls\ngit checkout "),
            ] {
                assert_eq!(
                    expanded(marked, &syntax),
                    expected,
                    "{marked:?} in {adapter:?}"
                );
            }
        }
    }

    #[test]
    fn leaves_other_words_alone() {
        for adapter in [Adapter::Zsh, Adapter::Bash] {
            let syntax = Syntax::of(adapter);
            for marked in [
                "echo gco¦ ",
                "sudo gco¦ ",
                "command gco¦ ",
                "builtin gco¦ ",
                "'gco'¦ ",
                "\"gco\"¦ ",
                "g\\co¦ ",
                "echo \"x gco¦ ",
                "gco¦x",
                "gcox¦ ",
                "xgco¦ ",
                "$gco¦ ",
                "¦gco ",
                // A keyword, even one named as an abbreviation.
                "if¦ ",
            ] {
                let line = marked.replacen('¦', "", 1);
                assert_eq!(expanded(marked, &syntax), line, "{marked:?} in {adapter:?}");
            }
        }
    }

    #[test]
    fn some_expand_anywhere() {
        let syntax = Syntax::of(Adapter::Zsh);
        assert_eq!(expanded("cat log L¦ ", &syntax), "cat log | less ");
        assert_eq!(expanded("L¦ ", &syntax), "| less ");
        assert_eq!(
            expanded("echo 'L'¦ ", &syntax),
            "echo 'L' ",
            "still not quoted"
        );
    }

    #[test]
    fn expands_several_ends_from_the_last() {
        let syntax = Syntax::of(Adapter::Bash);
        let line = "gco main; gco";
        assert_eq!(
            expand_all(line, &[13, 3, 13, 5], &syntax, &abbreviations()),
            "git checkout main; git checkout",
            "repeated and pointless ends are passed over"
        );
        assert_eq!(expand_all(line, &[99], &syntax, &abbreviations()), line);
        assert_eq!(expand_all(line, &[3], &syntax, &[]), line);
    }
}
