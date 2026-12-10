//! The architecture's guard (ARC-01, ARC-02). Every source file belongs to one component of SRS
//! §6, as the table in README.md's Architecture section maps them, and names only the components
//! §6's "Depends on" column lets its own depend on. Both are read from the documents themselves,
//! so changing the architecture means changing them first. Three more rules keep the components'
//! edges where §6 draws them:
//!
//! - only App and UI talks to the page, so only it names `tauri`;
//! - only Settings and Theme, and App and UI that wires it to the rest, name the settings store:
//!   every other component is handed values and changes (ARC-06);
//! - only the platform layer reaches the operating system: files, processes, the environment,
//!   and the C and Objective-C interfaces (POR-02).
//!
//! The files outside the components have rules of their own: `lib.rs` declares the components,
//! `perf.rs` measures any of them but the Terminal Core and reaches the OS itself, and the
//! fuzzer and this guard are tests. Test code follows the same rules, except that it may reach the
//! OS and measure the Terminal Core.
//!
//! Every crate the manifests name has its reason in README.md's Dependencies table, and the
//! table names no other (ARC-07).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

/// Breaks of the rules that are still to be mended: the file, what it names, and why it may for
/// now. Each must still happen, so the list can only shrink.
const EXCEPTIONS: &[(&str, &str, &str)] = &[];

/// Code for one OS outside the platform layer that is no break: what Tauri itself has on that OS
/// alone, so it is named nowhere else. The file, what it names, and why. Each must still happen.
const TAURI_ON_ONE_OS: &[(&str, &str, &str)] = &[(
    "app/mod.rs",
    "cfg(target_os) on RunEvent::Reopen",
    "Tauri tells of a click on the Dock icon with no window open on macOS alone",
)];

/// Who a source file belongs to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    /// A component of §6, by its name in lower case.
    Component(String),
    /// A file outside the components, by its name without `.rs`.
    Outside(String),
}

impl Owner {
    fn name(&self) -> &str {
        match self {
            Owner::Component(name) | Owner::Outside(name) => name,
        }
    }

    fn is(&self, component: &str) -> bool {
        *self == Owner::Component(component.to_owned())
    }

    fn outside(&self, file: &str) -> bool {
        *self == Owner::Outside(file.to_owned())
    }
}

const APP: &str = "app and ui";
const SETTINGS: &str = "settings and theme";
const CORE: &str = "terminal core";
const PLATFORM: &str = "platform layer";

/// A component's name as §6 and the README write it, in one form: lower case, without "(thin)".
fn component_name(name: &str) -> String {
    name.replace("(thin)", "").trim().to_lowercase()
}

/// The cells of the first table after `heading`, row by row, without its header.
fn table<'a>(text: &'a str, heading: &str) -> Vec<Vec<&'a str>> {
    let section = text
        .split(heading)
        .nth(1)
        .unwrap_or_else(|| panic!("no {heading:?} section"));
    section
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|line| line.trim_matches('|').split('|').map(str::trim).collect())
        .collect()
}

/// What each component may depend on, from §6 of the SRS.
fn allowed_dependencies() -> BTreeMap<String, BTreeSet<String>> {
    let srs = fs::read_to_string(Path::new(MANIFEST).join("../SRS.md")).unwrap();
    table(&srs, "\n## 6. Architecture overview\n")
        .into_iter()
        .map(|row| {
            let depends = row[2]
                .split(',')
                .map(|name| {
                    let name = match name.find('(') {
                        Some(at) => &name[..at],
                        None => name,
                    };
                    component_name(name)
                })
                .filter(|name| name != "nothing" && name != "operating system")
                .collect();
            (component_name(row[0]), depends)
        })
        .collect()
}

/// The backend's files and folders by component, from README.md's Architecture section: a
/// folder ends in `/`.
fn readme_map() -> Vec<(Owner, Vec<String>)> {
    let readme = fs::read_to_string(Path::new(MANIFEST).join("../README.md")).unwrap();
    table(&readme, "\n## Architecture\n")
        .into_iter()
        .flat_map(|row| {
            let entries: Vec<String> = row[1]
                .split('`')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect();
            if row[0].starts_with("None") {
                // Each file outside the components has its own rules.
                entries
                    .into_iter()
                    .map(|file| {
                        let name = file.trim_end_matches(".rs").to_owned();
                        (Owner::Outside(name), vec![file])
                    })
                    .collect::<Vec<_>>()
            } else {
                vec![(Owner::Component(component_name(row[0])), entries)]
            }
        })
        .collect()
}

