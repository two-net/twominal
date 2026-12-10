//! Option descriptions from manual pages (SI-07), for the completion menu (SCL-33), and the
//! one-line description of the command a page documents.
//!
//! Manual pages are roff in one of two macro packages: mdoc (BSD and macOS tools) and man (GNU
//! tools and most others). This interprets just enough of both to list each option with the
//! first sentence of its description, and skips everything else. The page source comes from
//! `platform::manpages`.

/// Wrap argument placeholders (italic text, mdoc `Ar`) while rendering, so option names can be
/// told from their arguments. They never reach the output.
const ARG: char = '\u{1}';
const ARG_END: char = '\u{2}';
/// Longest description kept, in characters.
const MAX_DESCRIPTION: usize = 120;

/// One documented option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionDoc {
    /// Its spellings, e.g. `["-a", "--all"]`.
    pub flags: Vec<String>,
    /// The first sentence of its description, possibly empty.
    pub description: String,
}

/// The options documented in a manual page's roff source, in page order. Options documented
/// twice keep their first description.
pub fn parse_options(source: &str) -> Vec<OptionDoc> {
    let mut parser = Parser::default();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        parser.line(line, &mut lines);
    }
    parser.finish_item();
    parser.options
}

/// What the page's command is, in a line: mdoc's `.Nd`, or what follows the dash in the NAME
/// section of a man page (`ls \- list directory contents`).
pub fn parse_summary(source: &str) -> Option<String> {
    let mut in_name = false;
    let mut name_section = String::new();
    let mut name = String::new();
    for line in source.lines() {
        let Some(request) = line.strip_prefix(['.', '\'']) else {
            if in_name {
                name_section.push(' ');
                name_section.push_str(&render_text(line));
            }
            continue;
        };
        let request = request.trim_start();
        let (macro_name, args) = request.split_once([' ', '\t']).unwrap_or((request, ""));
        match macro_name {
            "Nd" => return tidy(&render_mdoc(&split_args(args), &name)),
            "Nm" if name.is_empty() => {
                if let Some(first) = split_args(args).first() {
                    name = render_text(first);
                }
            }
            "SH" | "Sh" => {
                if in_name {
                    break;
                }
                let title: Vec<_> = split_args(args)
                    .iter()
                    .map(|arg| render_text(arg))
                    .collect();
                in_name = title.join(" ").trim().eq_ignore_ascii_case("NAME");
            }
            _ if in_name && is_font_macro(macro_name) => {
                name_section.push(' ');
                name_section.push_str(&render_font_macro(macro_name, &split_args(args)));
            }
            _ => {}
        }
    }
    let (_, what) = [" - ", " – ", " — "]
        .iter()
        .find_map(|dash| name_section.split_once(dash))?;
    tidy(what)
}

/// A summary, as the completion menu shows it: one sentence, starting with a capital as option
/// descriptions do, or `None` if there is no text. A first word with a capital of its own, such
/// as `macOS`, is left alone.
fn tidy(text: &str) -> Option<String> {
    let summary = summarize(text);
    let first = summary.split_whitespace().next()?;
    if !first.chars().all(|c| c.is_ascii_lowercase()) {
        return Some(summary);
    }
    let mut chars = summary.chars();
    let initial = chars.next()?.to_ascii_uppercase();
    Some(format!("{initial}{}", chars.as_str()))
}

#[derive(Default)]
struct Parser {
    options: Vec<OptionDoc>,
    item: Option<Item>,
    /// mdoc list nesting (`.Bl` … `.El`).
    depth: usize,
    /// The next text or font line is the tag of a man `.TP` item.
    tag_next: bool,
    /// The next text or font line follows `.PP` and may be the tag of an item whose description
    /// is indented with `.RS`, as in pages made with DocBook (git's, for one).
    paragraph_tag_next: bool,
    /// Options named by such a line, waiting for the `.RS` that confirms the line was a tag.
    pending_tag: Option<Vec<String>>,
    /// In a section that shows usage rather than documents options.
    skip_section: bool,
    /// The page's name from mdoc's first `.Nm`, which later bare `.Nm` calls print.
    name: String,
}

