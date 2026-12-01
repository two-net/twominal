//! The words of a command line, split as zsh and bash split them, for the smart command line's
//! suggestions (SCL-10, SCL-13). This is a sketch of their shared syntax, not a parser. It finds
//! the word being typed and a command's arguments, and leaves anything the shell would expand
//! for the shell.

/// One word of a command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    /// Where it starts and ends in the line, in bytes.
    pub start: usize,
    pub end: usize,
    /// The word without its quotes and backslashes.
    pub text: String,
    /// It has quotes or backslashes.
    pub quoted: bool,
    /// It has something the shell expands outside single quotes: `$`, a backquote, or a glob
    /// or brace character.
    pub expands: bool,
    /// It is where a command name goes.
    pub command: bool,
}

/// Splits `line` into words. Operators (`|`, `&`, `;`, `(`, `)`, `<`, `>`) and newlines end
/// words. A command name is expected at the start and after `|`, `&`, `;`, `(` or a newline, and
/// stays expected after a variable assignment or a redirection. A comment runs to the end of its
/// line. An unclosed quote runs to the end of the line.
pub fn words(line: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut chars = line.char_indices().peekable();
    let mut expect_command = true;
    // The next word is the target of a redirection, never a command.
    let mut redirect = false;
    let mut word: Option<Word> = None;

    let finish = |word: &mut Option<Word>,
                  words: &mut Vec<Word>,
                  expect_command: &mut bool,
                  redirect: &mut bool,
                  end: usize| {
        let Some(mut done) = word.take() else { return };
        done.end = end;
        if std::mem::take(redirect) {
            done.command = false;
        } else if *expect_command {
            if is_assignment(&line[done.start..end]) {
                done.command = false;
            } else {
                done.command = true;
                *expect_command = false;
            }
        }
        words.push(done);
    };

    while let Some((at, c)) = chars.next() {
        match c {
            ' ' | '\t' => finish(
                &mut word,
                &mut words,
                &mut expect_command,
                &mut redirect,
                at,
            ),
            '\n' | ';' | '|' | '&' | '(' | ')' | '<' | '>' => {
                // A file descriptor's number belongs to the redirection after it: `2>`.
                let fd = matches!(c, '<' | '>')
                    && word.as_ref().is_some_and(|w| {
                        !w.quoted
                            && !w.text.is_empty()
                            && w.text.bytes().all(|b| b.is_ascii_digit())
                    });
                if fd {
                    word = None;
                } else {
                    finish(
                        &mut word,
                        &mut words,
                        &mut expect_command,
                        &mut redirect,
                        at,
                    );
                }
                match c {
                    '<' | '>' => {
                        redirect = true;
                        // `>&2`, `<&0` and `>|` are one redirection.
                        if chars
                            .peek()
                            .is_some_and(|&(_, next)| next == '&' || next == '|')
                        {
                            chars.next();
                        }
                    }
                    // `&>` and `&>>` redirect both outputs.
                    '&' if chars.peek().is_some_and(|&(_, next)| next == '>') => {}
                    ')' => expect_command = false,
                    _ => {
                        expect_command = true;
                        redirect = false;
                    }
                }
            }
            '#' if word.is_none() => {
                // A comment, up to the end of its line.
                while chars.peek().is_some_and(|&(_, next)| next != '\n') {
                    chars.next();
                }
            }
            _ => {
                let current = word.get_or_insert_with(|| Word {
                    start: at,
                    end: at,
                    text: String::new(),
                    quoted: false,
                    expands: false,
                    command: false,
                });
                match c {
                    '\\' => {
                        current.quoted = true;
                        match chars.next() {
                            // A backslash before a newline joins the lines.
                            Some((_, '\n')) | None => {}
                            Some((_, escaped)) => current.text.push(escaped),
                        }
                    }
                    '\'' => {
                        current.quoted = true;
                        for (_, inner) in chars.by_ref() {
                            if inner == '\'' {
                                break;
                            }
                            current.text.push(inner);
                        }
                    }
                    '"' => {
                        current.quoted = true;
                        while let Some((_, inner)) = chars.next() {
                            match inner {
                                '"' => break,
                                '\\' => match chars.peek() {
                                    Some(&(_, next @ ('"' | '\\' | '$' | '`'))) => {
                                        chars.next();
                                        current.text.push(next);
                                    }
                                    Some(&(_, '\n')) => {
                                        chars.next();
                                    }
                                    _ => current.text.push('\\'),
                                },
                                '$' | '`' => {
                                    current.expands = true;
                                    current.text.push(inner);
                                }
                                _ => current.text.push(inner),
                            }
                        }
                    }
                    '$' | '`' | '*' | '?' | '[' | '{' => {
                        current.expands = true;
                        current.text.push(c);
                    }
                    _ => current.text.push(c),
                }
            }
        }
    }
    finish(
        &mut word,
        &mut words,
        &mut expect_command,
        &mut redirect,
        line.len(),
    );
    words
}

/// Whether `word`, as typed, assigns a variable: `NAME=value`.
fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words' texts, with `*` after those in command position.
    fn split(line: &str) -> Vec<String> {
        words(line)
            .into_iter()
            .map(|w| format!("{}{}", w.text, if w.command { "*" } else { "" }))
            .collect()
    }

    #[test]
    fn words_split_on_blanks_and_operators() {
        assert_eq!(split("git checkout  main"), ["git*", "checkout", "main"]);
        assert_eq!(
            split("ls -l | grep x&&make;cd ..\nvim (a) b"),
            ["ls*", "-l", "grep*", "x", "make*", "cd*", "..", "vim*", "a*", "b"]
        );
        assert_eq!(split("  "), Vec::<String>::new());
        let word = &words("echo hi")[1];
        assert_eq!((word.start, word.end), (5, 7));
    }

    #[test]
    fn quotes_and_backslashes_are_removed() {
        let line = r#"cat 'my file' "a \"b\" \x" c\ d"#;
        let all = words(line);
        let texts: Vec<&str> = all.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["cat", "my file", r#"a "b" \x"#, "c d"]);
        assert!(!all[0].quoted && all[1].quoted && all[3].quoted);
        assert_eq!(all[3].end, line.len());
        // Unclosed, a quote runs to the end.
        assert_eq!(split("echo 'open ended"), ["echo*", "open ended"]);
    }

    #[test]
    fn expansions_are_noted_but_not_in_single_quotes() {
        let all = words(r#"echo $HOME "$x" '$y' *.rs {a,b} `date`"#);
        let expands: Vec<bool> = all.iter().map(|w| w.expands).collect();
        assert_eq!(expands, [false, true, true, false, true, true, true]);
    }

    #[test]
    fn assignments_and_redirections_keep_the_command_expected() {
        assert_eq!(split("FOO=1 BAR=x make"), ["FOO=1", "BAR=x", "make*"]);
        assert_eq!(split("< in sort > out"), ["in", "sort*", "out"]);
        assert_eq!(split("cmd 2>&1 >| log x"), ["cmd*", "1", "log", "x"]);
        assert_eq!(split("cmd &> log; next"), ["cmd*", "log", "next*"]);
        assert_eq!(split("a=1"), ["a=1"]);
        assert_eq!(split("1a=1 x"), ["1a=1*", "x"]);
    }

    #[test]
    fn comments_run_to_the_end_of_their_line() {
        assert_eq!(split("ls # list it\npwd"), ["ls*", "pwd*"]);
        assert_eq!(split("echo a#b"), ["echo*", "a#b"]);
    }
}