/// Who owns the source file at `path`, relative to `src/`, if the map names it.
fn owner_of(map: &[(Owner, Vec<String>)], path: &str) -> Option<Owner> {
    let mut owners = map.iter().filter(|(_, entries)| {
        entries.iter().any(|entry| match entry.strip_suffix('/') {
            Some(folder) => path.starts_with(&format!("{folder}/")),
            None => path == entry,
        })
    });
    let (owner, _) = owners.next()?;
    assert!(owners.next().is_none(), "{path} is mapped twice");
    Some(owner.clone())
}

/// Who owns the module the crate path `module` starts at: its first segment is a folder or a
/// file at the top of `src/`.
fn owner_of_module(map: &[(Owner, Vec<String>)], module: &[String]) -> Option<Owner> {
    match module.first() {
        None => owner_of(map, "lib.rs"),
        Some(first) => owner_of(map, &format!("{first}/mod.rs"))
            .or_else(|| owner_of(map, &format!("{first}.rs"))),
    }
}

// A small lexer: enough of Rust to tell paths from comments, strings and character literals.

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    /// `::`
    Colons,
    Punct(char),
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    line: usize,
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The end of a raw string starting at `i` (`r"…"`, `r#"…"#`, `br"…"`), if one does.
fn raw_string(c: &[char], i: usize) -> Option<(usize, String)> {
    let mut j = i;
    if c.get(j) == Some(&'b') {
        j += 1;
    }
    if c.get(j) != Some(&'r') {
        return None;
    }
    j += 1;
    let hashes = c[j..].iter().take_while(|&&c| c == '#').count();
    j += hashes;
    if c.get(j) != Some(&'"') {
        return None;
    }
    let start = j + 1;
    let mut k = start;
    while k < c.len() {
        if c[k] == '"' && c[k + 1..].iter().take(hashes).filter(|&&c| c == '#').count() == hashes
        {
            return Some((k + 1 + hashes, c[start..k].iter().collect()));
        }
        k += 1;
    }
    Some((c.len(), c[start..].iter().collect()))
}

fn lex(source: &str) -> Vec<Token> {
    let c: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 1);
    let lines = |from: usize, to: usize| c[from..to.min(c.len())].iter().filter(|&&c| c == '\n').count();
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if ch.is_whitespace() {
            line += usize::from(ch == '\n');
            i += 1;
        } else if ch == '/' && next == Some('/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && next == Some('*') {
            let (start, mut depth) = (i, 0);
            while i < c.len() {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            line += lines(start, i);
        } else if let Some((end, text)) = raw_string(&c, i) {
            out.push(Token { tok: Tok::Str(text), line });
            line += lines(i, end);
            i = end;
        } else if ch == '"' || (ch == 'b' && next == Some('"')) {
            let start = i;
            i += if ch == 'b' { 2 } else { 1 };
            let mut text = String::new();
            while i < c.len() && c[i] != '"' {
                if c[i] == '\\' {
                    text.push(c[i]);
                    i += 1;
                }
                if i < c.len() {
                    text.push(c[i]);
                }
                i += 1;
            }
            i += 1;
            out.push(Token { tok: Tok::Str(text), line });
            line += lines(start, i);
        } else if ch == '\'' || (ch == 'b' && next == Some('\'')) {
            let q = if ch == 'b' { i + 1 } else { i };
            if c.get(q + 1) == Some(&'\\') {
                // An escaped character: '\n', '\'', '\u{2028}'.
                i = q + 3;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if c.get(q + 2) == Some(&'\'') {
                i = q + 3;
            } else {
                // A lifetime or a label.
                i = q + 1;
                while i < c.len() && is_ident(c[i]) {
                    i += 1;
                }
            }
        } else if is_ident_start(ch) {
            let start = i;
            while i < c.len() && is_ident(c[i]) {
                i += 1;
            }
            let word: String = c[start..i].iter().collect();
            // A raw identifier, `r#type`.
            let word = word.strip_prefix("r#").map(str::to_owned).unwrap_or(word);
            out.push(Token { tok: Tok::Ident(word), line });
        } else if ch == ':' && next == Some(':') {
            out.push(Token { tok: Tok::Colons, line });
            i += 2;
        } else {
            out.push(Token { tok: Tok::Punct(ch), line });
            i += 1;
        }
    }
    out
}

fn punct(tokens: &[Token], at: usize, c: char) -> bool {
    matches!(tokens.get(at), Some(Token { tok: Tok::Punct(p), .. }) if *p == c)
}

