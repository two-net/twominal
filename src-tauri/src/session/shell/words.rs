//! A command line as zsh and bash read it, for the smart command line. Completion and
//! suggestions take its words and what each is for (SCL-10, SCL-13); highlighting takes the
//! tokens to colour, the brackets and quotes that pair up, and the syntax errors (SCL-20 –
//! SCL-23).
//!
//! This is a sketch of the two shells' shared syntax and their differences, not a parser. It
//! follows the constructs that are easy to misread (loops, `case`, function definitions, arrays,
//! arithmetic, `[[ … ]]`, heredocs, zsh's short forms) far enough never to call something a
//! command, or an error, that the shell reads otherwise. It reports as errors only what both the
//! shell and its `-n` check reject. Anything the shell would expand is left to the shell.

use super::names::ShellNames;

/// How one shell reads a line, as its adapter describes it (ARC-05). The lexer reads the shells
/// of the sh family; each rule here names one of their constructs, never a shell, and says
/// whether this shell knows it.
#[derive(Debug, PartialEq, Eq)]
pub struct Dialect {
    /// Reserved words in command position.
    pub keywords: &'static [&'static str],
    /// The operators that end a command or a `case` item, longest first.
    pub separators: &'static [&'static str],
    /// `;` may end an empty command.
    pub empty_commands: bool,
    /// `>!`, `>>!`, `>&!` and `&>!`, and `>>|`, `>&|` and `&>|`: redirections that overwrite a
    /// file whatever `noclobber` says, beyond `>|`.
    pub clobber_forms: bool,
    /// `#` starts a comment, unless the shell reports otherwise.
    pub comments: bool,
    /// The short forms of blocks: a body without `do` or `then` (`if [[ -f x ]] print yes`,
    /// `for x (a b) print $x`), or in braces (`if [[ … ]] { … }`), with `elif`, `else` and
    /// `always` after such a body.
    pub short_forms: bool,
    /// A `}` closes a group even stuck to a word, or as an argument.
    pub brace_closes_anywhere: bool,
    /// `() { … } args` runs an anonymous function.
    pub anonymous_functions: bool,
    /// `time` is read as a command that runs the one after it, rather than a reserved word.
    pub time_is_precommand: bool,
    /// What follows `=~` in `[[ … ]]` is a regular expression, read up to a blank.
    pub bare_regex: bool,
    /// `=(…)` substitutes a file, and a word starting with `=` is a command's path.
    pub equals_expansion: bool,
    /// The builtins whose arguments and options completion knows.
    pub builtins: &'static [&'static Builtin],
    /// The builtins and reserved words that run the command after them.
    pub precommands: &'static [&'static str],
    /// The first characters of command words the shell reads specially, such as a job (`%1`)
    /// or a history substitution (`^old^new`), which are never unknown commands.
    pub special_starts: &'static [char],
}

impl Dialect {
    /// The builtin called `name`, if completion knows it.
    pub fn builtin(&self, name: &str) -> Option<&'static Builtin> {
        self.builtins.iter().find(|builtin| builtin.name == name).copied()
    }
}

/// A builtin, for completion: what its arguments are, and its options with what each does.
#[derive(Debug, PartialEq, Eq)]
pub struct Builtin {
    pub name: &'static str,
    pub takes: Takes,
    pub options: &'static [(&'static [&'static str], &'static str)],
}

/// What a builtin's arguments are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    Directories,
    /// Names of commands, as for `type`.
    Commands,
    /// Names of variables, without the `$`, as for `export`.
    Variables,
    /// Whatever the command's own rules say.
    Other,
}

/// How to read a line: in which shell's dialect, and whether `#` starts a comment, as the
/// shell's options say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Syntax {
    pub dialect: &'static Dialect,
    pub comments: bool,
}

impl Syntax {
    /// `dialect` with its shell's default options, as before the shell reports its own.
    pub fn of(dialect: &'static Dialect) -> Self {
        Self {
            dialect,
            comments: dialect.comments,
        }
    }

    /// The syntax of the shell with `dialect`, if it has one, with the options it reported.
    /// A line no shell claims is read in the fallback shell's dialect.
    pub fn reported(dialect: Option<&'static Dialect>, names: Option<&ShellNames>) -> Self {
        let mut syntax = Self::of(dialect.unwrap_or(super::FALLBACK.dialect()));
        if let Some(names) = names {
            syntax.comments = names.comments;
        }
        syntax
    }
}

impl Default for Syntax {
    /// The fallback shell's, with its default options.
    fn default() -> Self {
        Self::reported(None, None)
    }
}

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
    /// It has something the shell expands: a parameter, a substitution, a glob or brace
    /// character, a history expansion, or a tilde naming someone's home.
    pub expands: bool,
    /// It is where a command name goes: a command or a keyword.
    pub command: bool,
    /// It is the command `command`, `builtin` or `exec` runs, which skips aliases and functions,
    /// and so abbreviations too (SCL-50).
    pub after_precommand: bool,
    pub role: Role,
}

/// What a word is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The name of the command to run.
    Command,
    /// A reserved word: `if`, `then`, `{`, `[[`, a loop's `in`…
    Keyword,
    /// The name of a function being defined.
    Definition,
    /// The name of a variable: a loop's, or a coprocess's.
    Name,
    /// `NAME=value` before a command, or `NAME=(…)` anywhere.
    Assignment,
    /// An argument of a command, or of a test in `[[ … ]]`.
    Argument,
    /// The file a redirection reads or writes.
    Redirect,
    /// Anything else: a `case` pattern or its word, an array's element, a heredoc's delimiter, a
    /// here-string, a `repeat` count, a file descriptor to duplicate, a regular expression.
    Other,
}

/// A stretch of the line to colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// Where it starts and ends in the line, in bytes.
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    /// A pipe, a separator, a redirection, or the brackets of a group or substitution.
    Operator,
    Comment,
    /// A quoted string or a heredoc's text.
    String,
    /// A parameter, or the name of a variable being set.
    Variable,
    /// An argument that starts with `-`.
    Option,
    /// What the shell would reject: the opening of an unclosed quote or bracket, an unmatched
    /// closing one, or a separator where a command must come.
    Error,
}

/// A bracket or quote and the one that closes it, as byte ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub open: (usize, usize),
    pub close: (usize, usize),
}

/// A line, read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lexed {
    /// In order of their starts: a word holding a substitution comes before the words inside it.
    pub words: Vec<Word>,
    /// In no particular order. They nest, or do not overlap: inner ones colour over outer ones.
    pub tokens: Vec<Token>,
    pub pairs: Vec<Pair>,
}

/// Reads `line` as `syntax` says.
pub fn lex(line: &str, syntax: &Syntax) -> Lexed {
    read(line, syntax).out
}

/// Whether the shell would ask for more of `line` rather than run it or reject it, so ↩ should
/// start a new line instead (SCL-61): it ends inside a quote, a bracket, a substitution, a
/// heredoc or a block such as `if … fi`, after a pipe, `&&` or `||`, or after a backslash. A
/// line the shell rejects is not incomplete, whatever it ends in: ↩ runs it, and the shell says
/// what is wrong.
pub fn incomplete(line: &str, syntax: &Syntax) -> bool {
    let lexer = read(line, syntax);
    lexer.unended && !lexer.rejected
}

fn read<'a>(line: &'a str, syntax: &Syntax) -> Lexer<'a> {
    let mut lexer = Lexer {
        line,
        bytes: line.as_bytes(),
        pos: 0,
        syntax: *syntax,
        out: Lexed::default(),
        heredocs: Vec::new(),
        backquotes: 0,
        unended: false,
        rejected: false,
    };
    lexer.list(End::Top);
    lexer
}

/// The words of `line`, read in the fallback shell's dialect.
pub fn words(line: &str) -> Vec<Word> {
    lex(line, &Syntax::default()).words
}

/// Characters the shells treat specially, escaped with a backslash in a word written out.
const SPECIAL: &str = "'\"\\$`&|;<>()*?[]{}!#~^";

/// `word` written so the shell reads it as it is: words of only plain characters as they are,
/// others in single quotes.
pub fn quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// `text` with the characters the shell would treat specially escaped with a backslash.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() || SPECIAL.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// `text` written inside quotes opened with `quote`, `'` or `"`, so it reaches the shell as it
/// is.
pub fn escape_in_quotes(text: &str, quote: char) -> String {
    if quote == '\'' {
        return text.replace('\'', "'\\''");
    }
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Where the variable at the end of `text` starts, if it ends with one: `$`, `$NA` or `${NA`.
pub fn variable_at(text: &str) -> Option<usize> {
    let at = text.rfind('$')?;
    let name = &text[at + 1..];
    let name = name.strip_prefix('{').unwrap_or(name);
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        .then_some(at)
}

/// Keywords after which `coproc`'s next word is a name rather than the command.
const COMPOUND: &[&str] = &["while", "until", "if", "for", "case", "select", "repeat"];

/// What ends a list of commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// The end of the line.
    Top,
    /// `)`, for a subshell or a substitution.
    Paren,
    /// A backquote, for the old command substitution.
    Backquote,
}