struct Item {
    flags: Vec<String>,
    depth: usize,
    text: String,
    /// The first paragraph has ended; later text belongs to the description no more.
    done: bool,
}

impl Parser {
    fn line<'a>(&mut self, line: &str, rest: &mut impl Iterator<Item = &'a str>) {
        let Some(request) = line.strip_prefix(['.', '\'']) else {
            self.text_line(render_text(line));
            return;
        };
        let request = request.trim_start();
        if request.starts_with("\\\"") {
            return;
        }
        let (name, args) = request.split_once([' ', '\t']).unwrap_or((request, ""));
        let mut args = split_args(args);
        if is_font_macro(name) {
            self.text_line(render_font_macro(name, &args));
            return;
        }

        let pending_tag = self.pending_tag.take();
        self.paragraph_tag_next = false;
        match name {
            "SH" | "Sh" => {
                self.finish_item();
                self.tag_next = false;
                self.depth = 0;
                let title = args.iter().map(|arg| render_text(arg)).collect::<Vec<_>>();
                let title = title.join(" ").to_uppercase();
                self.skip_section = matches!(title.as_str(), "SYNOPSIS" | "EXAMPLES" | "EXAMPLE");
            }
            "SS" | "Ss" => self.finish_item(),
            "TP" => {
                self.finish_item();
                self.tag_next = true;
            }
            "IP" => {
                self.finish_item();
                self.tag_next = false;
                if let Some(tag) = args.first() {
                    self.start_tagged_item(&render_text(tag));
                }
            }
            "PP" | "LP" | "P" | "HP" | "Pp" | "Lp" => {
                self.tag_next = false;
                self.paragraph_tag_next = true;
                if let Some(item) = &mut self.item {
                    if item.depth == self.depth {
                        item.done = true;
                    }
                }
            }
            "RS" => {
                if let Some(flags) = pending_tag {
                    self.start_item(flags);
                }
            }
            "Bl" => self.depth += 1,
            "El" => {
                if self
                    .item
                    .as_ref()
                    .is_some_and(|item| item.depth == self.depth)
                {
                    self.finish_item();
                }
                self.depth = self.depth.saturating_sub(1);
            }
            "It" => {
                if args.first().map(String::as_str) == Some("Xo") {
                    args.remove(0);
                    collect_xo(&mut args, rest);
                }
                // An item of a list nested in an option's description is part of that description.
                if self
                    .item
                    .as_ref()
                    .is_some_and(|item| item.depth < self.depth)
                {
                    return;
                }
                self.finish_item();
                if args.first().map(String::as_str) == Some("Fl") && !self.skip_section {
                    let tag = render_mdoc(&args, &self.name);
                    self.start_item(flags_from_tag(&tag));
                }
            }
            _ if is_mdoc_macro(name) => {
                if name == "Nm" && self.name.is_empty() {
                    if let Some(first) = args.first() {
                        self.name = render_text(first);
                    }
                }
                let mut tokens = vec![name.to_owned()];
                tokens.append(&mut args);
                let text = render_mdoc(&tokens, &self.name);
                self.add_text(&text);
            }
            // Layout requests and macros that carry no text worth keeping.
            _ => {}
        }
    }

    /// A line of text, from a text line or a man font macro.
    fn text_line(&mut self, text: String) {
        if std::mem::take(&mut self.tag_next) {
            self.start_tagged_item(&text);
            return;
        }
        if std::mem::take(&mut self.paragraph_tag_next) && text.trim_start().starts_with('-') {
            let flags = flags_from_tag(&text);
            if !flags.is_empty() {
                self.pending_tag = Some(flags);
                return;
            }
        }
        // A paragraph that only looked like a tag is ordinary text after all.
        self.pending_tag = None;
        self.add_text(&text);
    }

    /// Starts a man `.TP`/`.IP` item if its tag names options.
    fn start_tagged_item(&mut self, tag: &str) {
        if tag.trim_start().starts_with('-') {
            self.start_item(flags_from_tag(tag));
        }
    }

    fn start_item(&mut self, flags: Vec<String>) {
        self.finish_item();
        if flags.is_empty() || self.skip_section {
            return;
        }
        self.item = Some(Item {
            flags,
            depth: self.depth,
            text: String::new(),
            done: false,
        });
    }

    fn add_text(&mut self, text: &str) {
        if let Some(item) = &mut self.item {
            if !item.done && item.depth == self.depth {
                item.text.push(' ');
                item.text.push_str(text);
            }
        }
    }

    fn finish_item(&mut self) {
        let Some(item) = self.item.take() else { return };
        if !self.options.iter().any(|option| option.flags == item.flags) {
            self.options.push(OptionDoc {
                flags: item.flags,
                description: summarize(&item.text),
            });
        }
    }
}