/// The index of the bracket that closes the one at `open`.
fn closing(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token.tok {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    tokens.len() - 1
}

/// Which tokens are test code: items under `#[cfg(test)]` or `#[cfg(any(test, …))]`, or the
/// whole file under `#![cfg(test)]`.
fn test_code(tokens: &[Token]) -> Vec<bool> {
    let mut mask = vec![false; tokens.len()];
    let mut at = 0;
    while at < tokens.len() {
        let inner = punct(tokens, at + 1, '!');
        let open = at + 1 + usize::from(inner);
        if !(punct(tokens, at, '#') && punct(tokens, open, '[')) {
            at += 1;
            continue;
        }
        let close = closing(tokens, open);
        let attribute = &tokens[open + 1..close];
        let is_test = matches!(attribute.first(), Some(Token { tok: Tok::Ident(cfg), .. }) if cfg == "cfg")
            && attribute.iter().any(|t| t.tok == Tok::Ident("test".into()))
            && !attribute.iter().any(|t| t.tok == Tok::Ident("not".into()));
        if !is_test {
            at = close + 1;
            continue;
        }
        if inner {
            return vec![true; tokens.len()];
        }
        // The item the attribute is on, past any other attributes: to its `;` or its body's end.
        let mut end = close + 1;
        while punct(tokens, end, '#') && punct(tokens, end + 1, '[') {
            end = closing(tokens, end + 1) + 1;
        }
        let mut depth = 0i32;
        while end < tokens.len() {
            match tokens[end].tok {
                Tok::Punct('(' | '[') => depth += 1,
                Tok::Punct(')' | ']') => depth -= 1,
                Tok::Punct(';') if depth == 0 => break,
                Tok::Punct('{') if depth == 0 => {
                    end = closing(tokens, end);
                    break;
                }
                _ => {}
            }
            end += 1;
        }
        let end = end.min(tokens.len() - 1);
        mask[at..=end].iter_mut().for_each(|t| *t = true);
        at = end + 1;
    }
    mask
}

/// The inline module each token is in, as names below the file's own module.
fn inline_modules(tokens: &[Token]) -> Vec<Vec<String>> {
    let mut stack: Vec<(String, usize)> = Vec::new();
    let mut depth = 0;
    let mut out = Vec::with_capacity(tokens.len());
    for (at, token) in tokens.iter().enumerate() {
        match token.tok {
            Tok::Punct('{') => {
                depth += 1;
                if at >= 2 && tokens[at - 2].tok == Tok::Ident("mod".into()) {
                    if let Tok::Ident(name) = &tokens[at - 1].tok {
                        stack.push((name.clone(), depth));
                    }
                }
            }
            Tok::Punct('}') => {
                if stack.last().is_some_and(|(_, d)| *d == depth) {
                    stack.pop();
                }
                depth -= 1;
            }
            _ => {}
        }
        out.push(stack.iter().map(|(name, _)| name.clone()).collect());
    }
    out
}

/// Every path in the tokens, with `{…}` groups expanded: `crate::{a, b::c}` gives `crate::a` and
/// `crate::b::c`. Each comes with the index of its first token.
fn paths(tokens: &[Token]) -> Vec<(usize, Vec<String>)> {
    fn tree(t: &[Token], mut at: usize, mut path: Vec<String>, out: &mut Vec<Vec<String>>) -> usize {
        loop {
            match t.get(at).map(|t| &t.tok) {
                Some(Tok::Ident(name)) => {
                    path.push(name.clone());
                    at += 1;
                }
                Some(Tok::Punct('{')) => {
                    at += 1;
                    while at < t.len() && !punct(t, at, '}') {
                        at = tree(t, at, path.clone(), out);
                        // Past `as name`, to the next item.
                        while at < t.len() && !punct(t, at, ',') && !punct(t, at, '}') {
                            at += 1;
                        }
                        if punct(t, at, ',') {
                            at += 1;
                        }
                    }
                    return at + 1;
                }
                _ => {
                    out.push(path);
                    return at;
                }
            }
            if t.get(at).map(|t| &t.tok) == Some(&Tok::Colons) {
                at += 1;
            } else {
                out.push(path);
                return at;
            }
        }
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let starts = matches!(tokens[at].tok, Tok::Ident(_))
            && (at == 0 || tokens[at - 1].tok != Tok::Colons)
            && tokens.get(at + 1).map(|t| &t.tok) == Some(&Tok::Colons);
        if !starts {
            at += 1;
            continue;
        }
        let mut found = Vec::new();
        let end = tree(tokens, at, Vec::new(), &mut found);
        out.extend(found.into_iter().map(|path| (at, path)));
        at = end.max(at + 1);
    }
    out
}

/// The methods of `Path` that read the file system, which the platform layer alone calls.
const FILE_SYSTEM_METHODS: &[&str] = &[
    "canonicalize",
    "exists",
    "is_dir",
    "is_file",
    "is_symlink",
    "metadata",
    "read_dir",
    "read_link",
    "symlink_metadata",
    "try_exists",
];

/// The lines where a method of `Path` that reads the file system is called.
fn file_system_calls(tokens: &[Token]) -> Vec<(usize, &str)> {
    (1..tokens.len().saturating_sub(1))
        .filter(|&at| punct(tokens, at - 1, '.') && punct(tokens, at + 1, '('))
        .filter_map(|at| match &tokens[at].tok {
            Tok::Ident(name) if FILE_SYSTEM_METHODS.contains(&name.as_str()) => Some((at, name.as_str())),
            _ => None,
        })
        .collect()
}

/// The methods that hand out a toolkit's native window, which the platform layer alone takes
/// (POR-02): it is handed a `WindowHandle` instead.
const NATIVE_WINDOW_METHODS: &[&str] = &["gtk_window", "hwnd", "ns_view", "ns_window"];

/// Code that only one OS has, which the platform layer alone holds (POR-02): code for one OS
/// (`target_os`, named with the item it gates, such as `cfg(target_os) on RunEvent::Reopen`),
/// foreign functions (`extern "C"` and `#[link]`), and calls for native windows.
fn os_specific_code(tokens: &[Token]) -> Vec<(usize, String)> {
    let after = |at: usize, c: char| at.checked_sub(1).is_some_and(|before| punct(tokens, before, c));
    tokens
        .iter()
        .enumerate()
        .filter_map(|(at, token)| {
            let Tok::Ident(name) = &token.tok else {
                return None;
            };
            let what = match name.as_str() {
                "target_os" => match gated_item(tokens, at) {
                    Some(item) => format!("cfg(target_os) on {item}"),
                    None => "cfg(target_os)".into(),
                },
                "extern" if matches!(tokens.get(at + 1), Some(Token { tok: Tok::Str(_), .. })) => {
                    "extern".into()
                }
                "link" if after(at, '[') && at >= 2 && punct(tokens, at - 2, '#') => "#[link]".into(),
                method
                    if NATIVE_WINDOW_METHODS.contains(&method)
                        && after(at, '.')
                        && punct(tokens, at + 1, '(') =>
                {
                    format!("{method}()")
                }
                _ => return None,
            };
            Some((at, what))
        })
        .collect()
}

/// The item that the attribute holding the `target_os` at `at` gates, when it starts with a path
/// of more than one name, as `RunEvent::Reopen { .. } =>` does.
fn gated_item(tokens: &[Token], at: usize) -> Option<String> {
    let open = (at.saturating_sub(12)..at)
        .rev()
        .find(|&i| punct(tokens, i, '[') && (punct(tokens, i - 1, '#') || punct(tokens, i - 1, '!')))?;
    let mut next = closing(tokens, open) + 1;
    let mut path = Vec::new();
    while let Some(Token { tok: Tok::Ident(name), .. }) = tokens.get(next) {
        path.push(name.as_str());
        if !matches!(tokens.get(next + 1), Some(Token { tok: Tok::Colons, .. })) {
            break;
        }
        next += 2;
    }
    (path.len() > 1).then(|| path.join("::"))
}

/// The crate module `path` names, from inside `module`, if it starts at `crate` or `super`.
fn resolve(module: &[String], path: &[String]) -> Option<Vec<String>> {
    match path.first()?.as_str() {
        "crate" => Some(path[1..].to_vec()),
        "super" => {
            let mut resolved = module.to_vec();
            let ups = path.iter().take_while(|segment| *segment == "super").count();
            for _ in 0..ups {
                resolved.pop()?;
            }
            resolved.extend_from_slice(&path[ups..]);
            Some(resolved)
        }
        _ => None,
    }
}

/// The module a file is, from its path relative to `src/`.
fn module_of(path: &str) -> Vec<String> {
    let path = path.trim_end_matches(".rs");
    let mut module: Vec<String> = path.split('/').map(str::to_owned).collect();
    if matches!(module.last().map(String::as_str), Some("mod" | "lib")) {
        module.pop();
    }
    module
}

/// The roots of the paths that reach the operating system. Of alacritty's pseudo-terminal, the
/// event loop's interface is the same on every OS, and the rest is the platform layer's.
fn reaches_os(path: &[String]) -> Option<String> {
    let first = path.first()?.as_str();
    if first == "libc" || first == "block2" || first.starts_with("objc2") {
        return Some(first.to_owned());
    }
    match (first, path.get(1).map(String::as_str)) {
        ("std", Some(module @ ("fs" | "process" | "env" | "os"))) => Some(format!("std::{module}")),
        ("alacritty_terminal", Some("tty")) => match path.get(2).map(String::as_str) {
            Some("ChildEvent" | "EventedPty" | "EventedReadWrite" | "Pty") => None,
            _ => Some("alacritty_terminal::tty".into()),
        },
        _ => None,
    }
}

/// Whether code owned by `from` may name what `to` owns.
fn may_depend(
    allowed: &BTreeMap<String, BTreeSet<String>>,
    from: &Owner,
    to: &Owner,
    test: bool,
) -> bool {
    match (from, to) {
        _ if from == to => true,
        (Owner::Outside(file), _) if file == "lib" || file == "fuzz" || file == "architecture" => {
            true
        }
        (Owner::Outside(file), _) if file == "perf" => to.is(PLATFORM),
        (_, Owner::Outside(file)) if file == "perf" => test || !from.is(CORE),
        (_, Owner::Outside(_)) => false,
        (Owner::Component(from), Owner::Component(to)) => {
            allowed.get(from).is_some_and(|depends| depends.contains(to))
        }
        _ => false,
    }
}

struct Source {
    path: String,
    owner: Owner,
    text: String,
    /// Its module is declared under `#[cfg(test)]`, so all of it is test code.
    test_only: bool,
}

impl Source {
    /// Which of its tokens are test code.
    fn test_code(&self, tokens: &[Token]) -> Vec<bool> {
        match self.test_only {
            true => vec![true; tokens.len()],
            false => test_code(tokens),
        }
    }
}

/// The modules declared under `#[cfg(test)]` in the files at `paths`, such as `session::testing`.
fn test_modules(root: &Path, paths: &[String]) -> Vec<Vec<String>> {
    let mut modules = Vec::new();
    for path in paths {
        let tokens = lex(&fs::read_to_string(root.join(path)).unwrap());
        let test = test_code(&tokens);
        let inline = inline_modules(&tokens);
        for at in 0..tokens.len().saturating_sub(2) {
            let declares = tokens[at].tok == Tok::Ident("mod".into())
                && matches!(tokens[at + 1].tok, Tok::Ident(_))
                && punct(&tokens, at + 2, ';');
            if declares && test[at] {
                let Tok::Ident(name) = &tokens[at + 1].tok else { unreachable!() };
                let mut module = module_of(path);
                module.extend(inline[at].iter().cloned());
                module.push(name.clone());
                modules.push(module);
            }
        }
    }
    modules
}

fn sources(map: &[(Owner, Vec<String>)]) -> Vec<Source> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path.strip_prefix(root).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let root = Path::new(MANIFEST).join("src");
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    files.sort();
    let test_modules = test_modules(&root, &files);
    files
        .into_iter()
        .map(|path| Source {
            test_only: test_modules
                .iter()
                .any(|module| module_of(&path).starts_with(module)),
            owner: owner_of(map, &path).unwrap_or_else(|| {
                panic!("src/{path} belongs to no component in README.md's Architecture map (ARC-01)")
            }),
            text: fs::read_to_string(root.join(&path)).unwrap(),
            path,
        })
        .collect()
}