/// What the next word of a command is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    /// A command, a keyword, or an assignment before a command.
    Command,
    /// The command's arguments.
    Argument,
    /// After `command`, `builtin` or `exec` (and bash's `time`): options, then the command.
    /// `exec -a` takes the word after it.
    Precommand {
        exec: bool,
        takes: bool,
    },
    /// A loop's variables, then `in`, a zsh word list, or the body.
    LoopNames,
    /// The words a loop goes through.
    LoopWords,
    /// The names after `function`.
    FunctionNames,
    /// The word after `case`, then `in`.
    CaseWord,
    CaseIn,
    /// A `case` pattern up to its `)`: whether it began, and where an opening `(` is.
    Pattern {
        started: bool,
        open: Option<usize>,
    },
    /// zsh `repeat`'s count.
    RepeatCount,
    /// After something closed: `fi`, `done`, `}`, `]]`, `))`, `)`. A separator or redirection
    /// comes next, or in zsh a short form's `{`, or after `}` its `always`, `elif` or `else`.
    Closed {
        brace: bool,
    },
}

/// What the word after a redirection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Redirect {
    File,
    Heredoc {
        strip_tabs: bool,
    },
    HereString,
    /// `>&` and `<&`: a descriptor to duplicate, `-` to close one, or bash's file.
    Descriptor,
}

/// Where a list of commands stands.
struct State {
    expect: Expect,
    /// A command must come before any separator: at the start, after a separator, after
    /// keywords such as `then`.
    need_command: bool,
    /// The words of the simple command so far, which `name () …` turns into definitions.
    simple: Vec<usize>,
    /// `--` ended the command's options.
    options_done: bool,
    /// `case`s open.
    cases: usize,
    /// Where the `{` groups open start.
    groups: Vec<usize>,
    /// After `coproc`: its next word may be its name.
    coproc: bool,
    redirect: Option<Redirect>,
    /// The blocks open, innermost last.
    blocks: Vec<Open>,
    /// A pipe, `&&` or `||` waits for its command: blank lines and comments go on waiting.
    waiting: bool,
}

/// A block that a keyword opens and another closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    /// `if` … `fi`.
    If,
    /// `while`, `until`, `for`, `select`, zsh's `repeat` … `done`.
    Loop,
    /// `case` … `in` … `esac`.
    Case,
    /// zsh's `foreach` … `end`.
    Foreach,
}

/// An open block, and how far it got.
#[derive(Clone, Copy, Debug)]
struct Open {
    block: Block,
    /// Its body began: `then` or `do` came, so only its closing keyword ends it.
    body: bool,
    /// Its head is words rather than commands, as `for`'s, `select`'s and `repeat`'s: a command
    /// where `do` should be is zsh's short form, which the command alone ends.
    words: bool,
}

impl Open {
    /// Whether the shell still waits for the block to close. Before its body, a shell with short
    /// forms may yet read `if`, `while` and `until` in one (`if [[ -f x ]] print yes`), so only
    /// a head of words counts there.
    fn waits(&self, short_forms: bool) -> bool {
        self.body || !short_forms || self.words
    }
}

impl State {
    fn new() -> Self {
        Self {
            expect: Expect::Command,
            need_command: true,
            simple: Vec::new(),
            options_done: false,
            cases: 0,
            groups: Vec::new(),
            coproc: false,
            redirect: None,
            blocks: Vec::new(),
            waiting: false,
        }
    }

    fn open(&mut self, block: Block, body: bool, words: bool) {
        self.blocks.push(Open { block, body, words });
    }

    /// `then`, `do` or a `case`'s `in`: the innermost block's body begins, if it is `block`.
    fn begin_body(&mut self, block: Block) {
        if let Some(open) = self.blocks.last_mut().filter(|open| open.block == block) {
            open.body = true;
        }
    }

    /// Whether a block still waits for its closing keyword.
    fn blocks_wait(&self, short_forms: bool) -> bool {
        self.blocks.iter().any(|open| open.waits(short_forms))
    }

    /// A command comes next. `need` says whether one must come before a separator.
    fn command(&mut self, need: bool) {
        self.expect = Expect::Command;
        self.need_command = need;
        self.simple.clear();
        self.options_done = false;
        self.coproc = false;
        self.redirect = None;
    }

    /// A compound command closed.
    fn closed(&mut self, brace: bool) {
        self.expect = Expect::Closed { brace };
        self.need_command = false;
        self.simple.clear();
    }
}

/// Why an arithmetic expression has no end.
enum Unended {
    /// The line ends first.
    Line,
    /// A `)` closes it alone: it was two parentheses after all, as in `((cd /); make)`.
    Mismatch,
}

/// A word just read: its index, and where a `}` ends it that closes none of its own `{`.
struct Scanned {
    index: usize,
    closer: Option<usize>,
}

struct Lexer<'a> {
    line: &'a str,
    bytes: &'a [u8],
    pos: usize,
    syntax: Syntax,
    out: Lexed,
    /// Heredocs whose text starts at the next newline: their delimiters, and whether tabs before
    /// each line are stripped.
    heredocs: Vec<(String, bool)>,
    /// Backquote substitutions open around here.
    backquotes: usize,
    /// The line ends with something open, for which the shell would ask for more (SCL-61).
    unended: bool,
    /// The line holds something the shell rejects.
    rejected: bool,
}

/// Whether `c` ends an unquoted word.
pub fn ends_word(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b')'
    )
}