/// Gathers the tokens of an mdoc `.It Xo` … `.Xc` tag that spans several lines.
fn collect_xo<'a>(args: &mut Vec<String>, rest: &mut impl Iterator<Item = &'a str>) {
    let ends = |args: &mut Vec<String>| match args.iter().position(|arg| arg == "Xc") {
        Some(at) => {
            args.truncate(at);
            true
        }
        None => false,
    };
    if ends(args) {
        return;
    }
    for line in rest.by_ref() {
        let mut tokens = match line.strip_prefix('.') {
            Some(request) => split_args(request),
            None => split_args(line),
        };
        let done = ends(&mut tokens);
        args.append(&mut tokens);
        if done {
            return;
        }
    }
}

/// The option spellings in a rendered tag such as `-a, --all`, `-b n or --buffers=n` or
/// `--color[=when]`.
fn flags_from_tag(tag: &str) -> Vec<String> {
    let mut flags: Vec<String> = Vec::new();
    for token in tag.split(|c: char| c.is_whitespace() || c == ',' || c == '|') {
        if !token.starts_with('-') {
            continue;
        }
        let end = token
            .find([ARG, '=', '[', '<', '(', ')', ']', '"', '\''])
            .unwrap_or(token.len());
        let flag = token[..end].trim_end_matches(['.', ':', ';']);
        if flag.chars().any(|c| c != '-') && !flags.iter().any(|f| f == flag) {
            flags.push(flag.to_owned());
        }
    }
    flags
}

/// The first sentence of a description, tidied and kept short.
fn summarize(text: &str) -> String {
    let text: String = text.chars().filter(|&c| c != ARG && c != ARG_END).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // A sentence ends at a period followed by a capital or a parenthesis, so `e.g. foo` does
    // not end one.
    let end = text
        .match_indices(". ")
        .find(|(at, _)| text[at + 2..].starts_with(|c: char| c.is_uppercase() || c == '('))
        .map_or(text.len(), |(at, _)| at + 1);
    let mut sentence = &text[..end];
    // Drop the final period, unless it is a word of its own, as in "starting with .".
    if let Some(stripped) = sentence.strip_suffix('.') {
        if !stripped.ends_with(' ') && !stripped.is_empty() {
            sentence = stripped;
        }
    }
    if sentence.chars().count() <= MAX_DESCRIPTION {
        return sentence.to_owned();
    }
    let cut: String = sentence.chars().take(MAX_DESCRIPTION).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end_matches([',', ';', ':']))
}

// man macros

fn is_font_macro(name: &str) -> bool {
    matches!(
        name,
        "B" | "I" | "SM" | "SB" | "BI" | "IB" | "BR" | "RB" | "IR" | "RI"
    )
}