/// Every break of the rules: the file, what it names, and where it first does.
fn violations() -> BTreeMap<(String, String), String> {
    let map = readme_map();
    let allowed = allowed_dependencies();
    let mut found = BTreeMap::new();
    let mut note = |path: &str, what: String, line: usize, why: String| {
        found
            .entry((path.to_owned(), what))
            .or_insert_with(|| format!("src/{path}:{line}: {why}"));
    };
    for source in sources(&map) {
        // main.rs is the binary's own crate, and only starts the library.
        if source.path == "main.rs" {
            continue;
        }
        let tokens = lex(&source.text);
        let test = source.test_code(&tokens);
        let inline = inline_modules(&tokens);
        let file_module = module_of(&source.path);
        let owner = &source.owner;
        let os_exempt = owner.is(PLATFORM)
            || matches!(owner, Owner::Outside(file) if file == "perf" || file == "fuzz" || file == "architecture");
        for (at, path) in paths(&tokens) {
            let line = tokens[at].line;
            let mut module = file_module.clone();
            module.extend(inline[at].iter().cloned());
            if let Some(target) = resolve(&module, &path) {
                let Some(to) = owner_of_module(&map, &target) else {
                    panic!("src/{}:{line}: crate::{} is in no component", source.path, target.join("::"));
                };
                if !may_depend(&allowed, owner, &to, test[at]) {
                    let why = format!(
                        "{} uses {}, which belongs to {}",
                        owner.name(),
                        path.join("::"),
                        to.name()
                    );
                    note(&source.path, to.name().to_owned(), line, why);
                }
            }
            if path[0] == "tauri" && !owner.is(APP) && !owner.outside("lib") && !owner.outside("perf") {
                let why = format!("only App and UI talks to the page, but {} uses tauri", owner.name());
                note(&source.path, "tauri".into(), line, why);
            }
            if let Some(os) = reaches_os(&path) {
                if !os_exempt && !test[at] {
                    let why = format!("only the platform layer reaches the OS, but {} uses {os}", owner.name());
                    note(&source.path, os, line, why);
                }
            }
        }
        for (at, method) in file_system_calls(&tokens) {
            if !os_exempt && !test[at] {
                let why = format!(
                    "only the platform layer reaches the OS, but {} calls Path::{method}",
                    owner.name()
                );
                note(&source.path, "std::fs".into(), tokens[at].line, why);
            }
        }
        for (at, what) in os_specific_code(&tokens) {
            if !os_exempt && !test[at] {
                let why = format!(
                    "only the platform layer has code for one OS, but {} has {what}",
                    owner.name()
                );
                note(&source.path, what, tokens[at].line, why);
            }
        }
        let names_store = owner.is(SETTINGS) || owner.is(APP) || owner.outside("lib");
        if !names_store {
            if let Some(token) = tokens.iter().find(|t| t.tok == Tok::Ident("SettingsStore".into())) {
                let why = format!(
                    "{} reads the settings store; it should be handed values and changes (ARC-06)",
                    owner.name()
                );
                note(&source.path, "SettingsStore".into(), token.line, why);
            }
        }
    }
    found
}

