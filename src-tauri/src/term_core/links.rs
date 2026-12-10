//! Links and file paths under the pointer (TERM-11).
//!
//! Explicit hyperlinks (OSC 8) come first. Otherwise the text around the point is taken as a
//! token, bounded by whitespace, quotes, brackets and the like, and recognised as a URL or as a
//! path candidate. Whether a path exists is for the caller to decide; this module only reads the
//! grid.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Boundary, Direction, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::Term;

/// Longest link or token followed in each direction, in cells.
const MAX_CELLS: usize = 4096;
/// URL schemes recognised in plain text. Opening applies its own rules (`platform::open`).
const SCHEMES: &[&str] = &["http://", "https://", "ftp://", "mailto:", "file:"];
/// Trailing characters that end a sentence rather than a link, e.g. `see https://x.org.`
const TRAILING: &[char] = &['.', ',', ':', ';', '!', '?', '\'', '"'];
/// The scheme of the links that mark a shell's prompts, so they keep their place in the grid as
/// it scrolls and reflows (VIM-13). They mark prompts, not links: lookups here skip them.
pub const PROMPT_SCHEME: &str = "twominal-prompt:";

/// A range of grid cells and the text they hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub text: String,
    pub start: Point,
    pub end: Point,
}

/// What a token names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Url(String),
    /// A path as written, without a `:line[:column]` suffix. It may not exist.
    Path(String),
}

/// Whether a cell is part of a prompt marked with `PROMPT_SCHEME`.
pub fn is_prompt(cell: &Cell) -> bool {
    cell.hyperlink()
        .is_some_and(|link| link.uri().starts_with(PROMPT_SCHEME))
}

/// The OSC 8 hyperlink at `point`: its URI and the cells it covers.
pub fn hyperlink_at<T>(term: &Term<T>, point: Point) -> Option<Found> {
    let point = term.expand_wide(point, Direction::Left);
    let link = term.grid()[point]
        .hyperlink()
        .filter(|link| !link.uri().starts_with(PROMPT_SCHEME))?;
    let same = |cell: &Cell| cell.hyperlink().as_ref() == Some(&link);
    Some(Found {
        text: link.uri().to_owned(),
        start: extend(term, point, Direction::Left, same),
        end: extend(term, point, Direction::Right, same),
    })
}

/// The token around `point`, with sentence punctuation trimmed from its end.
pub fn token_at<T>(term: &Term<T>, point: Point) -> Option<Found> {
    let point = term.expand_wide(point, Direction::Left);
    let part_of_token = |cell: &Cell| !is_separator(cell.c);
    if !part_of_token(&term.grid()[point]) {
        return None;
    }
    let start = extend(term, point, Direction::Left, part_of_token);
    let end = extend(term, point, Direction::Right, part_of_token);

    let mut cells = cells_between(term, start, end);
    while cells.len() > 1
        && cells
            .last()
            .is_some_and(|(_, text)| text.chars().count() == 1 && text.ends_with(TRAILING))
    {
        cells.pop();
    }
    let end = term.expand_wide(cells.last()?.0, Direction::Right);
    let text: String = cells.into_iter().map(|(_, text)| text).collect();
    // A pointer on trimmed punctuation points at nothing.
    (point <= end && text.contains(char::is_alphanumeric)).then_some(Found { text, start, end })
}

/// Recognises a URL in a plain-text token, or takes it as a path candidate.
pub fn classify(token: &str) -> Option<Target> {
    let lower = token.to_ascii_lowercase();
    if SCHEMES
        .iter()
        .any(|scheme| lower.starts_with(scheme) && token.len() > scheme.len())
    {
        return Some(Target::Url(token.to_owned()));
    }
    if token.contains("://") {
        return None;
    }
    let path = strip_position(token);
    (!path.is_empty()).then(|| Target::Path(path.to_owned()))
}

/// `src/main.rs:12:5` → `src/main.rs`, as compilers and `grep -n` print them.
fn strip_position(token: &str) -> &str {
    let mut path = token;
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((rest, number))
                if !rest.is_empty()
                    && !number.is_empty()
                    && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                path = rest
            }
            _ => break,
        }
    }
    path
}

fn is_separator(c: char) -> bool {
    c.is_whitespace()
        || c == '\0'
        || "\"'`()[]{}<>|,;".contains(c)
        // Box drawing and block elements, e.g. the borders of a TUI.
        || ('\u{2500}'..='\u{259f}').contains(&c)
}