/// Renders a man font macro. The two-letter ones alternate fonts between their arguments and
/// join them without spaces.
fn render_font_macro(name: &str, args: &[String]) -> String {
    let italic = |arg: &str| format!("{ARG}{}{ARG_END}", render_text(arg));
    let plain = |arg: &String| render_text(arg);
    match name {
        "I" => italic(&args.join(" ")),
        "B" | "SM" | "SB" => args.iter().map(plain).collect::<Vec<_>>().join(" "),
        _ => {
            let first_italic = name.starts_with('I');
            let second_italic = name.ends_with('I');
            args.iter()
                .enumerate()
                .map(|(i, arg)| {
                    let is_italic = if i % 2 == 0 {
                        first_italic
                    } else {
                        second_italic
                    };
                    if is_italic {
                        italic(arg)
                    } else {
                        plain(arg)
                    }
                })
                .collect()
        }
    }
}

// mdoc macros

const MDOC_MACROS: &[&str] = &[
    "Ad", "An", "Ap", "Aq", "Ar", "Bq", "Brq", "Bx", "Cd", "Cm", "Dq", "Dv", "Em", "Er", "Ev",
    "Fa", "Fl", "Fn", "Ft", "Ic", "Li", "Lk", "Ms", "Mt", "Nm", "No", "Ns", "Op", "Pa", "Pq", "Ql",
    "Qq", "Sq", "Sx", "Sy", "Tn", "Ux", "Va", "Xr",
];

fn is_mdoc_macro(token: &str) -> bool {
    MDOC_MACROS.contains(&token)
}

fn is_closing_delimiter(token: &str) -> bool {
    matches!(token, "." | "," | ";" | ":" | "?" | "!" | ")" | "]")
}

fn is_opening_delimiter(token: &str) -> bool {
    matches!(token, "(" | "[")
}

fn is_plain(token: &str) -> bool {
    !is_mdoc_macro(token) && !is_closing_delimiter(token) && !is_opening_delimiter(token)
}

/// Words joined the way mdoc spaces them.
#[derive(Default)]
struct Words {
    text: String,
    /// The next word follows without a space (`Ns`, an opening delimiter).
    attach: bool,
}

impl Words {
    fn push(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        if !self.text.is_empty() && !self.attach {
            self.text.push(' ');
        }
        self.text.push_str(word);
        self.attach = false;
    }

    fn push_delimiter(&mut self, delimiter: &str) {
        if is_opening_delimiter(delimiter) {
            self.push(delimiter);
            self.attach = true;
        } else {
            self.text.push_str(delimiter);
        }
    }
}

/// Renders a line of mdoc macro calls and their arguments, e.g. `Fl -color Ns = Ns Ar when`.
fn render_mdoc(tokens: &[String], name: &str) -> String {
    let mut words = Words::default();
    mdoc_into(tokens, name, &mut words);
    words.text
}