#[test]
fn every_component_depends_only_on_what_section_6_lists() {
    let found = violations();
    let excepted: BTreeSet<(String, String)> = EXCEPTIONS
        .iter()
        .chain(TAURI_ON_ONE_OS)
        .map(|(file, what, _)| (file.to_string(), what.to_string()))
        .collect();
    let unexpected: Vec<&String> = found
        .iter()
        .filter(|(key, _)| !excepted.contains(*key))
        .map(|(_, why)| why)
        .collect();
    let stale: Vec<&(String, String)> =
        excepted.iter().filter(|key| !found.contains_key(*key)).collect();
    assert!(
        unexpected.is_empty() && stale.is_empty(),
        "Breaks of the architecture (SRS §6, README.md's Architecture section):\n{}\n\
         Exceptions that no longer happen, to take off the list: {stale:?}",
        unexpected.iter().map(|why| format!("  {why}")).collect::<Vec<_>>().join("\n"),
    );
}

#[test]
fn section_6_is_acyclic_and_matches_the_map() {
    let allowed = allowed_dependencies();
    let map = readme_map();
    let components: BTreeSet<String> = allowed.keys().cloned().collect();
    assert_eq!(components.len(), 7, "six components and the platform layer (ARC-01)");
    for (owner, _) in &map {
        if let Owner::Component(name) = owner {
            assert!(components.contains(name), "the README maps {name}, which §6 doesn't list");
        }
    }
    for (component, depends) in &allowed {
        for name in depends {
            assert!(components.contains(name), "{component} depends on {name}, which §6 doesn't list");
        }
    }
    // Acyclic (ARC-02): taking away components that depend on nothing left leaves nothing.
    let mut left = allowed.clone();
    while !left.is_empty() {
        let leaves: Vec<String> = left
            .iter()
            .filter(|(_, depends)| depends.iter().all(|d| !left.contains_key(d)))
            .map(|(name, _)| name.clone())
            .collect();
        assert!(!leaves.is_empty(), "§6's dependencies form a cycle among {:?}", left.keys());
        for leaf in leaves {
            left.remove(&leaf);
        }
    }
    assert!(allowed[CORE].is_empty(), "the Terminal Core depends on nothing (ARC-02)");
}

