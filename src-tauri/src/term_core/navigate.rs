//! Moving a point through the grid's text: by words, within a line, to a character or to the
//! matching bracket, and to the shell's prompts. Copy mode builds its keys on these (VIM-11,
//! VIM-13); they read the grid and know nothing of keys or modes.
//!
//! Text reads as the user sees it: rows a program's output soft-wrapped continue one line, and
//! the blanks that pad a row after its last character are not part of it, so a blank row is an
//! empty line. Words are told apart the way Vim does: keyword characters (letters, digits,
//! marks and `_`), other non-blank characters, and blanks; a WORD is anything but blanks.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::Term;

use super::links;

/// A character's kind for word motions. `Break` is the end of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Blank,
    Other,
    Keyword,
    Break,
}

fn class_of(c: char, big: bool) -> Class {
    if c.is_whitespace() || c == '\0' {
        Class::Blank
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Keyword
    } else {
        Class::Other
    }
}

/// Whether a cell holds a character, rather than the second half of a wide one or the space left
/// at a row's end when a wide character did not fit.
fn holds_char(cell: &Cell) -> bool {
    !cell
        .flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
}

fn is_blank(cell: &Cell) -> bool {
    class_of(cell.c, true) == Class::Blank
}

/// Whether the row continues on the next one.
fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    term.grid()[line][term.last_column()]
        .flags
        .contains(Flags::WRAPLINE)
}

/// The first and last rows of the line holding `line`.
fn rows_of<T>(term: &Term<T>, line: Line) -> (Line, Line) {
    let mut first = line;
    while first > term.topmost_line() && wraps(term, first - 1) {
        first -= 1;
    }
    let mut last = line;
    while last < term.bottommost_line() && wraps(term, last) {
        last += 1;
    }
    (first, last)
}

/// One line's characters, up to its last non-blank one.
struct LineText {
    first: Line,
    last: Line,
    chars: Vec<(Point, char)>,
}

impl LineText {
    fn at<T>(term: &Term<T>, line: Line) -> Self {
        let (first, last) = rows_of(term, line);
        let grid = term.grid();
        let mut chars = Vec::new();
        let mut end = 0;
        for row in first.0..=last.0 {
            for col in 0..term.columns() {
                let cell = &grid[Line(row)][Column(col)];
                if !holds_char(cell) {
                    continue;
                }
                chars.push((Point::new(Line(row), Column(col)), cell.c));
                if !is_blank(cell) {
                    end = chars.len();
                }
            }
        }
        chars.truncate(end);
        Self { first, last, chars }
    }

    /// Where the line ends: the cell after its last character, or that character when the row
    /// has no room after it, or the line's start when it is empty.
    fn end<T>(&self, term: &Term<T>) -> Point {
        let Some(&(last, _)) = self.chars.last() else {
            return Point::new(self.first, Column(0));
        };
        let wide = term.grid()[last].flags.contains(Flags::WIDE_CHAR);
        let column = last.column.0 + if wide { 2 } else { 1 };
        if column > term.last_column().0 {
            last
        } else {
            Point::new(last.line, Column(column))
        }
    }

    /// The character at `point`, the first cell of a character, or the end of the line if
    /// `point` is past its text.
    fn index_of(&self, point: Point) -> usize {
        match self.chars.last() {
            Some(&(last, _)) if point <= last => self
                .chars
                .iter()
                .rposition(|&(at, _)| at <= point)
                .unwrap_or(0),
            _ => self.chars.len(),
        }
    }
}

/// A place in the text: a character of a line, or its end.
struct Reader<'a, T> {
    term: &'a Term<T>,
    /// The last row the text goes to.
    bottom: Line,
    big: bool,
    line: LineText,
    /// Index into `line.chars`; its length is the line's end.
    at: usize,
}

impl<'a, T> Reader<'a, T> {
    fn new(term: &'a Term<T>, point: Point, big: bool) -> Self {
        let point = char_start(term, point);
        let bottom = content_bottom(term).max(point.line);
        let line = LineText::at(term, point.line);
        let at = line.index_of(point);
        Self {
            term,
            bottom,
            big,
            line,
            at,
        }
    }