fn mdoc_into(tokens: &[String], name: &str, out: &mut Words) {
    let mut i = 0;
    // The plain arguments from `i` on.
    let plain_run = |i: usize| {
        let len = tokens[i..].iter().take_while(|t| is_plain(t)).count();
        &tokens[i..i + len]
    };
    while i < tokens.len() {
        let token = tokens[i].as_str();
        i += 1;
        match token {
            "Ns" => out.attach = true,
            "Ap" => {
                out.attach = true;
                out.push("'");
                out.attach = true;
            }
            "Fl" => {
                let flags = plain_run(i);
                i += flags.len();
                if flags.is_empty() {
                    out.push("-");
                    // `Fl Fl long` is `--long`.
                    out.attach = tokens.get(i).is_some_and(|next| is_mdoc_macro(next));
                }
                for flag in flags {
                    out.push(&format!("-{}", render_text(flag)));
                }
            }
            "Ar" => {
                let args = plain_run(i);
                i += args.len();
                if args.is_empty() {
                    out.push(&format!("{ARG}file ...{ARG_END}"));
                }
                for arg in args {
                    out.push(&format!("{ARG}{}{ARG_END}", render_text(arg)));
                }
            }
            "Nm" => {
                let args = plain_run(i);
                i += args.len();
                if args.is_empty() {
                    out.push(name);
                }
                for arg in args {
                    out.push(&render_text(arg));
                }
            }
            "Xr" => {
                let args = plain_run(i);
                let used = args.len().min(2);
                i += used;
                match args {
                    [page, section, ..] => {
                        out.push(&format!("{}({})", render_text(page), render_text(section)))
                    }
                    [page] => out.push(&render_text(page)),
                    [] => {}
                }
            }
            "Pq" | "Dq" | "Qq" | "Sq" | "Ql" | "Bq" | "Op" | "Brq" | "Aq" => {
                // Encloses the rest of the line, except trailing punctuation.
                let mut end = tokens.len();
                while end > i && is_closing_delimiter(&tokens[end - 1]) {
                    end -= 1;
                }
                let inner = render_mdoc(&tokens[i..end], name);
                let (open, close) = match token {
                    "Pq" => ("(", ")"),
                    "Dq" | "Qq" => ("\"", "\""),
                    "Sq" | "Ql" => ("'", "'"),
                    "Bq" | "Op" => ("[", "]"),
                    "Brq" => ("{", "}"),
                    _ => ("<", ">"),
                };
                out.push(&format!("{open}{inner}{close}"));
                for delimiter in &tokens[end..] {
                    out.push_delimiter(delimiter);
                }
                i = tokens.len();
            }
            // Other macros only set a style; their arguments follow as plain words.
            _ if is_mdoc_macro(token) => {}
            _ if is_closing_delimiter(token) || is_opening_delimiter(token) => {
                out.push_delimiter(token)
            }
            _ => out.push(&render_text(token)),
        }
    }
}

// roff syntax

/// Splits request arguments: separated by spaces, `"quoted"` with `""` for a quote, and ending
/// at a `\"` comment. Escapes are kept for `render_text`.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
        let Some(&first) = chars.peek() else { break };
        let mut arg = String::new();
        let quoted = first == '"';
        if quoted {
            chars.next();
        }
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('"') => {
                        if !arg.is_empty() || quoted {
                            args.push(arg);
                        }
                        return args;
                    }
                    Some(next) => {
                        arg.push('\\');
                        arg.push(next);
                    }
                    None => {}
                },
                '"' if quoted => {
                    if chars.next_if_eq(&'"').is_some() {
                        arg.push('"');
                    } else {
                        break;
                    }
                }
                ' ' | '\t' if !quoted => break,
                _ => arg.push(c),
            }
        }
        args.push(arg);
    }
    args
}