/// Code outside the adapters that may name a shell, and why: it says nothing of how the shell
/// works.
const NAMES_A_SHELL: &[(&str, &str)] = &[
    ("platform/shell.rs", "macOS's own login shell, for an account that names none"),
    ("settings/fields.rs", "a help string's example path"),
];

/// Everything Twominal knows of a shell is in its adapter (ARC-05): outside the adapters'
/// files, no code names a shell Twominal knows, and none says how a shell reads a line.
#[test]
fn shell_knowledge_lives_in_adapters() {
    use crate::session::shell::SHELLS;
    let names: Vec<&str> = SHELLS.iter().map(|known| known.name()).collect();
    let adapters: Vec<String> = names.iter().map(|name| format!("session/shell/{name}.rs")).collect();
    let mut found = BTreeSet::new();
    let mut named = BTreeSet::new();
    for source in sources(&readme_map()) {
        if adapters.contains(&source.path) {
            continue;
        }
        let tokens = lex(&source.text);
        let test = source.test_code(&tokens);
        for (at, token) in tokens.iter().enumerate() {
            if test[at] {
                continue;
            }
            match &token.tok {
                Tok::Str(text) => {
                    let words = text.split(|c: char| !c.is_ascii_alphanumeric());
                    if let Some(name) = words.into_iter().find(|word| names.contains(word)) {
                        named.insert(source.path.clone());
                        if !NAMES_A_SHELL.iter().any(|(file, _)| *file == source.path) {
                            found.insert(format!("src/{}:{} names {name}", source.path, token.line));
                        }
                    }
                }
                // A dialect written out, rather than declared or given methods.
                Tok::Ident(ident) if ident == "Dialect" && punct(&tokens, at + 1, '{') => {
                    let declared = at > 0
                        && matches!(&tokens[at - 1].tok, Tok::Ident(word) if word == "struct" || word == "impl");
                    if !declared {
                        found.insert(format!("src/{}:{} writes a Dialect", source.path, token.line));
                    }
                }
                _ => {}
            }
        }
    }
    let stale: Vec<_> = NAMES_A_SHELL
        .iter()
        .filter(|(file, _)| !named.contains(*file))
        .collect();
    assert!(
        found.is_empty() && stale.is_empty(),
        "Shell knowledge outside the shell adapters (ARC-05): {found:#?}\n\
         Files allowed to name a shell that no longer do: {stale:?}"
    );
}