    fn class(&self) -> Class {
        match self.line.chars.get(self.at) {
            Some(&(_, c)) => class_of(c, self.big),
            None => Class::Break,
        }
    }

    /// Where the reader is: its character, or the line's end.
    fn point(&self) -> Point {
        match self.line.chars.get(self.at) {
            Some(&(point, _)) => point,
            None => self.line.end(self.term),
        }
    }

    /// Steps to the next character or line end; false at the end of the text.
    fn forward(&mut self) -> bool {
        if self.at < self.line.chars.len() {
            self.at += 1;
            return true;
        }
        if self.line.last >= self.bottom {
            return false;
        }
        self.line = LineText::at(self.term, self.line.last + 1);
        self.at = 0;
        true
    }

    /// Steps to the previous character or line end; false at the start of the text.
    fn back(&mut self) -> bool {
        if self.at > 0 {
            self.at -= 1;
            return true;
        }
        if self.line.first <= self.term.topmost_line() {
            return false;
        }
        self.line = LineText::at(self.term, self.line.first - 1);
        self.at = self.line.chars.len();
        true
    }

    /// The class one step back, without moving.
    fn class_before(&self) -> Option<Class> {
        if self.at > 0 {
            return Some(match self.line.chars.get(self.at - 1) {
                Some(&(_, c)) => class_of(c, self.big),
                None => Class::Break,
            });
        }
        // Before a line's first character comes the end of the line above.
        (self.line.first > self.term.topmost_line()).then_some(Class::Break)
    }

    fn class_after(&self) -> Option<Class> {
        if self.at + 1 < self.line.chars.len() {
            return Some(class_of(self.line.chars[self.at + 1].1, self.big));
        }
        if self.at + 1 == self.line.chars.len() {
            return Some(Class::Break);
        }
        if self.line.last >= self.bottom {
            return None;
        }
        let next = LineText::at(self.term, self.line.last + 1);
        Some(
            next.chars
                .first()
                .map_or(Class::Break, |&(_, c)| class_of(c, self.big)),
        )
    }
}

/// `w` / `W`: the start of the next word, an empty line counting as one. At the end of the text,
/// the end of the last line.
pub fn word<T>(term: &Term<T>, from: Point, big: bool) -> Point {
    let mut r = Reader::new(term, from, big);
    let own = r.class();
    if own != Class::Blank && own != Class::Break {
        while r.class() == own {
            if !r.forward() {
                return r.point();
            }
        }
    }
    loop {
        match r.class() {
            Class::Blank => {}
            Class::Break => {
                if !r.forward() {
                    return r.point();
                }
                if r.class() == Class::Break && r.line.chars.is_empty() {
                    break;
                }
                continue;
            }
            _ => break,
        }
        if !r.forward() {
            break;
        }
    }
    r.point()
}

/// `b` / `B`: the start of this word, or of the one before, an empty line counting as one.
pub fn back<T>(term: &Term<T>, from: Point, big: bool) -> Point {
    let mut r = Reader::new(term, from, big);
    if !r.back() {
        return r.point();
    }
    while let Some(before) = r.class_before() {
        match r.class() {
            Class::Blank => {}
            Class::Break => {
                if before == Class::Break && r.line.chars.is_empty() {
                    return r.point();
                }
            }
            _ => break,
        }
        r.back();
    }
    let own = r.class();
    if own == Class::Blank || own == Class::Break {
        return r.point();
    }
    while r.class_before() == Some(own) {
        r.back();
    }
    r.point()
}

/// `e` / `E`: the end of this word, or of the next one.
pub fn end<T>(term: &Term<T>, from: Point, big: bool) -> Point {
    let mut r = Reader::new(term, from, big);
    let mut last = r.point();
    if !r.forward() {
        return last;
    }
    while matches!(r.class(), Class::Blank | Class::Break) {
        if !r.forward() {
            return last;
        }
    }
    let own = r.class();
    while r.class_after() == Some(own) {
        r.forward();
    }
    last = r.point();
    last
}

