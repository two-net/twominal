//! Find in the scrollback (TERM-10): literal text, case-insensitive unless asked otherwise.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::Term;
use serde::Serialize;

/// Matches counted at most; beyond this the count shows as "10,000+".
pub const MAX_MATCHES: usize = 10_000;
/// Lines searched beyond each edge of the view, so matches that cross the edge are found.
const VIEW_MARGIN: i32 = 100;

/// Where Find stands: the focused match (1-based) and how many there are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindStatus {
    pub index: Option<usize>,
    pub count: usize,
    /// More matches exist than were counted.
    pub capped: bool,
}

/// Escapes regex syntax so the query matches literally.
pub fn escape(query: &str) -> String {
    let mut escaped = String::with_capacity(query.len());
    for c in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// The search for `query`, or `None` when there is nothing to search for. The case flag is
/// explicit, so an uppercase letter does not switch on case sensitivity by itself.
pub fn regex(query: &str, case_sensitive: bool) -> Option<RegexSearch> {
    if query.is_empty() {
        return None;
    }
    let flags = if case_sensitive { "(?-i)" } else { "(?i)" };
    RegexSearch::new(&format!("{flags}{}", escape(query))).ok()
}

/// Every match in the scrollback and screen, top to bottom, and whether there were more than
/// [`MAX_MATCHES`].
pub fn all_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> (Vec<Match>, bool) {
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    let mut matches: Vec<Match> = RegexIter::new(start, end, Direction::Right, term, regex)
        .take(MAX_MATCHES + 1)
        .collect();
    let capped = matches.len() > MAX_MATCHES;
    matches.truncate(MAX_MATCHES);
    (matches, capped)
}

/// The matches that show in the viewport.
pub fn visible_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<Match> {
    let offset = term.grid().display_offset() as i32;
    let rows = term.screen_lines() as i32;
    let top = Line(-offset);
    let bottom = Line(rows - 1 - offset);
    let start = Point::new((top - VIEW_MARGIN).max(term.topmost_line()), Column(0));
    let end = Point::new(
        (bottom + VIEW_MARGIN).min(term.bottommost_line()),
        term.last_column(),
    );
    RegexIter::new(start, end, Direction::Right, term, regex)
        .skip_while(|found| found.end().line < top)
        .take_while(|found| found.start().line <= bottom)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_core::test::Harness;

    fn starts(matches: &[Match]) -> Vec<(i32, usize)> {
        matches
            .iter()
            .map(|found| (found.start().line.0, found.start().column.0))
            .collect()
    }

    #[test]
    fn queries_match_literally() {
        assert_eq!(escape("a.b*(c)"), r"a\.b\*\(c\)");
        let mut h = Harness::new(20, 3);
        h.feed(b"a.b axb a.b");
        let mut regex = regex("a.b", false).unwrap();
        assert_eq!(
            starts(&all_matches(&h.term, &mut regex).0),
            [(0, 0), (0, 8)]
        );
    }

    #[test]
    fn find_ignores_case_unless_asked() {
        let mut h = Harness::new(20, 3);
        h.feed(b"Error error ERROR");
        let mut any = regex("ERROR", false).unwrap();
        assert_eq!(all_matches(&h.term, &mut any).0.len(), 3);
        let mut exact = regex("error", true).unwrap();
        assert_eq!(starts(&all_matches(&h.term, &mut exact).0), [(0, 6)]);
        assert!(regex("", false).is_none());
    }

    #[test]
    fn find_searches_the_scrollback_and_across_wrapped_lines() {
        let mut h = Harness::new(5, 2);
        h.feed(b"needle\r\n1\r\n2\r\n3\r\n");
        let mut regex = regex("needle", false).unwrap();
        let (matches, capped) = all_matches(&h.term, &mut regex);
        assert!(!capped);
        // "needle" wraps after five columns and has scrolled into history.
        assert_eq!(starts(&matches), [(-4, 0)]);
        assert!(visible_matches(&h.term, &mut regex).is_empty());
    }

    #[test]
    fn counts_are_capped() {
        let mut h = Harness::new(100, 200);
        for _ in 0..120 {
            h.feed(&[b'x'; 99]);
            h.feed(b"\r\n");
        }
        let mut regex = regex("x", false).unwrap();
        let (matches, capped) = all_matches(&h.term, &mut regex);
        assert_eq!(matches.len(), MAX_MATCHES);
        assert!(capped);
    }
}