#[test]
fn the_lexer_sees_paths_and_nothing_else() {
    let source = r##"
        use crate::{platform::fs, settings::{self, Settings as S}};
        // crate::app in a comment
        /* crate::app /* nested */ crate::app */
        let s = "crate::app"; let r = r#"crate::app "quoted""#; let c = '"'; let l: &'a str = x;
        fn f<'a>() { super::super::session::Sessions::<H>::new(); std::fs::read(p); }
        let b = b'\''; let e = '\u{2028}'; crate::perf::mark("x"); if path.is_dir() {}
    "##;
    let tokens = lex(source);
    let found: Vec<String> = paths(&tokens)
        .into_iter()
        .map(|(_, path)| path.join("::"))
        .filter(|path| path.contains("::"))
        .collect();
    assert_eq!(
        found,
        [
            "crate::platform::fs",
            "crate::settings::self",
            "crate::settings::Settings",
            "super::super::session::Sessions",
            "std::fs::read",
            "crate::perf::mark",
        ]
    );
    assert!(tokens.iter().any(|t| t.tok == Tok::Str("crate::app \"quoted\"".into())));
    let calls: Vec<&str> = file_system_calls(&tokens).into_iter().map(|(_, m)| m).collect();
    assert_eq!(calls, ["is_dir"]);
    assert_eq!(tokens.last().unwrap().line, 7);
}

#[test]
fn code_for_one_os_is_seen() {
    let source = r#"
        use std::os::fd::RawFd;
        use alacritty_terminal::tty::{self, EventedPty, Pty};
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => {}
        #[cfg(not(target_os = "macos"))]
        fn stub() {}
        unsafe extern "C" { fn EnableSecureEventInput() -> i32; }
        #[link(name = "Carbon", kind = "framework")]
        extern crate core;
        let window = target.ns_window()?; let link = "extern \"C\" target_os";
    "#;
    let tokens = lex(source);
    let found: Vec<String> = os_specific_code(&tokens).into_iter().map(|(_, what)| what).collect();
    assert_eq!(
        found,
        ["cfg(target_os) on RunEvent::Reopen", "cfg(target_os)", "extern", "#[link]", "ns_window()"]
    );
    let os: Vec<String> = paths(&tokens).iter().filter_map(|(_, path)| reaches_os(path)).collect();
    assert_eq!(os, ["std::os", "alacritty_terminal::tty"]);
}