impl Lexer<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn looking_at(&self, text: &str) -> bool {
        self.bytes[self.pos..].starts_with(text.as_bytes())
    }

    fn token(&mut self, start: usize, end: usize, kind: TokenKind) {
        if end > start {
            self.out.tokens.push(Token { start, end, kind });
        }
    }

    fn pair(&mut self, open: (usize, usize), close: (usize, usize)) {
        self.out.pairs.push(Pair { open, close });
    }

    /// Marks what the shell rejects.
    fn reject(&mut self, start: usize, end: usize) {
        self.token(start, end, TokenKind::Error);
        self.rejected = true;
    }

    /// Marks the opening of a quote or bracket left open. Where the line ends, the shell asks
    /// for more; before the backquote that closes what holds it, it is an error.
    fn left_open(&mut self, start: usize, end: usize) {
        self.token(start, end, TokenKind::Error);
        if self.pos >= self.line.len() {
            self.unended = true;
        } else {
            self.rejected = true;
        }
    }

    /// Adds the character at the cursor to `text`, and moves past it.
    fn take_char(&mut self, text: &mut String) {
        let c = self.line[self.pos..].chars().next().unwrap();
        text.push(c);
        self.pos += c.len_utf8();
    }

    /// Whether a backquote here ends a backquote substitution this is inside.
    fn closes_backquote(&self) -> bool {
        self.backquotes > 0 && self.peek() == Some(b'`')
    }

    /// Skips blanks, and backslashes before newlines, which join lines.
    fn blanks(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t') => self.pos += 1,
                Some(b'\\') if self.at(1) == Some(b'\n') => self.pos += 2,
                _ => return,
            }
        }
    }

    fn word_at(&self, index: usize) -> (usize, usize, bool) {
        let word = &self.out.words[index];
        (word.start, word.end, word.quoted)
    }

    fn set_role(&mut self, index: usize, role: Role) {
        let word = &mut self.out.words[index];
        word.role = role;
        word.command = matches!(role, Role::Command | Role::Keyword);
    }

    /// Commands up to `end`, returning where its closing `)` or backquote is, if it comes.
    fn list(&mut self, end: End) -> Option<usize> {
        let mut st = State::new();
        loop {
            self.blanks();
            let at = self.pos;
            let Some(c) = self.peek() else {
                self.unclosed(&st, true);
                return None;
            };
            if matches!(st.expect, Expect::Pattern { .. }) && self.pattern(&mut st) {
                continue;
            }
            // Anything but a blank line or a comment gives a waiting pipe its command, or
            // shows it never comes.
            let waiting = std::mem::take(&mut st.waiting);
            match c {
                b'\n' => {
                    self.pos += 1;
                    self.newline(&mut st);
                    st.waiting = waiting;
                }
                b'#' if self.syntax.comments => {
                    let stop = self.line[at..]
                        .find('\n')
                        .map_or(self.line.len(), |n| at + n);
                    self.token(at, stop, TokenKind::Comment);
                    self.pos = stop;
                    st.waiting = waiting;
                }
                b')' if end == End::Paren => {
                    st.waiting = waiting;
                    self.pos += 1;
                    self.unclosed(&st, false);
                    return Some(at);
                }
                b')' => {
                    self.pos += 1;
                    self.reject(at, at + 1);
                    st.closed(false);
                }
                b'`' if end == End::Backquote => {
                    st.waiting = waiting;
                    self.pos += 1;
                    self.unclosed(&st, false);
                    return Some(at);
                }
                // The end of a backquote substitution this list is inside.
                b'`' if self.closes_backquote() => {
                    st.waiting = waiting;
                    self.unclosed(&st, false);
                    return None;
                }
                b';' | b'|' => self.separator(&mut st),
                b'&' if self.at(1) == Some(b'>') => self.redirection(&mut st),
                b'&' => self.separator(&mut st),
                b'<' | b'>' if self.at(1) == Some(b'(') => self.word_in_list(&mut st),
                b'<' | b'>' => self.redirection(&mut st),
                b'(' => self.open_paren(&mut st),
                _ => self.word_in_list(&mut st),
            }
        }
    }

    /// Marks the groups still open at the end of a list. With them, a block not yet closed, a
    /// pipe waiting for its command, or a heredoc waiting for its text make the shell ask for
    /// more when the line `ended` there; when a `)` or backquote ended the list, they are
    /// errors.
    fn unclosed(&mut self, st: &State, ended: bool) {
        for &open in &st.groups {
            self.token(open, open + 1, TokenKind::Error);
        }
        let open = !st.groups.is_empty() || st.waiting || st.blocks_wait(self.syntax.dialect.short_forms);
        if ended {
            self.unended |= open || !self.heredocs.is_empty();
        } else {
            self.rejected |= open;
        }
    }

    /// After a newline: heredocs' text, then a new command.
    fn newline(&mut self, st: &mut State) {
        self.heredoc_texts();
        match st.expect {
            Expect::Pattern { .. } | Expect::CaseWord | Expect::CaseIn => st.redirect = None,
            _ => st.command(true),
        }
    }

    /// The text of the heredocs begun on the line just ended, each up to its delimiter.
    fn heredoc_texts(&mut self) {
        for (delimiter, strip_tabs) in std::mem::take(&mut self.heredocs) {
            let start = self.pos;
            loop {
                if self.pos >= self.line.len() {
                    // Unfinished, the text runs to the end; the shell asks for more.
                    self.token(start, self.pos, TokenKind::String);
                    self.unended = true;
                    return;
                }
                let line_end = self.line[self.pos..]
                    .find('\n')
                    .map_or(self.line.len(), |n| self.pos + n);
                let mut line = &self.line[self.pos..line_end];
                if strip_tabs {
                    line = line.trim_start_matches('\t');
                }
                let last = line == delimiter;
                self.pos = (line_end + 1).min(self.line.len());
                if last {
                    self.token(start, line_end, TokenKind::String);
                    break;
                }
            }
        }
    }

    /// `;`, `&`, `|` and their kin.
    fn separator(&mut self, st: &mut State) {
        let at = self.pos;
        let dialect = self.syntax.dialect;
        let op = dialect
            .separators
            .iter()
            .find(|op| self.looking_at(op))
            .copied()
            .unwrap_or(";");
        self.pos += op.len();
        if op.starts_with(";;") || matches!(op, ";&" | ";|") {
            // The end of a `case` item; outside one, an error in both shells.
            if st.cases > 0 && !matches!(st.expect, Expect::Pattern { .. }) {
                self.token(at, self.pos, TokenKind::Operator);
                st.command(false);
                st.expect = Expect::Pattern {
                    started: false,
                    open: None,
                };
            } else {
                self.reject(at, self.pos);
                st.command(true);
            }
            return;
        }
        let error = st.need_command && (op != ";" || !dialect.empty_commands);
        if error {
            self.reject(at, self.pos);
        } else {
            self.token(at, self.pos, TokenKind::Operator);
        }
        st.command(true);
        // What comes after these is a command the line cannot end without.
        st.waiting = !error && matches!(op, "|" | "|&" | "&&" | "||");
    }

    /// A redirection's operator; the word after it is its target.
    fn redirection(&mut self, st: &mut State) {
        use Redirect::*;
        const OPERATORS: &[(&str, bool, Redirect)] = &[
            ("<<<", false, HereString),
            ("<<-", false, Heredoc { strip_tabs: true }),
            ("<<", false, Heredoc { strip_tabs: false }),
            ("<>", false, File),
            ("<&", false, Descriptor),
            ("<", false, File),
            (">>|", true, File),
            (">>!", true, File),
            (">>", false, File),
            (">&|", true, File),
            (">&!", true, File),
            (">&", false, Descriptor),
            (">|", false, File),
            (">!", true, File),
            (">", false, File),
            ("&>>", false, File),
            ("&>|", true, File),
            ("&>!", true, File),
            ("&>", false, File),
        ];
        let clobber_forms = self.syntax.dialect.clobber_forms;
        let (op, _, kind) = OPERATORS
            .iter()
            .find(|(op, clobber, _)| (clobber_forms || !clobber) && self.looking_at(op))
            .copied()
            .unwrap_or((">", false, File));
        let at = self.pos;
        self.pos += op.len();
        self.token(at, self.pos, TokenKind::Operator);
        st.redirect = Some(kind);
    }

    /// A word at the level of a list: a file descriptor before a redirection, or a word to
    /// classify.
    fn word_in_list(&mut self, st: &mut State) {
        if let Some(len) = self.descriptor() {
            self.token(self.pos, self.pos + len, TokenKind::Operator);
            self.pos += len;
            return;
        }
        let Scanned { index, closer } = self.word();
        // A `}` stuck to the end of a word may close a group.
        let closer = closer.filter(|&at| {
            self.syntax.dialect.brace_closes_anywhere && at > self.out.words[index].start
        });
        if let Some(at) = closer {
            let word = &mut self.out.words[index];
            word.end = at;
            word.text.pop();
        }
        self.classify(st, index);
        if let Some(at) = closer {
            self.token(at, at + 1, TokenKind::Keyword);
            self.close_group(st, at);
        }
    }

    /// The length of a file descriptor before a redirection, `2` of `2>` or `{fd}` of `{fd}>`,
    /// if one starts here.
    fn descriptor(&self) -> Option<usize> {
        let rest = &self.bytes[self.pos..];
        let len = if rest.first() == Some(&b'{') {
            let close = rest.iter().position(|&b| b == b'}')?;
            let name = &rest[1..close];
            let valid = !name.is_empty()
                && !name[0].is_ascii_digit()
                && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_');
            valid.then_some(close + 1)?
        } else {
            rest.iter().take_while(|b| b.is_ascii_digit()).count()
        };
        (len > 0 && matches!(rest.get(len), Some(b'<' | b'>'))).then_some(len)
    }

    /// Decides what the word just read is, from where it stands.
    fn classify(&mut self, st: &mut State, index: usize) {
        let line = self.line;
        let (start, end, quoted) = self.word_at(index);
        let raw = &line[start..end];
        if let Some(redirect) = st.redirect.take() {
            let role = match redirect {
                Redirect::File => Role::Redirect,
                Redirect::Heredoc { strip_tabs } => {
                    let delimiter = self.out.words[index].text.clone();
                    self.heredocs.push((delimiter, strip_tabs));
                    self.token(start, end, TokenKind::String);
                    Role::Other
                }
                Redirect::HereString => Role::Other,
                Redirect::Descriptor if raw == "-" || raw.bytes().all(|b| b.is_ascii_digit()) => {
                    Role::Other
                }
                Redirect::Descriptor => Role::Redirect,
            };
            self.set_role(index, role);
            return;
        }
        match st.expect {
            Expect::Command => self.command_word(st, index),
            Expect::Precommand { exec, takes } => {
                if raw.starts_with('-') && raw.len() > 1 {
                    self.set_role(index, Role::Argument);
                    self.token(start, end, TokenKind::Option);
                    st.expect = Expect::Precommand {
                        exec,
                        takes: exec && raw == "-a",
                    };
                } else if takes {
                    self.set_role(index, Role::Argument);
                    st.expect = Expect::Precommand { exec, takes: false };
                } else {
                    st.expect = Expect::Command;
                    self.command_word(st, index);
                    self.out.words[index].after_precommand = true;
                }
            }
            Expect::Argument => self.argument(st, index),
            Expect::LoopNames => match (raw, quoted) {
                ("in", false) => {
                    self.set_role(index, Role::Keyword);
                    self.out.words[index].command = false;
                    self.token(start, end, TokenKind::Keyword);
                    st.expect = Expect::LoopWords;
                }
                ("do", false) => self.keyword(st, index, "do"),
                _ => {
                    self.set_role(index, Role::Name);
                    self.token(start, end, TokenKind::Variable);
                }
            },
            Expect::LoopWords => self.set_role(index, Role::Argument),
            Expect::FunctionNames if raw == "{" && !quoted => self.keyword(st, index, "{"),
            Expect::FunctionNames => self.set_role(index, Role::Definition),
            Expect::CaseWord => {
                self.set_role(index, Role::Other);
                st.expect = Expect::CaseIn;
            }
            Expect::CaseIn if raw == "in" && !quoted => {
                self.set_role(index, Role::Keyword);
                self.out.words[index].command = false;
                self.token(start, end, TokenKind::Keyword);
                st.cases += 1;
                st.begin_body(Block::Case);
                st.expect = Expect::Pattern {
                    started: false,
                    open: None,
                };
            }
            Expect::CaseIn | Expect::Pattern { .. } => self.set_role(index, Role::Other),
            Expect::RepeatCount => {
                self.set_role(index, Role::Other);
                st.command(true);
            }
            Expect::Closed { brace } => {
                let short_forms = self.syntax.dialect.short_forms;
                match raw {
                    _ if quoted => self.argument(st, index),
                    "{" if short_forms => self.keyword(st, index, "{"),
                    "always" | "elif" | "else" if short_forms && brace => {
                        self.keyword(st, index, raw)
                    }
                    "}" | "do" => self.keyword(st, index, raw),
                    _ => self.argument(st, index),
                }
            }
        }
    }

    /// A word in command position: a keyword, an assignment, a coprocess's name, or the command.
    fn command_word(&mut self, st: &mut State, index: usize) {
        let line = self.line;
        let (start, end, quoted) = self.word_at(index);
        let raw = &line[start..end];
        if !quoted && self.syntax.dialect.keywords.contains(&raw) {
            self.keyword(st, index, raw);
            return;
        }
        self.after_head(st);
        if let Some((name_end, _)) = assignment(raw) {
            self.set_role(index, Role::Assignment);
            self.token(start, start + name_end, TokenKind::Variable);
            return;
        }
        if std::mem::take(&mut st.coproc) && self.coproc_name_follows() {
            self.set_role(index, Role::Name);
            self.token(start, end, TokenKind::Variable);
            return;
        }
        self.set_role(index, Role::Command);
        st.need_command = false;
        st.simple.push(index);
        st.expect = match self.out.words[index].text.as_str() {
            "command" | "builtin" => Expect::Precommand {
                exec: false,
                takes: false,
            },
            "exec" => Expect::Precommand {
                exec: true,
                takes: false,
            },
            _ => Expect::Argument,
        };
    }

    /// Whether the word after `coproc`'s next one makes that one its name: `coproc NAME { … }`.
    fn coproc_name_follows(&self) -> bool {
        let rest = self.line[self.pos..].trim_start_matches([' ', '\t']);
        if rest.starts_with(['{', '(']) {
            return true;
        }
        let next = rest
            .split(|c: char| c.is_ascii() && ends_word(c as u8))
            .next();
        next.is_some_and(|word| COMPOUND.contains(&word))
    }

    /// A reserved word in command position.
    fn keyword(&mut self, st: &mut State, index: usize, word: &str) {
        let (start, end, _) = self.word_at(index);
        self.set_role(index, Role::Keyword);
        self.token(start, end, TokenKind::Keyword);
        let short_forms = self.syntax.dialect.short_forms;
        match word {
            // These go on or end a block, or a group.
            "do" | "then" | "elif" | "else" | "fi" | "done" | "esac" | "end" | "}" | "always" => {}
            // A group straight after a block's head is its body, as in `for x in a; { … }`, or
            // the short form `if [[ … ]] { … }`; the group closes it.
            "{" => {
                if st
                    .blocks
                    .last()
                    .is_some_and(|open| !open.body && (open.words || short_forms))
                {
                    st.blocks.pop();
                }
            }
            _ => self.after_head(st),
        }
        match word {
            "{" => {
                st.command(true);
                st.groups.push(start);
            }
            "}" => self.close_group(st, start),
            "[[" => {
                self.test(start);
                st.closed(false);
            }
            "if" | "while" | "until" => {
                let block = if word == "if" { Block::If } else { Block::Loop };
                st.open(block, false, false);
                st.command(true);
            }
            "then" => {
                st.begin_body(Block::If);
                st.command(true);
            }
            "do" => {
                st.begin_body(Block::Loop);
                st.command(true);
            }
            "case" => {
                st.open(Block::Case, false, false);
                st.expect = Expect::CaseWord;
                st.need_command = false;
            }
            "for" | "select" | "foreach" => {
                // `foreach` has no other form: only `end` closes it.
                if word == "foreach" {
                    st.open(Block::Foreach, true, true);
                } else {
                    st.open(Block::Loop, false, true);
                }
                st.expect = Expect::LoopNames;
                st.need_command = false;
            }
            "function" => {
                st.expect = Expect::FunctionNames;
                st.need_command = false;
            }
            "repeat" => {
                st.open(Block::Loop, false, true);
                st.expect = Expect::RepeatCount;
                st.need_command = false;
            }
            "time" if self.syntax.dialect.time_is_precommand => {
                st.command(true);
                st.expect = Expect::Precommand {
                    exec: false,
                    takes: false,
                };
            }
            "coproc" => {
                st.command(true);
                st.coproc = true;
            }
            "fi" | "done" | "esac" | "end" => {
                if word == "esac" {
                    st.cases = st.cases.saturating_sub(1);
                }
                let block = match word {
                    "fi" => Block::If,
                    "done" => Block::Loop,
                    "esac" => Block::Case,
                    _ => Block::Foreach,
                };
                self.close_block(st, block);
                st.closed(false);
            }
            _ => st.command(true),
        }
    }

    /// A command where a block's head of words ended: with short forms, the body, which ends the
    /// block with it (`for x (a b) print $x`); without, an error, as `do` must come first.
    fn after_head(&mut self, st: &mut State) {
        if st
            .blocks
            .last()
            .is_some_and(|open| open.words && !open.body)
        {
            if self.syntax.dialect.short_forms {
                st.blocks.pop();
            } else {
                self.rejected = true;
            }
        }
    }

    /// A keyword that closes `block`: the innermost one open must be such a block, its body
    /// begun. With short forms, blocks never past their head are ones that ended on their own.
    fn close_block(&mut self, st: &mut State, block: Block) {
        let short_forms = self.syntax.dialect.short_forms;
        while let Some(open) = st.blocks.pop() {
            if open.block == block && open.body {
                return;
            }
            if !short_forms || open.body {
                break;
            }
        }
        self.rejected = true;
    }

    /// A `}` at `at` closes the innermost group; with none open, both shells reject it.
    fn close_group(&mut self, st: &mut State, at: usize) {
        match st.groups.pop() {
            Some(open) => self.pair((open, open + 1), (at, at + 1)),
            None => self.reject(at, at + 1),
        }
        st.closed(true);
    }

    /// An argument of the command, or a `}` closing a group where it may.
    fn argument(&mut self, st: &mut State, index: usize) {
        let line = self.line;
        let (start, end, quoted) = self.word_at(index);
        let raw = &line[start..end];
        if self.syntax.dialect.brace_closes_anywhere && raw == "}" && !quoted {
            self.set_role(index, Role::Keyword);
            self.out.words[index].command = false;
            self.token(start, end, TokenKind::Keyword);
            self.close_group(st, start);
            return;
        }
        self.set_role(index, Role::Argument);
        st.simple.push(index);
        if raw.starts_with('-') && raw.len() > 1 && !st.options_done {
            self.token(start, end, TokenKind::Option);
            st.options_done = raw == "--";
        }
    }

    /// Where the `)` of an empty pair of parentheses starting here is, if they are: `()`.
    fn empty_parens(&self) -> Option<usize> {
        let mut i = self.pos + 1;
        while matches!(self.bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        (self.bytes.get(i) == Some(&b')')).then_some(i)
    }

    /// A `(` between words: a function definition's `()`, a subshell or an arithmetic command,
    /// a zsh loop's word list, or the start of an argument.
    fn open_paren(&mut self, st: &mut State) {
        let at = self.pos;
        let dialect = self.syntax.dialect;
        if let Some(close) = self.empty_parens() {
            let definition = match st.expect {
                // `name () …`, or in zsh `a b () …`: the words so far are the names.
                Expect::Argument => {
                    !st.simple.is_empty()
                        && st.simple.iter().all(|&i| {
                            let word = &self.out.words[i];
                            !word.quoted && !word.expands
                        })
                }
                Expect::FunctionNames => true,
                // An anonymous function, `() { … } args`.
                Expect::Command => dialect.anonymous_functions && st.simple.is_empty(),
                _ => false,
            };
            if definition {
                for i in std::mem::take(&mut st.simple) {
                    self.set_role(i, Role::Definition);
                }
                self.token(at, at + 1, TokenKind::Operator);
                self.token(close, close + 1, TokenKind::Operator);
                self.pair((at, at + 1), (close, close + 1));
                self.pos = close + 1;
                st.command(true);
                return;
            }
        }
        match st.expect {
            Expect::Command | Expect::Precommand { .. } => {
                self.after_head(st);
                if self.at(1) == Some(b'(') && self.arithmetic(at, 2, b'(', b')', true) {
                    st.closed(false);
                    return;
                }
                self.pos += 1;
                self.token(at, at + 1, TokenKind::Operator);
                match self.list(End::Paren) {
                    Some(close) => {
                        self.token(close, close + 1, TokenKind::Operator);
                        self.pair((at, at + 1), (close, close + 1));
                    }
                    None => self.left_open(at, at + 1),
                }
                st.closed(false);
            }
            // `for ((i = 0; i < 3; i++))`.
            Expect::LoopNames
                if self.at(1) == Some(b'(') && self.arithmetic(at, 2, b'(', b')', true) =>
            {
                st.command(false);
            }
            // The short form `for x (a b c) …`.
            Expect::LoopNames if dialect.short_forms => {
                self.pos += 1;
                self.token(at, at + 1, TokenKind::Operator);
                loop {
                    while matches!(self.peek(), Some(b' ' | b'\t' | b'\n')) {
                        self.pos += 1;
                    }
                    match self.peek() {
                        None => {
                            self.left_open(at, at + 1);
                            break;
                        }
                        _ if self.closes_backquote() => {
                            self.left_open(at, at + 1);
                            break;
                        }
                        Some(b')') => {
                            let close = self.pos;
                            self.pos += 1;
                            self.token(close, close + 1, TokenKind::Operator);
                            self.pair((at, at + 1), (close, close + 1));
                            break;
                        }
                        Some(c) if ends_word(c) => self.pos += 1,
                        Some(_) => {
                            let index = self.word().index;
                            self.set_role(index, Role::Argument);
                        }
                    }
                }
                st.command(false);
            }
            // An argument starting with `(`: a glob group (`(#i)readme`, `(a|b).txt`).
            _ => self.word_in_list(st),
        }
    }

    /// An arithmetic expression whose `open_len`-byte opener starts at `at`, up to `close` (or
    /// `))` when `double`). Returns false, reading nothing, when a lone `)` shows it was
    /// something else.
    fn arithmetic(
        &mut self,
        at: usize,
        open_len: usize,
        open: u8,
        close: u8,
        double: bool,
    ) -> bool {
        let inside = at + open_len;
        match self.arithmetic_end(inside, open, close, double) {
            Ok(end) => {
                let close_len = if double { 2 } else { 1 };
                self.token(at, inside, TokenKind::Operator);
                self.token(end, end + close_len, TokenKind::Operator);
                self.pair((at, inside), (end, end + close_len));
                self.parameters(inside, end);
                self.pos = end + close_len;
                true
            }
            Err(Unended::Line) => {
                self.parameters(inside, self.line.len());
                self.pos = self.line.len();
                self.left_open(at, inside);
                true
            }
            Err(Unended::Mismatch) => false,
        }
    }

    /// Where the arithmetic expression from `from` ends.
    fn arithmetic_end(
        &self,
        from: usize,
        open: u8,
        close: u8,
        double: bool,
    ) -> Result<usize, Unended> {
        let mut depth = 0;
        let mut i = from;
        while let Some(&c) = self.bytes.get(i) {
            match c {
                b'\\' => i += 1,
                b'\'' | b'"' => {
                    let quote = c;
                    i += 1;
                    while self.bytes.get(i).is_some_and(|&b| b != quote) {
                        i += 1;
                    }
                }
                _ if c == open => depth += 1,
                _ if c == close && depth > 0 => depth -= 1,
                _ if c == close => {
                    if !double || self.bytes.get(i + 1) == Some(&close) {
                        return Ok(i);
                    }
                    return Err(Unended::Mismatch);
                }
                _ => {}
            }
            i += 1;
        }
        Err(Unended::Line)
    }

    /// Marks the parameters between `from` and `to`, inside arithmetic.
    fn parameters(&mut self, from: usize, to: usize) {
        let mut i = from;
        while i < to {
            if self.bytes[i] == b'$' {
                let name = self.bytes[i + 1..to]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                    .count();
                if name > 0 {
                    self.token(i, i + 1 + name, TokenKind::Variable);
                    i += name;
                }
            }
            i += 1;
        }
    }

    /// The test after `[[`, which starts at `open`, up to `]]`.
    fn test(&mut self, open: usize) {
        let mut regex = false;
        loop {
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\n')) {
                self.pos += 1;
            }
            let at = self.pos;
            match self.peek() {
                None => {
                    self.left_open(open, open + 2);
                    return;
                }
                _ if self.closes_backquote() => {
                    self.left_open(open, open + 2);
                    return;
                }
                Some(b'\\') if self.at(1) == Some(b'\n') => self.pos += 2,
                Some(b'&' | b'|' | b';' | b'<' | b'>' | b'(' | b')') => {
                    let len = if self.looking_at("&&") || self.looking_at("||") {
                        2
                    } else {
                        1
                    };
                    self.pos += len;
                    self.token(at, self.pos, TokenKind::Operator);
                }
                // bash reads the regular expression after `=~` up to a blank outside
                // parentheses, `|` and all.
                Some(_) if regex => {
                    regex = false;
                    let mut depth = 0usize;
                    let start = self.pos;
                    let mut text = String::new();
                    while let Some(c) = self.peek() {
                        match c {
                            b' ' | b'\t' | b'\n' if depth == 0 => break,
                            b'(' => depth += 1,
                            b')' => depth = depth.saturating_sub(1),
                            _ => {}
                        }
                        self.take_char(&mut text);
                    }
                    self.out.words.push(Word {
                        start,
                        end: self.pos,
                        text,
                        quoted: false,
                        expands: true,
                        command: false,
                        after_precommand: false,
                        role: Role::Other,
                    });
                }
                Some(_) => {
                    let index = self.word().index;
                    let (start, end, quoted) = self.word_at(index);
                    let raw = &self.line[start..end];
                    if raw == "]]" && !quoted {
                        self.set_role(index, Role::Keyword);
                        self.out.words[index].command = false;
                        self.token(start, end, TokenKind::Keyword);
                        self.pair((open, open + 2), (start, end));
                        return;
                    }
                    if raw == "=~" && self.syntax.dialect.bare_regex {
                        regex = true;
                        self.set_role(index, Role::Other);
                        self.token(start, end, TokenKind::Operator);
                        continue;
                    }
                    self.set_role(index, Role::Argument);
                    if raw.starts_with('-') && raw.len() > 1 {
                        self.token(start, end, TokenKind::Option);
                    }
                }
            }
        }
    }

    /// In a `case` pattern: reads what belongs to it, or returns false for the list to.
    fn pattern(&mut self, st: &mut State) -> bool {
        let Expect::Pattern { started, open } = st.expect else {
            return false;
        };
        let at = self.pos;
        match self.peek() {
            Some(b'(') if !started => {
                self.pos += 1;
                self.token(at, at + 1, TokenKind::Operator);
                st.expect = Expect::Pattern {
                    started: true,
                    open: Some(at),
                };
            }
            Some(b'|') => {
                self.pos += 1;
                self.token(at, at + 1, TokenKind::Operator);
            }
            Some(b')') => {
                self.pos += 1;
                self.token(at, at + 1, TokenKind::Operator);
                if let Some(open) = open {
                    self.pair((open, open + 1), (at, at + 1));
                }
                st.command(true);
            }
            Some(b'\n' | b'#') | None => return false,
            Some(c) if ends_word(c) || self.closes_backquote() => return false,
            Some(_) => {
                let index = self.word().index;
                let (start, end, quoted) = self.word_at(index);
                if !started && &self.line[start..end] == "esac" && !quoted {
                    self.keyword(st, index, "esac");
                } else {
                    self.set_role(index, Role::Other);
                    st.expect = Expect::Pattern {
                        started: true,
                        open,
                    };
                }
            }
        }
        true
    }

    /// Reads one word, with the quotes, parameters and substitutions in it.
    fn word(&mut self) -> Scanned {
        let start = self.pos;
        let index = self.out.words.len();
        self.out.words.push(Word {
            start,
            end: start,
            text: String::new(),
            quoted: false,
            expands: false,
            command: false,
            after_precommand: false,
            role: Role::Other,
        });
        let equals = self.syntax.dialect.equals_expansion;
        let mut text = String::new();
        let mut quoted = false;
        let mut expands = false;
        // `{` of the word's own open, and a `}` that closes none of them, if it ends the word.
        let mut braces = 0usize;
        let mut closer = None;

        // Process substitution: `<(…)`, `>(…)`, and where known `=(…)`.
        if (matches!(self.peek(), Some(b'<' | b'>')) || equals && self.peek() == Some(b'='))
            && self.at(1) == Some(b'(')
        {
            self.substitution(start, 2);
            expands = true;
        }
        while let Some(c) = self.peek() {
            let at = self.pos;
            if ends_word(c) || c == b'`' && self.backquotes > 0 {
                break;
            }
            closer = None;
            match c {
                b'(' => {
                    let so_far = &self.line[start..at];
                    if !so_far.is_empty()
                        && assignment(so_far).is_some_and(|(_, eq_end)| eq_end == so_far.len())
                    {
                        self.array(at);
                    } else if !so_far.is_empty() && self.empty_parens().is_some() {
                        // `name()`: the list reads the definition.
                        break;
                    } else {
                        self.glob_group(&mut text);
                    }
                    expands = true;
                }
                b'\\' => {
                    quoted = true;
                    self.pos += 1;
                    match self.peek() {
                        Some(b'\n') => self.pos += 1,
                        Some(_) => self.take_char(&mut text),
                        // A backslash at the end joins the next line on: the shell asks for it.
                        None => self.unended = true,
                    }
                }
                b'\'' => {
                    quoted = true;
                    self.single_quoted(&mut text, at, false);
                }
                b'"' => {
                    quoted = true;
                    self.double_quoted(&mut text, &mut expands, at, at + 1);
                }
                b'$' => self.dollar(&mut text, &mut quoted, &mut expands, false),
                b'`' => {
                    expands = true;
                    self.backquoted(at);
                    text.push_str(&self.line[at..self.pos]);
                }
                b'{' => {
                    braces += 1;
                    expands = true;
                    self.take_char(&mut text);
                }
                b'}' => {
                    if braces > 0 {
                        braces -= 1;
                    } else {
                        closer = Some(at);
                    }
                    self.take_char(&mut text);
                }
                b'*' | b'?' | b'[' => {
                    expands = true;
                    self.take_char(&mut text);
                }
                // `~user`, `~+`, `~-`: someone's home, or a directory of the stack.
                b'~' if at == start => {
                    expands |= self
                        .at(1)
                        .is_some_and(|next| next != b'/' && !ends_word(next));
                    self.take_char(&mut text);
                }
                // History expansion: `!!`, `!$`, `!git`.
                b'!' if at == start => {
                    expands |= self
                        .at(1)
                        .is_some_and(|next| !ends_word(next) && next != b'=' && next != b'(');
                    self.take_char(&mut text);
                }
                // `=cmd`, the path of a command, where known.
                b'=' if at == start && equals => {
                    expands |= self.at(1).is_some_and(|next| !ends_word(next));
                    self.take_char(&mut text);
                }
                _ => self.take_char(&mut text),
            }
        }
        let word = &mut self.out.words[index];
        word.end = self.pos;
        word.text = text;
        word.quoted = quoted;
        word.expands = expands;
        Scanned { index, closer }
    }

    /// `'…'`, or with `ansi` `$'…'`, where a backslash escapes, starting at `at`.
    fn single_quoted(&mut self, text: &mut String, at: usize, ansi: bool) {
        let open_end = at + if ansi { 2 } else { 1 };
        self.pos = open_end;
        while let Some(c) = self.peek() {
            match c {
                b'\'' => {
                    let close = self.pos;
                    self.pos += 1;
                    self.token(at, self.pos, TokenKind::String);
                    self.pair((at, open_end), (close, close + 1));
                    return;
                }
                b'\\' if ansi && self.at(1).is_some() => {
                    self.pos += 1;
                    self.take_char(text);
                }
                _ => self.take_char(text),
            }
        }
        self.token(at, self.pos, TokenKind::String);
        self.left_open(at, open_end);
    }

    /// `"…"` from `at`, its opening ending at `open_end` (`$"…"` has two characters), with the
    /// parameters and substitutions in it.
    fn double_quoted(&mut self, text: &mut String, expands: &mut bool, at: usize, open_end: usize) {
        self.pos = open_end;
        let mut quoted = true;
        while let Some(c) = self.peek() {
            match c {
                b'"' => {
                    let close = self.pos;
                    self.pos += 1;
                    self.token(at, self.pos, TokenKind::String);
                    self.pair((at, open_end), (close, close + 1));
                    return;
                }
                b'\\' => match self.at(1) {
                    Some(escaped @ (b'"' | b'\\' | b'$' | b'`')) => {
                        text.push(escaped as char);
                        self.pos += 2;
                    }
                    Some(b'\n') => self.pos += 2,
                    _ => {
                        text.push('\\');
                        self.pos += 1;
                    }
                },
                b'$' => self.dollar(text, &mut quoted, expands, true),
                b'`' if self.backquotes == 0 => {
                    *expands = true;
                    let start = self.pos;
                    self.backquoted(start);
                    text.push_str(&self.line[start..self.pos]);
                }
                _ => self.take_char(text),
            }
        }
        self.token(at, self.pos, TokenKind::String);
        self.left_open(at, open_end);
    }

    /// What starts with `$`: a parameter, a substitution, arithmetic, or a quote.
    fn dollar(
        &mut self,
        text: &mut String,
        quoted: &mut bool,
        expands: &mut bool,
        in_quotes: bool,
    ) {
        let at = self.pos;
        match self.at(1) {
            Some(b'(') => {
                *expands = true;
                if self.at(2) != Some(b'(') || !self.arithmetic(at, 3, b'(', b')', true) {
                    self.substitution(at, 2);
                }
            }
            Some(b'{') => {
                *expands = true;
                self.parameter(at);
            }
            Some(b'[') => {
                *expands = true;
                if !self.arithmetic(at, 2, b'[', b']', false) {
                    self.pos = at + 1;
                }
            }
            Some(b'\'') if !in_quotes => {
                *quoted = true;
                self.single_quoted(text, at, true);
                return;
            }
            Some(b'"') if !in_quotes => {
                *quoted = true;
                self.double_quoted(text, expands, at, at + 2);
                return;
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                *expands = true;
                let name = self.bytes[at + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                    .count();
                self.pos = at + 1 + name;
                self.token(at, self.pos, TokenKind::Variable);
            }
            Some(b'0'..=b'9' | b'?' | b'$' | b'#' | b'!' | b'@' | b'*' | b'-') => {
                *expands = true;
                self.pos = at + 2;
                self.token(at, self.pos, TokenKind::Variable);
            }
            _ => {
                text.push('$');
                self.pos += 1;
                return;
            }
        }
        text.push_str(&self.line[at..self.pos]);
    }

    /// A substitution whose opener of `open_len` bytes (`$(`, `<(`) starts at `at`: commands
    /// up to `)`.
    fn substitution(&mut self, at: usize, open_len: usize) {
        self.pos = at + open_len;
        self.token(at, self.pos, TokenKind::Operator);
        match self.list(End::Paren) {
            Some(close) => {
                self.token(close, close + 1, TokenKind::Operator);
                self.pair((at, at + open_len), (close, close + 1));
            }
            None => self.left_open(at, at + open_len),
        }
    }

    /// A backquote substitution starting at `at`.
    fn backquoted(&mut self, at: usize) {
        self.pos = at + 1;
        self.token(at, at + 1, TokenKind::Operator);
        self.backquotes += 1;
        let close = self.list(End::Backquote);
        self.backquotes -= 1;
        match close {
            Some(close) => {
                self.token(close, close + 1, TokenKind::Operator);
                self.pair((at, at + 1), (close, close + 1));
            }
            None => self.left_open(at, at + 1),
        }
    }

    /// `${…}` starting at `at`, with any quotes and substitutions in it.
    fn parameter(&mut self, at: usize) {
        self.pos = at + 2;
        let mut depth = 1;
        let mut scratch = String::new();
        let (mut quoted, mut expands) = (false, false);
        while let Some(c) = self.peek() {
            match c {
                b'}' => {
                    depth -= 1;
                    self.pos += 1;
                    if depth == 0 {
                        let close = self.pos - 1;
                        self.token(at, self.pos, TokenKind::Variable);
                        self.pair((at, at + 2), (close, self.pos));
                        return;
                    }
                }
                b'{' => {
                    depth += 1;
                    self.pos += 1;
                }
                b'\\' => self.pos = (self.pos + 2).min(self.line.len()),
                b'\'' => self.single_quoted(&mut scratch, self.pos, false),
                b'"' => self.double_quoted(&mut scratch, &mut expands, self.pos, self.pos + 1),
                b'$' => self.dollar(&mut scratch, &mut quoted, &mut expands, true),
                b'`' if self.backquotes == 0 => self.backquoted(self.pos),
                _ => self.pos += 1,
            }
        }
        self.token(at, self.pos, TokenKind::Variable);
        self.left_open(at, at + 2);
    }

    /// The elements of an array assigned with `NAME=(…)`, whose `(` is at `at`.
    fn array(&mut self, at: usize) {
        self.pos = at + 1;
        self.token(at, at + 1, TokenKind::Operator);
        loop {
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\n')) {
                self.pos += 1;
            }
            match self.peek() {
                None => {
                    self.left_open(at, at + 1);
                    return;
                }
                _ if self.closes_backquote() => {
                    self.left_open(at, at + 1);
                    return;
                }
                Some(b')') => {
                    let close = self.pos;
                    self.pos += 1;
                    self.token(close, close + 1, TokenKind::Operator);
                    self.pair((at, at + 1), (close, close + 1));
                    return;
                }
                Some(b'#') if self.syntax.comments => {
                    let stop = self.line[self.pos..]
                        .find('\n')
                        .map_or(self.line.len(), |n| self.pos + n);
                    self.token(self.pos, stop, TokenKind::Comment);
                    self.pos = stop;
                }
                // `;`, `&`, `|`, `<` and `>` have no place in an array.
                Some(c) if ends_word(c) => {
                    self.reject(self.pos, self.pos + 1);
                    self.pos += 1;
                }
                Some(_) => {
                    let index = self.word().index;
                    self.set_role(index, Role::Other);
                }
            }
        }
    }

    /// A glob group in a word, from its `(` to the matching `)`: zsh's `*(.)`, `(#i)`,
    /// `(a|b)`, bash's extended globs `@(a|b)`. Unclosed, it runs to the end of the line.
    fn glob_group(&mut self, text: &mut String) {
        let at = self.pos;
        let mut depth = 0usize;
        while let Some(c) = self.peek() {
            match c {
                b'\n' => break,
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        self.take_char(text);
                        self.pair((at, at + 1), (self.pos - 1, self.pos));
                        return;
                    }
                }
                b'\\' if self.at(1).is_some_and(|next| next != b'\n') => {
                    self.pos += 1;
                }
                b'\'' | b'"' => {
                    let quote = c;
                    self.take_char(text);
                    while self.peek().is_some_and(|b| b != quote) {
                        self.take_char(text);
                    }
                    if self.peek().is_none() {
                        return;
                    }
                }
                _ => {}
            }
            self.take_char(text);
        }
    }
}