/// Renders roff escapes in text. Italic font changes become `ARG` marks.
fn render_text(text: &str) -> String {
    let mut out = String::new();
    let mut italic = false;
    let mut chars = text.chars().peekable();
    let set_italic = |out: &mut String, italic: &mut bool, on: bool| {
        if on != *italic {
            out.push(if on { ARG } else { ARG_END });
            *italic = on;
        }
    };
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(escape) = chars.next() else { break };
        match escape {
            'f' => {
                let font = read_name(&mut chars);
                set_italic(
                    &mut out,
                    &mut italic,
                    matches!(font.as_str(), "I" | "2" | "BI"),
                );
            }
            '(' | '[' => {
                let name = if escape == '(' {
                    chars.by_ref().take(2).collect()
                } else {
                    chars.by_ref().take_while(|c| *c != ']').collect::<String>()
                };
                out.push_str(special_char(&name));
            }
            '*' => {
                let name = read_name(&mut chars);
                out.push_str(match name.as_str() {
                    "Ba" => "|",
                    "Le" => "≤",
                    "Ge" => "≥",
                    "Lq" | "lq" => "“",
                    "Rq" | "rq" => "”",
                    "Tm" | "tm" => "™",
                    "R" => "®",
                    _ => "",
                });
            }
            's' => {
                chars.next_if(|c| *c == '+' || *c == '-');
                if chars.peek().is_some_and(|c| *c == '(' || *c == '[') {
                    read_name(&mut chars);
                } else {
                    while chars.next_if(char::is_ascii_digit).is_some() {}
                }
            }
            // Escapes with a delimited argument, such as `\h'2n'`: drop them.
            'h' | 'v' | 'w' | 'N' | 'o' | 'l' | 'L' | 'x' | 'D' | 'b' | 'Z' | 'X' | 'A' | 'B'
            | 'C' | 'R' | 'S' | 'Y' => {
                if let Some(delimiter) = chars.next() {
                    chars
                        .by_ref()
                        .take_while(|c| *c != delimiter)
                        .for_each(drop);
                }
            }
            // Escapes with a name, such as number registers: drop them.
            'n' | 'g' | 'k' | 'm' | 'M' | 'V' | '$' => {
                chars.next_if(|c| *c == '+' || *c == '-');
                read_name(&mut chars);
            }
            '"' => break,
            '-' => out.push('-'),
            'e' | '\\' => out.push('\\'),
            ' ' | '0' | '~' | 't' => out.push(' '),
            '&' | '^' | '|' | '%' | ':' | ')' | 'c' | 'u' | 'd' | 'p' | 'r' | 'z' | '{' | '}' => {}
            other => out.push(other),
        }
    }
    set_italic(&mut out, &mut italic, false);
    out
}

/// Reads an escape's name: one character, `(xx`, or `[name]`.
fn read_name(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    match chars.next() {
        Some('(') => chars.by_ref().take(2).collect(),
        Some('[') => chars.by_ref().take_while(|c| *c != ']').collect(),
        Some(c) => c.to_string(),
        None => String::new(),
    }
}