#[test]
fn test_code_and_inline_modules_are_told_apart() {
    let source = "
        use crate::a;
        #[cfg(test)]
        #[allow(dead_code)]
        mod tests { use super::b; mod inner { fn f() { super::super::c(); } } }
        #[cfg(any(test, fuzzing))] pub mod fuzz;
        #[cfg(not(test))] fn real() { crate::d(); }
    ";
    let tokens = lex(source);
    let test = test_code(&tokens);
    let inline = inline_modules(&tokens);
    let module = module_of("app/windows.rs");
    let resolved: Vec<(String, bool)> = paths(&tokens)
        .into_iter()
        .map(|(at, path)| {
            let mut here = module.clone();
            here.extend(inline[at].iter().cloned());
            (resolve(&here, &path).unwrap().join("::"), test[at])
        })
        .collect();
    assert_eq!(
        resolved,
        [
            ("a".to_owned(), false),
            ("app::windows::b".to_owned(), true),
            ("app::windows::c".to_owned(), true),
            ("d".to_owned(), false),
        ]
    );
    let fuzz = tokens.iter().position(|t| t.tok == Tok::Ident("fuzz".into())).unwrap();
    assert!(test[fuzz]);
    assert_eq!(module_of("session/shell/mod.rs"), ["session", "shell"]);
    assert!(module_of("lib.rs").is_empty());
}

/// The crates a manifest depends on, by name, with whether each is for tests only: those of its
/// `dependencies`, `build-dependencies` and `dev-dependencies` tables, the per-target ones too,
/// but not crates of this repository, named by path.
fn manifest_dependencies(manifest: &str) -> BTreeMap<String, bool> {
    let text = fs::read_to_string(Path::new(MANIFEST).join(manifest)).unwrap();
    let doc: toml_edit::DocumentMut = text.parse().unwrap();
    let mut tables: Vec<&toml_edit::Item> = vec![doc.as_item()];
    if let Some(targets) = doc.get("target").and_then(toml_edit::Item::as_table_like) {
        tables.extend(targets.iter().map(|(_, target)| target));
    }
    let mut found = BTreeMap::new();
    for table in tables {
        for (kind, tests_only) in [
            ("dependencies", false),
            ("build-dependencies", false),
            ("dev-dependencies", true),
        ] {
            let Some(deps) = table.get(kind).and_then(toml_edit::Item::as_table_like) else {
                continue;
            };
            for (name, dep) in deps.iter() {
                let local = dep
                    .as_table_like()
                    .is_some_and(|dep| dep.contains_key("path"));
                if !local {
                    found.insert(name.to_owned(), tests_only);
                }
            }
        }
    }
    found
}

#[test]
fn every_dependency_is_explained() {
    let readme = fs::read_to_string(Path::new(MANIFEST).join("../README.md")).unwrap();
    let section = readme
        .split("\n## Dependencies\n")
        .nth(1)
        .expect("README.md has a Dependencies section")
        .split("\n## ")
        .next()
        .unwrap();
    // The first cell of each row names its crates in backticks, and says whether they serve
    // tests or fuzzing only.
    let mut explained = BTreeMap::new();
    for row in section.lines().filter(|line| line.starts_with('|')).skip(2) {
        let first = row.split('|').nth(1).unwrap();
        let only = if first.contains("(tests only)") {
            "tests"
        } else if first.contains("(fuzzing only)") {
            "fuzzing"
        } else {
            "the app"
        };
        for name in first.split('`').skip(1).step_by(2) {
            explained.insert(name.to_owned(), only);
        }
    }
    let mut used = BTreeMap::new();
    for (name, tests_only) in manifest_dependencies("Cargo.toml") {
        used.insert(name, if tests_only { "tests" } else { "the app" });
    }
    for (name, _) in manifest_dependencies("fuzz/Cargo.toml") {
        used.entry(name).or_insert("fuzzing");
    }
    assert_eq!(
        explained, used,
        "README.md's Dependencies table and the manifests differ (ARC-07): each crate needs a \
         row saying why, marked \"(tests only)\" or \"(fuzzing only)\" when that's all it serves"
    );
}