/// `h` and `l`: `count` characters back or on along the line, no further than its first or
/// last character; with `past_end`, as for `l` with an operator, as far as the line's end. A
/// point past the text only moves back.
pub fn step<T>(term: &Term<T>, from: Point, count: usize, back: bool, past_end: bool) -> Point {
    let from = char_start(term, from);
    let line = LineText::at(term, from.line);
    let n = line.chars.len();
    let at = line.index_of(from);
    let index = if back {
        at.saturating_sub(count)
    } else if at >= n {
        return from;
    } else {
        (at + count).min(if past_end { n } else { n - 1 })
    };
    match line.chars.get(index) {
        Some(&(point, _)) => point,
        None => line.end(term),
    }
}

/// The point itself if it is on the text of its line, else the line's last character, or its
/// start when it is empty: where a click puts the cursor.
pub fn clamp_to_text<T>(term: &Term<T>, point: Point) -> Point {
    let point = char_start(term, point);
    let line = LineText::at(term, point.line);
    match line.chars.last() {
        Some(&(last, _)) if point > last => last,
        Some(_) => point,
        None => Point::new(line.first, Column(0)),
    }
}

/// `0`: the start of the line, soft wraps included.
pub fn line_start<T>(term: &Term<T>, from: Point) -> Point {
    Point::new(rows_of(term, from.line).0, Column(0))
}

/// `^`: the line's first non-blank character, or its start.
pub fn first_non_blank<T>(term: &Term<T>, from: Point) -> Point {
    let line = LineText::at(term, from.line);
    line.chars
        .iter()
        .find(|&&(_, c)| class_of(c, true) != Class::Blank)
        .map_or(Point::new(line.first, Column(0)), |&(point, _)| point)
}

/// `$`: the line's last non-blank character, or its start.
pub fn line_end<T>(term: &Term<T>, from: Point) -> Point {
    let line = LineText::at(term, from.line);
    line.chars
        .last()
        .map_or(Point::new(line.first, Column(0)), |&(point, _)| point)
}

/// The line's first and last rows.
pub fn line_rows<T>(term: &Term<T>, line: Line) -> (Line, Line) {
    rows_of(term, line)
}

/// The column of the row's last non-blank character, if it has one.
pub fn row_end<T>(term: &Term<T>, line: Line) -> Option<Column> {
    let row = &term.grid()[line];
    (0..term.columns())
        .rev()
        .map(Column)
        .find(|&col| holds_char(&row[col]) && !is_blank(&row[col]))
}

/// The last row with text, or the terminal cursor's if it is lower: the bottom of the output,
/// so motions don't land in the empty rows below a prompt.
pub fn content_bottom<T>(term: &Term<T>) -> Line {
    let cursor = term.grid().cursor.point.line;
    let mut line = term.bottommost_line();
    while line > cursor && row_end(term, line).is_none() {
        line -= 1;
    }
    line.max(cursor).min(term.bottommost_line())
}

/// The text of the character at `point`, combining marks included.
fn text_at<T>(term: &Term<T>, point: Point) -> String {
    let cell = &term.grid()[point];
    let mut text = String::from(cell.c);
    if let Some(zerowidth) = cell.zerowidth() {
        text.extend(zerowidth);
    }
    text
}

/// `f`, `F`, `t` or `T`: the `count`th `target` after (or before, `back`) `from` on its line, or
/// for `till` the character next to it. `again`, for `;` and `,`, lets a `till` that stops next to
/// its character look past it. `None` if the line doesn't have that many.
pub fn find_char<T>(
    term: &Term<T>,
    from: Point,
    target: &str,
    back: bool,
    till: bool,
    count: usize,
    again: bool,
) -> Option<Point> {
    let line = LineText::at(term, from.line);
    let n = line.chars.len();
    if n == 0 || target.is_empty() {
        return None;
    }
    let mut at = line.index_of(char_start(term, from)).min(n - 1);
    if till && again {
        at = if back {
            at.saturating_sub(1)
        } else {
            (at + 1).min(n - 1)
        };
    }
    let matches = |i: usize| text_at(term, line.chars[i].0) == target;
    let mut found = at;
    for _ in 0..count.max(1) {
        found = if back {
            (0..found).rev().find(|&i| matches(i))?
        } else {
            (found + 1..n).find(|&i| matches(i))?
        };
    }
    let index = match (till, back) {
        (false, _) => found,
        (true, false) => found - 1,
        (true, true) => found + 1,
    };
    Some(line.chars[index].0)
}