fn special_char(name: &str) -> &'static str {
    match name {
        "em" => "—",
        "en" => "–",
        "aq" | "cq" | "oq" | "fm" => "'",
        "dq" => "\"",
        "lq" => "“",
        "rq" => "”",
        "Fo" => "«",
        "Fc" => "»",
        "bu" => "•",
        "co" => "©",
        "rg" => "®",
        "tm" => "™",
        "de" => "°",
        "mu" => "×",
        "di" => "÷",
        "ha" => "^",
        "ti" | "ap" => "~",
        "ga" => "`",
        "mi" | "hy" | "-" => "-",
        "pl" => "+",
        "eq" => "=",
        "sl" => "/",
        "rs" => "\\",
        "ba" | "or" => "|",
        "at" => "@",
        "sh" => "#",
        "Do" => "$",
        "ps" => "¶",
        "sc" => "§",
        "<-" => "←",
        "->" => "→",
        "ua" => "↑",
        "da" => "↓",
        "<=" => "≤",
        ">=" => "≥",
        "!=" => "≠",
        "Lq" => "“",
        "Rq" => "”",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn option(flags: &[&str], description: &str) -> OptionDoc {
        OptionDoc {
            flags: flags.iter().map(|flag| flag.to_string()).collect(),
            description: description.into(),
        }
    }

    const MDOC: &str = r#".\" A made-up page in the mdoc style of BSD tools.
.Dd June 1, 2026
.Dt DEMO 1
.Os
.Sh NAME
.Nm demo
.Nd show a demo
.Sh SYNOPSIS
.Nm
.Op Fl ab
.Sh DESCRIPTION
The
.Nm
utility shows things.
The options are as follows:
.Bl -tag -width indent
.It Fl a
Show all entries, including those whose names begin with a dot
.Pq Sq Pa \&. .
Hidden entries are skipped otherwise.
.It Fl b Ar size
Use blocks of
.Ar size
bytes.
.It Fl -color Ns = Ns Ar when
Color the output
.Ar when
asked:
.Bl -tag -width always
.It Cm always
Always color.
.It Fl x
Nested, not an option of demo.
.El
.It Xo
.Fl c ,
.Fl -count
.Xc
Count entries, then stop.
.It Fl n Ar num , Fl Fl lines Ns = Ns Ar num
Show
.Ar num
lines. (Default 10.)
.It Fl q
Print nothing; see
.Xr ls 1
for listings.
.It Fl v
Make
.Nm
verbose
.Pp
More text.
.El
.Sh ENVIRONMENT
.Bl -tag -width COLUMNS
.It Ev COLUMNS
Width of the output.
.El
"#;

    #[test]
    fn mdoc_options_and_first_sentences() {
        assert_eq!(
            parse_options(MDOC),
            [
                option(
                    &["-a"],
                    "Show all entries, including those whose names begin with a dot ('.')"
                ),
                option(&["-b"], "Use blocks of size bytes"),
                option(&["--color"], "Color the output when asked:"),
                option(&["-c", "--count"], "Count entries, then stop"),
                option(&["-n", "--lines"], "Show num lines"),
                option(&["-q"], "Print nothing; see ls(1) for listings"),
                option(&["-v"], "Make demo verbose"),
            ]
        );
    }

    const MAN: &str = r#".\" A made-up page in the man style of GNU tools.
.TH DEMO 1 "June 2026" "demo 1.0"
.SH NAME
demo \- show a demo
.SH SYNOPSIS
.B demo
[\fB\-v\fR]
.SH OPTIONS
.TP
\fB\-a\fR, \fB\-\-all\fR
do not ignore entries starting with .
.TP 8
.BR \-E ", " \-\^\-extended\-regexp
Interpret patterns as extended regular expressions (EREs).
Long explanation follows.
.TP
.BI \-c " string"
Read commands from
.IR string .
.IP "\-b\fIn\fP or \-\-buffers=\fIn\fP" 4
Use \fIn\fP kilobytes of buffer space.
.IP "h or H"
Help.
.TP
.B \-\-color[=\fIWHEN\fR]
Use markers to highlight \(lqmatches\(rq \(em see
.BR grep (1).
.PP
Not part of an option.
.TP
\fB\-a\fR, \fB\-\-all\fR
Described twice; the first description wins.
.SH "GIT STYLE OPTIONS"
.PP
\fB\-q\fR, \fB\-\-quiet\fR
.RS 4
Print less\&. Errors still show\&.
.RE
.PP
\-\-dry\-run=<mode>
.RS 4
Only say what would happen\&.
.RE
.PP
\-\- is not an option and this paragraph is not a tag\&.
.PP
\-x looks like a tag but no indented description follows\&.
.SH EXAMPLES
.TP
.B \-z
Example, not an option.
"#;

    #[test]
    fn man_options_and_first_sentences() {
        assert_eq!(
            parse_options(MAN),
            [
                option(&["-a", "--all"], "do not ignore entries starting with ."),
                option(
                    &["-E", "--extended-regexp"],
                    "Interpret patterns as extended regular expressions (EREs)"
                ),
                option(&["-c"], "Read commands from string"),
                option(&["-b", "--buffers"], "Use n kilobytes of buffer space"),
                option(
                    &["--color"],
                    "Use markers to highlight “matches” — see grep(1)"
                ),
                option(&["-q", "--quiet"], "Print less"),
                option(&["--dry-run"], "Only say what would happen"),
            ]
        );
    }

    #[test]
    fn summaries_say_what_the_command_is() {
        assert_eq!(parse_summary(MDOC).as_deref(), Some("Show a demo"));
        assert_eq!(parse_summary(MAN).as_deref(), Some("Show a demo"));
        let docbook = ".TH \"GIT\\-COMMIT\" \"1\"\n.SH \"NAME\"\ngit-commit \\- Record changes to the repository\n.SH \"SYNOPSIS\"\n";
        assert_eq!(
            parse_summary(docbook).as_deref(),
            Some("Record changes to the repository")
        );
        let xr = ".Sh NAME\n.Nm demo\n.Nd like\n.Xr ls 1\n";
        assert_eq!(parse_summary(xr).as_deref(), Some("Like"));
        let brand = ".Sh NAME\n.Nm demo\n.Nd macOS tool\n";
        assert_eq!(parse_summary(brand).as_deref(), Some("macOS tool"));
        assert_eq!(
            parse_summary(".SH NAME\nno dash here\n.SH SYNOPSIS\n"),
            None
        );
        assert_eq!(parse_summary(".Sh NAME\n.Nm demo\n.Nd\n"), None);
        assert_eq!(parse_summary(""), None);
    }

    #[test]
    fn tags_yield_option_names_without_arguments() {
        let tag = |text: &str| flags_from_tag(&render_text(text));
        assert_eq!(tag(r"\-? or \-\-help"), ["-?", "--help"]);
        assert_eq!(tag(r"\-\-alt\-svc <file name>"), ["--alt-svc"]);
        assert_eq!(
            tag(r"\-e \fIPATTERNS\fP, \-\-regexp=\fIPATTERNS\fP"),
            ["-e", "--regexp"]
        );
        assert_eq!(tag(r"\-@"), ["-@"]);
        assert_eq!(tag(r"\- \-\-"), Vec::<String>::new());
    }

    #[test]
    fn escapes_render_as_text() {
        assert_eq!(
            render_text(r"a\ b\0c\&d\e\(em\[en]\*(Ba\s-1x\s0\fBy\fR"),
            "a b cd\\—–|xy"
        );
        assert_eq!(render_text(r#"keep \" comment"#), "keep ");
        assert_eq!(render_text(r"\fIarg\fP"), format!("{ARG}arg{ARG_END}"));
        assert_eq!(render_text(r"\h'2n'x\v'1'"), "x");
    }

    #[test]
    fn arguments_split_on_spaces_and_quotes() {
        assert_eq!(
            split_args(r#"a "b c" "say ""hi""" d\ e \" gone"#),
            ["a", "b c", "say \"hi\"", r"d\ e"]
        );
        assert_eq!(split_args(r#""" x"#), ["", "x"]);
    }

    #[test]
    fn long_descriptions_are_cut_at_a_word() {
        let long = "word ".repeat(40);
        let summary = summarize(&long);
        assert!(summary.ends_with('…'));
        assert!(summary.chars().count() <= MAX_DESCRIPTION + 1);
        assert_eq!(
            summarize("Use it, e.g. here. Then more."),
            "Use it, e.g. here"
        );
    }

    /// Real pages on this Mac, when they are installed: `ls` and `grep` (mdoc), `less` (man,
    /// gzipped), `curl` (man) and `git` (man made with DocBook).
    #[test]
    fn installed_pages() {
        let timeout = Duration::from_secs(10);
        let pages = [
            ("ls", "-l"),
            ("grep", "--after-context"),
            ("less", "--search-skip-screen"),
            ("curl", "--anyauth"),
            ("git", "--version"),
        ];
        for (command, flag) in pages {
            let Some(source) = crate::platform::manpages::source(command, None, timeout) else {
                eprintln!("skipped: no manual page for {command}");
                continue;
            };
            assert!(parse_summary(&source).is_some(), "{command}: no summary");
            let options = parse_options(&source);
            let found = options
                .iter()
                .find(|option| option.flags.iter().any(|f| f == flag))
                .unwrap_or_else(|| panic!("{command}: no {flag} in {options:#?}"));
            assert!(!found.description.is_empty(), "{command} {flag}: {found:?}");
        }
    }
}