/// Whether `word`, as typed, assigns a variable: `NAME=…`, `NAME+=…`, `NAME[key]=…`. Returns
/// where the name ends and where the `=` does.
fn assignment(word: &str) -> Option<(usize, usize)> {
    let bytes = word.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() && bytes[0] != b'_' {
        return None;
    }
    let name_end = bytes
        .iter()
        .position(|b| !b.is_ascii_alphanumeric() && *b != b'_')?;
    let mut i = name_end;
    if bytes[i] == b'[' {
        i += bytes[i..].iter().position(|&b| b == b']')? + 1;
    }
    if bytes.get(i) == Some(&b'+') {
        i += 1;
    }
    (bytes.get(i) == Some(&b'=')).then_some((name_end, i + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::shell::testing::{bash, zsh};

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
            split("ls -l | grep x&&make;cd ..\n(vim a) b"),
            ["ls*", "-l", "grep*", "x", "make*", "cd*", "..", "vim*", "a", "b"]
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
        let all = words(r#"echo $HOME "$x" '$y' *.rs {a,b} `date` ~/x ~root !! a!b"#);
        let expands: Vec<bool> = all.iter().map(|w| w.expands).collect();
        // The command in backquotes is a word of its own, after the one holding it.
        assert_eq!(
            expands,
            [false, true, true, false, true, true, true, false, false, true, true, false]
        );
    }

    #[test]
    fn assignments_and_redirections_keep_the_command_expected() {
        assert_eq!(split("FOO=1 BAR=x make"), ["FOO=1", "BAR=x", "make*"]);
        assert_eq!(split("< in sort > out"), ["in", "sort*", "out"]);
        assert_eq!(split("cmd 2>&1 >| log x"), ["cmd*", "1", "log", "x"]);
        assert_eq!(split("cmd &> log; next"), ["cmd*", "log", "next*"]);
        assert_eq!(split("a=1"), ["a=1"]);
        assert_eq!(split("1a=1 x"), ["1a=1*", "x"]);
        assert_eq!(
            split("a+=x b[1]=y c[k]+=z ls"),
            ["a+=x", "b[1]=y", "c[k]+=z", "ls*"]
        );
        assert_eq!(split("exec {fd}>out 3<in"), ["exec*", "out", "in"]);
    }

    #[test]
    fn comments_run_to_the_end_of_their_line() {
        assert_eq!(split("ls # list it\npwd"), ["ls*", "pwd*"]);
        assert_eq!(split("echo a#b"), ["echo*", "a#b"]);
        // zsh reads `#` as a comment only with `interactivecomments`.
        let zsh = zsh();
        assert_eq!(lex("ls # it", &zsh).words.len(), 3);
        let on = Syntax {
            comments: true,
            ..zsh
        };
        assert_eq!(lex("ls # it", &on).words.len(), 1);
    }


    /// The words of `line` that are commands to look up.
    fn commands(line: &str, syntax: Syntax) -> Vec<String> {
        lex(line, &syntax)
            .words
            .into_iter()
            .filter(|w| w.role == Role::Command)
            .map(|w| w.text)
            .collect()
    }

    /// What of `line` is coloured as `kind`.
    fn coloured(line: &str, syntax: Syntax, kind: TokenKind) -> Vec<&str> {
        let mut tokens = lex(line, &syntax).tokens;
        tokens.sort_by_key(|t| t.start);
        tokens
            .into_iter()
            .filter(|t| t.kind == kind)
            .map(|t| &line[t.start..t.end])
            .collect()
    }

    fn errors(line: &str, syntax: Syntax) -> Vec<&str> {
        coloured(line, syntax, TokenKind::Error)
    }

    #[test]
    fn tokens_are_coloured_by_kind() {
        let line = r#"FOO=1 if ls -la "$HOME/x" 'y' | grep -- -v > out; then :; fi # c"#;
        let bash = bash();
        assert_eq!(
            coloured(line, bash, TokenKind::Keyword),
            ["if", "then", "fi"]
        );
        assert_eq!(coloured(line, bash, TokenKind::Option), ["-la", "--"]);
        assert_eq!(
            coloured(line, bash, TokenKind::String),
            [r#""$HOME/x""#, "'y'"]
        );
        assert_eq!(coloured(line, bash, TokenKind::Variable), ["FOO", "$HOME"]);
        assert_eq!(
            coloured(line, bash, TokenKind::Operator),
            ["|", ">", ";", ";"]
        );
        assert_eq!(coloured(line, bash, TokenKind::Comment), ["# c"]);
        assert_eq!(commands(line, bash), ["ls", "grep", ":"]);
        assert!(errors(line, bash).is_empty());
    }

    #[test]
    fn substitutions_nest_with_their_own_quoting() {
        for line in [
            r#"echo "$(echo ")")""#,
            r#"echo "$(echo "a b")" `date` "x `pwd` y""#,
            r#"echo "${x:-"d e"}" ${x#"}"} ${x:-'}'}"#,
            "echo $(( 1 + (2 * $n) )) $[1|2] $(ls <(sort a) >(cat))",
            r"echo $'it\'s'",
            "x=$((echo a); echo b)",
            "((cd /); make)",
            "for ((i = 0; i < 3; i++)); do echo $i; done",
            "(( i++ )) && ls",
        ] {
            for syntax in [bash(), zsh()] {
                assert!(
                    errors(line, syntax).is_empty(),
                    "{line}: {:?}",
                    errors(line, syntax)
                );
            }
        }
        assert_eq!(commands(r#"a "$(git st)" `b`"#, bash()), ["a", "git", "b"]);
        assert_eq!(commands("x=$((echo a); echo b)", bash()), ["echo", "echo"]);
        assert_eq!(commands("((cd /); make)", bash()), ["cd", "make"]);
        assert!(commands("(( i++ )); for ((;;)); do :; done", bash()) == [":"]);
    }

    #[test]
    fn structures_put_commands_only_where_they_go() {
        let both = [
            ("for x in a b; do echo $x; done", vec!["echo"]),
            ("select x in a b; do echo; done", vec!["echo"]),
            (
                "case $x in a|b) ls;; (c) pwd;; *) ;; esac",
                vec!["ls", "pwd"],
            ),
            ("case $x in\n  a) ls\nesac\nwho", vec!["ls", "who"]),
            ("f () { ls; }; f", vec!["ls", "f"]),
            ("function f { ls; }", vec!["ls"]),
            ("function f () ls", vec!["ls"]),
            ("a=(x y) b+=(z) ls", vec!["ls"]),
            (
                "typeset -A h=( k v ); local -a a=(x)",
                vec!["typeset", "local"],
            ),
            ("[[ $x =~ ^(a|b)$ ]] && ls", vec!["ls"]),
            ("[[ -f x && ( -d y || ! -e z ) ]]", vec![]),
            ("ls *(.) @(a|b) !(c)", vec!["ls"]),
            (
                "cat <<EOF | grep x\nit's\nEOF\nls",
                vec!["cat", "grep", "ls"],
            ),
            (
                "cat << 'E F' <<-\\X\nnot\nE F\n\tnor\n\tX\nls",
                vec!["cat", "ls"],
            ),
            ("cat <<< 'here' >&2 2>&- &>> log", vec!["cat"]),
            (
                "command -v git; exec -a name ls; builtin echo",
                vec!["command", "git", "exec", "ls", "builtin", "echo"],
            ),
            ("! grep -q x f && time ls", vec!["grep", "ls"]),
            ("x=1 y=2", vec![]),
            (
                "if true; then a; elif b; then c; else d; fi",
                vec!["true", "a", "b", "c", "d"],
            ),
            ("while read -r l; do e; done < in", vec!["read", "e"]),
            ("{ ls; } > out", vec!["ls"]),
            ("ls \\\n  -l; pwd", vec!["ls", "pwd"]),
        ];
        for (line, expected) in both {
            for syntax in [bash(), zsh()] {
                assert_eq!(commands(line, syntax), expected, "{line} in {syntax:?}");
                assert!(
                    errors(line, syntax).is_empty(),
                    "{line}: {:?}",
                    errors(line, syntax)
                );
            }
        }
        let bash_only = [
            ("[[ $x =~ a|b ]] && ls", vec!["ls"]),
            ("time -p ls", vec!["ls"]),
            ("coproc mycop { cat; }", vec!["cat"]),
            ("coproc cat", vec!["cat"]),
            ("case $x in a) ls;;& b) pwd;; esac", vec!["ls", "pwd"]),
        ];
        for (line, expected) in bash_only {
            assert_eq!(commands(line, bash()), expected, "{line}");
            assert!(
                errors(line, bash()).is_empty(),
                "{line}: {:?}",
                errors(line, bash())
            );
        }
        let zsh_only = [
            ("for x (a b) echo $x", vec!["echo"]),
            ("for x y (a b c d) { echo $x }", vec!["echo"]),
            ("foreach x (a b) echo $x; end", vec!["echo"]),
            ("select x (a b) ls", vec!["ls"]),
            (
                "if [[ -n $x ]] { echo y } elif [[ c ]] { d } else { e }",
                vec!["echo", "d", "e"],
            ),
            ("while (( i-- )) { ls }", vec!["ls"]),
            ("{ a } always { b }", vec!["a", "b"]),
            ("{ echo a}; f() { echo x}", vec!["echo", "echo"]),
            ("() { echo $1 } a", vec!["echo"]),
            ("function { echo }", vec!["echo"]),
            ("f g () { ls }", vec!["ls"]),
            ("repeat 3 ls", vec!["ls"]),
            ("ls (#i)readme (a|b).txt *(om[1,3])", vec!["ls"]),
            ("sleep 1 &| echo; a &! b", vec!["sleep", "echo", "a", "b"]),
            ("echo x >>| f >! g &>| h", vec!["echo"]),
            ("diff =(ls) <(ls -a)", vec!["diff", "ls", "ls"]),
            ("noglob ls *; nocorrect cd x", vec!["ls", "cd"]),
            ("ls # not a comment", vec!["ls"]),
            ("ls; ; pwd", vec!["ls", "pwd"]),
        ];
        for (line, expected) in zsh_only {
            assert_eq!(commands(line, zsh()), expected, "{line}");
            assert!(
                errors(line, zsh()).is_empty(),
                "{line}: {:?}",
                errors(line, zsh())
            );
        }
    }

    #[test]
    fn commands_run_through_command_builtin_or_exec_are_marked() {
        for syntax in [bash(), zsh()] {
            let lexed = lex(
                "command -p gco; builtin echo; exec -a x ls; gco; sudo gco",
                &syntax,
            );
            let marked: Vec<(&str, bool)> = lexed
                .words
                .iter()
                .filter(|w| w.role == Role::Command)
                .map(|w| (w.text.as_str(), w.after_precommand))
                .collect();
            assert_eq!(
                marked,
                [
                    ("command", false),
                    ("gco", true),
                    ("builtin", false),
                    ("echo", true),
                    ("exec", false),
                    ("ls", true),
                    ("gco", false),
                    ("sudo", false),
                ],
                "{syntax:?}"
            );
        }
    }

    #[test]
    fn names_are_not_commands() {
        let lexed = lex(
            "for i in 1; do :; done; f() { :; }; coproc c { :; }",
            &bash(),
        );
        let named: Vec<(&str, Role)> = lexed
            .words
            .iter()
            .filter(|w| matches!(w.role, Role::Name | Role::Definition))
            .map(|w| (w.text.as_str(), w.role))
            .collect();
        assert_eq!(
            named,
            [
                ("i", Role::Name),
                ("f", Role::Definition),
                ("c", Role::Name)
            ]
        );
    }

    #[test]
    fn errors_are_what_the_shells_reject() {
        for syntax in [bash(), zsh()] {
            for (line, expected) in [
                ("echo 'abc", vec!["'"]),
                ("echo \"abc", vec!["\""]),
                ("echo `ls", vec!["`"]),
                ("echo $(ls", vec!["$("]),
                ("echo ${x", vec!["${"]),
                ("(ls", vec!["("]),
                ("cat <(ls", vec!["<("]),
                ("a=(1 2", vec!["("]),
                ("x=$((1+2", vec!["$(("]),
                ("echo $[1", vec!["$["]),
                ("[[ -f x", vec!["[["]),
                ("{ echo hi", vec!["{"]),
                ("ls )", vec![")"]),
                ("}", vec!["}"]),
                ("| ls", vec!["|"]),
                ("& ls", vec!["&"]),
                ("ls | | x", vec!["|"]),
                ("ls && && x", vec!["&&"]),
                ("ls & & x", vec!["&"]),
                ("ls ;; x", vec![";;"]),
                ("ls\n| grep", vec!["|"]),
            ] {
                assert_eq!(errors(line, syntax), expected, "{line} in {syntax:?}");
            }
            // Unfinished is not wrong.
            for line in [
                "ls |",
                "ls &&",
                "ls ||\n",
                "cat <<EOF\nnever ends",
                "case x in",
                "if x; then",
            ] {
                assert!(errors(line, syntax).is_empty(), "{line} in {syntax:?}");
            }
        }
        // bash rejects an empty command before `;`; zsh does not.
        for line in ["; ls", "ls ; ; x", "ls & ; x", "if x; then; y; fi"] {
            assert_eq!(errors(line, bash()), [";"], "{line}");
            assert!(errors(line, zsh()).is_empty(), "{line}");
        }
        // zsh closes a group with any `}`, and rejects one with no group open.
        assert_eq!(errors("echo }", zsh()), ["}"]);
        assert_eq!(errors("echo a}", zsh()), ["}"]);
        assert!(errors("echo } a}", bash()).is_empty());
        assert_eq!(errors("{ echo a}", bash()), ["{"]);
    }

    #[test]
    fn incomplete_lines_are_what_the_shells_continue() {
        for syntax in [bash(), zsh()] {
            for line in [
                "echo 'abc",
                "echo \"abc",
                "echo `ls",
                "echo $(ls",
                "echo ${x",
                "(ls",
                "cat <(ls",
                "a=(1 2",
                "x=$((1+2",
                "((x = 1",
                "[[ -f x",
                "{ echo hi",
                "ls |",
                "ls |&",
                "ls &&",
                "ls ||\n",
                "ls |\n\n",
                "echo \\",
                "cat <<EOF",
                "cat <<EOF; ls",
                "cat <<EOF\nnever ends",
                "cat <<-EOF\n\tx",
                "case x in",
                "case x in a) ls;;",
                "if x; then",
                "if x; then y; else",
                "if x; then y; elif z; then",
                "while true; do",
                "until x; do y",
                "for i in 1 2; do echo $i",
                "select x in a b; do",
                "for x in a; do if y; then z; fi",
                "if x; then\n  for i in 1; do :; done",
                "echo $(if x; then",
                "for i in 1 2",
            ] {
                assert!(incomplete(line, &syntax), "{line:?} in {syntax:?}");
            }
            for line in [
                "",
                "  \n",
                "ls",
                "ls;",
                "ls &",
                "echo \\\\",
                "echo '\\'",
                "echo \"a\"",
                "ls \\\n",
                "ls \\\n-l",
                "ls |\ngrep x",
                "if x; then y; fi",
                "for i in 1; do :; done",
                "while true; do :; done",
                "case x in a) ls;; esac",
                "cat <<EOF\nx\nEOF",
                "{ echo hi; }",
                "(ls)",
                "echo $(ls) `pwd` ${x}",
                "for i in 1; { echo $i; }",
                "find . -name '*.rs' -exec grep -l x {} \\;",
                "awk '{print $1}' f | sort | uniq -c",
                "case $x in a|b) echo;; *) :;; esac",
                "f() { echo; }",
                "if { true; }; then echo; fi",
                "if x; then { y; }; fi",
                "echo done fi esac",
                "while read -r l; do echo \"$l\"; done < f",
                "x=$(cat <<'EOF'\nhi\nEOF\n)",
                "ls &&\n# more\nmake",
                // What the shell rejects runs, for the shell to say so.
                "ls )\necho 'a",
                "| ls &&",
                "fi\nif x; then",
                "while x; done; if y; then",
                "(if x; then) &&",
                "echo $(ls |) &&",
            ] {
                assert!(!incomplete(line, &syntax), "{line:?} in {syntax:?}");
            }
        }
        // bash waits for the rest of a block's head, and reads `#` as a comment.
        for line in ["if x", "while true", "case x", "ls | # more"] {
            assert!(incomplete(line, &bash()), "{line:?}");
        }
        // A command where bash wants `do` is wrong; in zsh it is the short form's body.
        assert!(!incomplete("for x in a b; echo $x; if y; then", &bash()));
        for line in [
            "for x in a b; print $x",
            "for x (a b) print $x",
            "for x (a b) { print $x }",
            "for ((i = 0; i < 3; i++)) print $i",
            "repeat 3 print hi",
            "if [[ -f x ]] print yes",
            "if [[ -f x ]] { print yes }",
            "foreach x (a b)\nprint $x\nend",
            "if x",
        ] {
            assert!(!incomplete(line, &zsh()), "{line:?}");
        }
        for line in ["for x (a b)", "repeat 3", "foreach x (a b)\nprint $x"] {
            assert!(incomplete(line, &zsh()), "{line:?}");
        }
    }

    #[test]
    fn pairs_match_brackets_and_quotes() {
        let line = r#"( echo "a" $(b) ${c} ) && { [[ x ]]; }"#;
        let pairs: Vec<(&str, &str)> = lex(line, &bash())
            .pairs
            .into_iter()
            .map(|p| (&line[p.open.0..p.open.1], &line[p.close.0..p.close.1]))
            .collect();
        for pair in [
            ("(", ")"),
            ("\"", "\""),
            ("$(", ")"),
            ("${", "}"),
            ("{", "}"),
            ("[[", "]]"),
        ] {
            assert!(pairs.contains(&pair), "{pair:?} in {pairs:?}");
        }
        let outer = lex(line, &bash())
            .pairs
            .into_iter()
            .find(|p| p.open.0 == 0)
            .unwrap();
        assert_eq!(outer.close.0, line.find(" )").unwrap() + 1);
    }

    /// Lexes `count` lines of random pieces of shell syntax, checking that every range lies on
    /// character boundaries within the line. A loop that stops making progress hangs the test.
    #[test]
    fn any_line_is_read_without_panicking() {
        const PIECES: &[&str] = &[
            " ", "\t", "\n", "\\\n", "a", "ls", "-x", "$", "$x", "${", "}", "{", "$(", "$((", "((",
            "(", ")", "))", "`", "'", "\"", "$'", "\\", ";", ";;", "&", "&&", "|", "||", "<", "<<",
            "<<-", "<<<", ">", ">&", "2>", "#", "=", "x=", "x=(", "[[", "]]", "=~", "$[", "]", "!",
            "~", "*", "case", "in", "esac", "for", "do", "done", "if", "then", "fi", "function",
            "coproc", "time", "exec", "-a", "EOF", "é", "👋", "世",
        ];
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        for _ in 0..20_000 {
            let line: String = (0..next(24)).map(|_| PIECES[next(PIECES.len())]).collect();
            for syntax in [
                bash(),
                zsh(),
                Syntax {
                    comments: true,
                    ..zsh()
                },
            ] {
                let lexed = lex(&line, &syntax);
                let ok = |at: usize| at <= line.len() && line.is_char_boundary(at);
                for word in &lexed.words {
                    assert!(
                        ok(word.start) && ok(word.end) && word.start <= word.end,
                        "{line:?}"
                    );
                }
                for token in &lexed.tokens {
                    assert!(ok(token.start) && ok(token.end), "{line:?}");
                }
                for pair in &lexed.pairs {
                    let ends = [pair.open.0, pair.open.1, pair.close.0, pair.close.1];
                    assert!(ends.into_iter().all(ok), "{line:?}");
                }
            }
        }
    }

    #[test]
    fn words_inside_substitutions_follow_their_holder() {
        // Completion takes the last word: the one being typed, inside an unfinished `$(`.
        let last = words("echo $(git ch").pop().unwrap();
        assert_eq!((last.text.as_str(), last.command), ("ch", false));
        let last = words("echo \"$(gi").pop().unwrap();
        assert_eq!((last.text.as_str(), last.command), ("gi", true));
    }
}