/// `%`: the partner of the first bracket at or after `from` on its line.
pub fn matching_bracket<T>(term: &Term<T>, from: Point) -> Option<Point> {
    let line = LineText::at(term, from.line);
    let start = line.index_of(char_start(term, from));
    let &(bracket, _) = line.chars[start..]
        .iter()
        .find(|&&(_, c)| "([{}])".contains(c))?;
    term.bracket_search(bracket)
}

/// The prompt link of the row's last tagged cell, if any.
fn prompt_link<T>(term: &Term<T>, line: Line) -> Option<Hyperlink> {
    let row = &term.grid()[line];
    (0..term.columns())
        .rev()
        .map(|col| &row[Column(col)])
        .find(|cell| links::is_prompt(cell))
        .and_then(Cell::hyperlink)
}

fn row_has<T>(term: &Term<T>, line: Line, link: &Hyperlink) -> bool {
    let row = &term.grid()[line];
    (0..term.columns()).any(|col| row[Column(col)].hyperlink().as_ref() == Some(link))
}

/// Where the command of the prompt drawn on `line` starts, if a prompt ends on that row: the
/// cell after the prompt's first stretch of tagged cells. A prompt that spans several rows ends
/// on its last, where its command goes.
fn prompt_at<T>(term: &Term<T>, line: Line) -> Option<Point> {
    let link = prompt_link(term, line)?;
    if line < term.bottommost_line() && row_has(term, line + 1, &link) {
        return None;
    }
    let row = &term.grid()[line];
    let tagged = |col: usize| row[Column(col)].hyperlink().as_ref() == Some(&link);
    let first = (0..term.columns()).find(|&col| tagged(col))?;
    let after = (first..term.columns())
        .find(|&col| !tagged(col))
        .unwrap_or(term.last_column().0);
    Some(Point::new(line, Column(after)))
}

/// The nearest prompt above (`back`) or below the row `from`, at the start of its command. Only
/// prompts the session tagged count (`links::PROMPT_SCHEME`).
pub fn prompt<T>(term: &Term<T>, from: Line, back: bool) -> Option<Point> {
    if back {
        (term.topmost_line().0..from.0)
            .rev()
            .find_map(|line| prompt_at(term, Line(line)))
    } else {
        (from.0 + 1..=term.bottommost_line().0).find_map(|line| prompt_at(term, Line(line)))
    }
}