/// Walks from `from` while cells pass `keep`, within one line and its soft-wrapped
/// continuations. Returns the last cell that passed.
fn extend<T>(
    term: &Term<T>,
    from: Point,
    direction: Direction,
    keep: impl Fn(&Cell) -> bool,
) -> Point {
    let grid = term.grid();
    let last_column = term.last_column();
    let mut point = from;
    for _ in 0..MAX_CELLS {
        let next = match direction {
            Direction::Left => point.sub(term, Boundary::Grid, 1),
            Direction::Right => point.add(term, Boundary::Grid, 1),
        };
        if next == point {
            break;
        }
        if next.line != point.line {
            let upper = next.line.min(point.line);
            if !grid[upper][last_column].flags.contains(Flags::WRAPLINE) {
                break;
            }
        }
        let cell = &grid[next];
        // The second half of a wide character belongs to its first half.
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            let owner = term.expand_wide(next, Direction::Left);
            if owner != next && !keep(&grid[owner]) {
                break;
            }
            point = next;
            continue;
        }
        if !keep(cell) {
            break;
        }
        point = next;
    }
    point
}

/// The text of each character cell from `start` to `end`, skipping spacer cells.
fn cells_between<T>(term: &Term<T>, start: Point, end: Point) -> Vec<(Point, String)> {
    let grid = term.grid();
    let mut cells = Vec::new();
    let mut point = start;
    loop {
        let cell = &grid[point];
        if !cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            let mut text = String::from(cell.c);
            if let Some(zerowidth) = cell.zerowidth() {
                text.extend(zerowidth);
            }
            cells.push((point, text));
        }
        if point >= end || cells.len() > 2 * MAX_CELLS {
            break;
        }
        point = point.add(term, Boundary::Grid, 1);
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_core::test::Harness;
    use alacritty_terminal::index::{Column, Line};

    fn at(line: i32, column: usize) -> Point {
        Point::new(Line(line), Column(column))
    }

    #[test]
    fn explicit_hyperlinks_cover_their_text() {
        let mut h = Harness::new(30, 2);
        h.feed(b"see \x1b]8;;https://example.com/a\x1b\\the docs\x1b]8;;\x1b\\ now");
        let found = hyperlink_at(&h.term, at(0, 6)).unwrap();
        assert_eq!(found.text, "https://example.com/a");
        assert_eq!((found.start, found.end), (at(0, 4), at(0, 11)));
        assert_eq!(hyperlink_at(&h.term, at(0, 13)), None);
    }

    #[test]
    fn prompt_tags_are_not_links() {
        let mut h = Harness::new(30, 2);
        h.feed(b"\x1b]8;id=p1;twominal-prompt:1\x1b\\~/src $\x1b]8;;\x1b\\ ls");
        assert!(is_prompt(&h.term.grid()[at(0, 0)]));
        assert!(!is_prompt(&h.term.grid()[at(0, 8)]));
        assert_eq!(hyperlink_at(&h.term, at(0, 2)), None);
        assert_eq!(token_at(&h.term, at(0, 2)).unwrap().text, "~/src");
    }

    #[test]
    fn tokens_stop_at_separators_and_drop_trailing_punctuation() {
        let mut h = Harness::new(60, 2);
        h.feed(b"Docs: (https://example.com/a?b=1). Edit src/main.rs:12:5, then");
        let url = token_at(&h.term, at(0, 12)).unwrap();
        assert_eq!(url.text, "https://example.com/a?b=1");
        assert_eq!((url.start, url.end), (at(0, 7), at(0, 31)));

        let path = token_at(&h.term, at(0, 42)).unwrap();
        assert_eq!(path.text, "src/main.rs:12:5");
        assert_eq!(path.end, at(0, 55));
        assert_eq!(token_at(&h.term, at(0, 0)).unwrap().text, "Docs");
        assert_eq!(
            token_at(&h.term, at(0, 4)),
            None,
            "the trimmed ':' is not part of it"
        );
    }

    #[test]
    fn tokens_follow_soft_wraps_only() {
        let mut h = Harness::new(10, 3);
        h.feed(b"/usr/local/bin\r\nnext");
        let found = token_at(&h.term, at(1, 1)).unwrap();
        assert_eq!(found.text, "/usr/local/bin");
        assert_eq!(token_at(&h.term, at(2, 0)).unwrap().text, "next");
    }

    #[test]
    fn wide_characters_belong_to_tokens() {
        let mut h = Harness::new(20, 1);
        h.feed("~/文档/a.txt x".as_bytes());
        let found = token_at(&h.term, at(0, 3)).unwrap();
        assert_eq!(found.text, "~/文档/a.txt");
        assert_eq!(found.end, at(0, 11));
    }

    #[test]
    fn tokens_are_classified() {
        assert_eq!(
            classify("HTTPS://x.org/a"),
            Some(Target::Url("HTTPS://x.org/a".into()))
        );
        assert_eq!(
            classify("mailto:me@x.org"),
            Some(Target::Url("mailto:me@x.org".into()))
        );
        assert_eq!(classify("https://"), None);
        assert_eq!(classify("vscode://file/x"), None);
        assert_eq!(
            classify("src/main.rs:12:5"),
            Some(Target::Path("src/main.rs".into()))
        );
        assert_eq!(
            classify("notes.txt:3"),
            Some(Target::Path("notes.txt".into()))
        );
        assert_eq!(classify("a:b"), Some(Target::Path("a:b".into())));
    }
}