/// The first cell of the character at `point`, when it is the second half of a wide one.
pub fn char_start<T>(term: &Term<T>, point: Point) -> Point {
    term.expand_wide(point, Direction::Left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_core::test::Harness;
    use alacritty_terminal::event::VoidListener;

    fn at(line: i32, column: usize) -> Point {
        Point::new(Line(line), Column(column))
    }

    fn harness(cols: usize, rows: usize, text: &str) -> Harness<VoidListener> {
        let mut h = Harness::new(cols, rows);
        h.feed(text.replace('\n', "\r\n").as_bytes());
        h
    }

    /// Where a motion goes, repeated from `from`, as `(line, column)` pairs.
    fn walk(
        h: &Harness<VoidListener>,
        from: Point,
        steps: usize,
        motion: impl Fn(&Term<VoidListener>, Point) -> Point,
    ) -> Vec<(i32, usize)> {
        let mut point = from;
        (0..steps)
            .map(|_| {
                point = motion(&h.term, point);
                (point.line.0, point.column.0)
            })
            .collect()
    }

    #[test]
    fn w_stops_at_keywords_punctuation_and_empty_lines() {
        let h = harness(20, 6, "foo.bar --x\n\nlast word");
        let w = |t: &Term<_>, p| word(t, p, false);
        assert_eq!(
            walk(&h, at(0, 0), 6, w),
            [(0, 3), (0, 4), (0, 8), (0, 10), (1, 0), (2, 0)]
        );
        let big = |t: &Term<_>, p| word(t, p, true);
        assert_eq!(walk(&h, at(0, 0), 3, big), [(0, 8), (1, 0), (2, 0)]);
    }

    #[test]
    fn w_at_the_end_of_the_text_goes_to_the_end_of_the_last_line() {
        let h = harness(20, 6, "one two");
        assert_eq!(word(&h.term, at(0, 4), false), at(0, 7));
    }

    #[test]
    fn b_and_e_mirror_w() {
        let h = harness(20, 6, "foo.bar --x\n\nlast word");
        let b = |t: &Term<_>, p| back(t, p, false);
        assert_eq!(
            walk(&h, at(2, 5), 7, b),
            [(2, 0), (1, 0), (0, 10), (0, 8), (0, 4), (0, 3), (0, 0)]
        );
        let e = |t: &Term<_>, p| end(t, p, false);
        assert_eq!(
            walk(&h, at(0, 0), 5, e),
            [(0, 2), (0, 3), (0, 6), (0, 9), (0, 10)]
        );
        assert_eq!(
            end(&h.term, at(0, 10), false),
            at(2, 3),
            "e skips the empty line"
        );
        assert_eq!(end(&h.term, at(0, 0), true), at(0, 6));
    }

    #[test]
    fn soft_wrapped_rows_are_one_line_and_hard_breaks_end_words() {
        // "abcdefgh" wraps after five columns; "ij" starts a line of its own.
        let h = harness(5, 6, "abcdefgh\nij");
        assert_eq!(word(&h.term, at(0, 0), false), at(2, 0));
        assert_eq!(back(&h.term, at(1, 2), false), at(0, 0));
        assert_eq!(end(&h.term, at(0, 0), false), at(1, 2));
        assert_eq!(line_start(&h.term, at(1, 1)), at(0, 0));
        assert_eq!(line_end(&h.term, at(0, 1)), at(1, 2));
    }

    #[test]
    fn wide_characters_are_one_character() {
        let h = harness(20, 3, "中文 ab");
        assert_eq!(word(&h.term, at(0, 0), false), at(0, 5));
        assert_eq!(
            word(&h.term, at(0, 1), false),
            at(0, 5),
            "from its second half"
        );
        assert_eq!(end(&h.term, at(0, 0), false), at(0, 2));
        assert_eq!(char_start(&h.term, at(0, 3)), at(0, 2));
    }

    #[test]
    fn line_start_first_non_blank_and_end() {
        let h = harness(20, 3, "   indented text   \n");
        assert_eq!(line_start(&h.term, at(0, 8)), at(0, 0));
        assert_eq!(first_non_blank(&h.term, at(0, 8)), at(0, 3));
        assert_eq!(line_end(&h.term, at(0, 0)), at(0, 15));
        assert_eq!(
            first_non_blank(&h.term, at(1, 4)),
            at(1, 0),
            "an empty line"
        );
        assert_eq!(row_end(&h.term, Line(0)), Some(Column(15)));
        assert_eq!(row_end(&h.term, Line(1)), None);
    }

    #[test]
    fn find_char_stays_on_the_line_and_counts() {
        let h = harness(20, 3, "a-b-c-d\nx-y");
        let f = |from, target, back, till, count, again| {
            find_char(&h.term, from, target, back, till, count, again)
        };
        assert_eq!(f(at(0, 0), "-", false, false, 1, false), Some(at(0, 1)));
        assert_eq!(f(at(0, 0), "-", false, false, 3, false), Some(at(0, 5)));
        assert_eq!(f(at(0, 0), "-", false, false, 4, false), None);
        assert_eq!(f(at(0, 0), "c", false, true, 1, false), Some(at(0, 3)));
        assert_eq!(f(at(0, 6), "b", true, false, 1, false), Some(at(0, 2)));
        assert_eq!(f(at(0, 6), "b", true, true, 1, false), Some(at(0, 3)));
        assert_eq!(
            f(at(0, 0), "x", false, false, 1, false),
            None,
            "x is on the next line"
        );
        // `;` after `t-` stands next to the `-`: it looks past it.
        assert_eq!(f(at(0, 0), "-", false, true, 1, true), Some(at(0, 2)));
    }

    #[test]
    fn find_char_matches_characters_with_combining_marks() {
        let h = harness(20, 3, "cafe\u{301} cafe");
        assert_eq!(
            find_char(&h.term, at(0, 0), "e\u{301}", false, false, 1, false),
            Some(at(0, 3))
        );
        assert_eq!(
            find_char(&h.term, at(0, 0), "e", false, false, 1, false),
            Some(at(0, 8))
        );
    }

    #[test]
    fn percent_jumps_from_the_first_bracket_on_the_line() {
        let h = harness(20, 4, "if (a[1]) {\n  x\n}");
        assert_eq!(matching_bracket(&h.term, at(0, 0)), Some(at(0, 8)));
        assert_eq!(matching_bracket(&h.term, at(0, 5)), Some(at(0, 7)));
        assert_eq!(matching_bracket(&h.term, at(0, 9)), Some(at(2, 0)));
        assert_eq!(matching_bracket(&h.term, at(1, 0)), None);
    }

    /// Output as the session hands it to the parser: each prompt tagged from `A` to `B`.
    fn tagged(prompts: &[(&str, &str, &str)]) -> String {
        let mut out = String::new();
        for (n, (prompt, command, output)) in prompts.iter().enumerate() {
            let n = n + 1;
            out.push_str(&format!(
                "\x1b]8;id=p{n};twominal-prompt:{n}\x1b\\{prompt}\x1b]8;;\x1b\\{command}\r\n{output}"
            ));
        }
        out
    }

    #[test]
    fn prompts_are_found_at_the_start_of_their_command() {
        let text = tagged(&[
            ("~ $ ", "ls", "a\r\nb\r\n"),
            ("~ $ ", "", ""),
            ("~/src\r\n> ", "make", "done\r\n"),
            ("~ $ ", "", ""),
        ]);
        let mut h = Harness::new(20, 12);
        h.feed(text.as_bytes());
        let up = |line: i32| prompt(&h.term, Line(line), true);
        let down = |line: i32| prompt(&h.term, Line(line), false);
        assert_eq!(up(9), Some(at(7, 4)));
        assert_eq!(up(7), Some(at(5, 2)), "the second row of a two-row prompt");
        assert_eq!(up(5), Some(at(3, 4)));
        assert_eq!(up(3), Some(at(0, 4)));
        assert_eq!(up(0), None);
        assert_eq!(down(0), Some(at(3, 4)));
        assert_eq!(down(4), Some(at(5, 2)));
        assert_eq!(down(7), None);
    }

    #[test]
    fn prompts_are_found_in_history() {
        let text = tagged(&[("$ ", "seq 20", &"x\r\n".repeat(20)), ("$ ", "", "")]);
        let mut h = Harness::new(20, 5);
        h.feed(text.as_bytes());
        let first = prompt(&h.term, Line(0), true).unwrap();
        assert!(first.line.0 < 0, "{first:?}");
        assert_eq!(first.column, Column(2));
        assert_eq!(h.term.grid()[first.line][Column(0)].c, '$');
    }

    #[test]
    fn a_partial_line_before_a_prompt_is_not_a_prompt() {
        // zsh marks output that ended without a newline with `%`, then starts a new row.
        let mut h = Harness::new(10, 6);
        h.feed(b"out\x1b]8;id=p1;twominal-prompt:1\x1b\\%         \r\x1b[K$ \x1b]8;;\x1b\\cmd");
        assert_eq!(prompt(&h.term, Line(5), true), Some(at(1, 2)));
    }

    #[test]
    fn content_bottom_skips_the_empty_rows_below_the_prompt() {
        let h = harness(20, 10, "one\ntwo\n$ ");
        assert_eq!(content_bottom(&h.term), Line(2));
        let h = harness(20, 10, "one\n\n\n");
        assert_eq!(content_bottom(&h.term), Line(3), "the cursor's row");
    }
}
