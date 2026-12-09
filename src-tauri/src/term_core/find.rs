//! Find in the scrollback (TERM-10): literal text, case-insensitive unless asked otherwise.
//!
//! The matches are counted a chunk of lines at a time, from the bottom up ([`Count`]), so Find
//! never holds the terminal for long while output and typing wait (PERF-05), and the match
//! nearest the view comes first (PERF-09).

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::Term;
use serde::Serialize;

/// Matches counted at most, the nearest the bottom; beyond this the count shows as "10,000+".
pub const MAX_MATCHES: usize = 10_000;
/// Lines searched at a time: a few milliseconds' work even 200 columns wide.
pub const CHUNK_LINES: i32 = 2_000;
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
    /// Still counting: there may be more.
    pub counting: bool,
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

/// A count of the matches in the scrollback and screen, a chunk of lines at a time from the
/// bottom up. Chunks end where a line doesn't wrap into the next, and a match never crosses such
/// a line end, so each match is in one chunk. Output that arrives meanwhile moves the lines, and
/// the count may miss or repeat a few; the caller counts again once output stops.
pub struct Count {
    /// The bottom line of the next chunk, until the top is reached.
    next: Option<Line>,
    chunk: i32,
    /// Each chunk's matches, top to bottom, the bottom chunk first.
    chunks: Vec<Vec<Match>>,
    found: usize,
    capped: bool,
}

impl Count {
    pub fn new<T>(term: &Term<T>) -> Self {
        Self {
            next: Some(term.bottommost_line()),
            chunk: CHUNK_LINES,
            chunks: Vec::new(),
            found: 0,
            capped: false,
        }
    }

    /// The same, `lines` at a time.
    #[cfg(test)]
    pub fn chunked(mut self, lines: i32) -> Self {
        self.chunk = lines;
        self
    }

    pub fn done(&self) -> bool {
        self.capped || self.next.is_none()
    }

    /// Matches found so far, and whether there are more than [`MAX_MATCHES`].
    pub fn found(&self) -> (usize, bool) {
        (self.found, self.capped)
    }

    /// Searches the next chunk up: its matches, top to bottom.
    pub fn step<T>(&mut self, term: &Term<T>, regex: &mut RegexSearch) -> &[Match] {
        let topmost = term.topmost_line();
        let Some(next) = self.next.filter(|_| !self.capped) else {
            return &[];
        };
        let bottom = next.min(term.bottommost_line());
        if bottom < topmost {
            self.next = None;
            return &[];
        }
        // Up to the start of the line that the chunk's top line continues, if it wraps.
        let mut top = (bottom - (self.chunk - 1)).max(topmost);
        while top > topmost && wraps(term, top - 1) {
            top -= 1;
        }
        let start = Point::new(top, Column(0));
        let end = Point::new(bottom, term.last_column());
        let mut matches: Vec<Match> =
            RegexIter::new(start, end, Direction::Right, term, regex).collect();
        let room = MAX_MATCHES - self.found;
        if matches.len() > room {
            // The nearest the bottom are kept.
            matches.drain(..matches.len() - room);
            self.capped = true;
        }
        self.found += matches.len();
        self.next = (top > topmost).then(|| top - 1);
        self.chunks.push(matches);
        self.chunks.last().map_or(&[], Vec::as_slice)
    }

    /// Every match counted, top to bottom, and whether there were more.
    pub fn finish(self) -> (Vec<Match>, bool) {
        let matches = self.chunks.into_iter().rev().flatten().collect();
        (matches, self.capped)
    }
}

/// Whether line `line` wraps into the next.
fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    term.grid()[line][term.last_column()]
        .flags
        .contains(Flags::WRAPLINE)
}

/// Every match in the scrollback and screen, top to bottom, and whether there were more than
/// [`MAX_MATCHES`]: those nearest the bottom are kept. All at once.
#[cfg(test)]
pub fn all_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> (Vec<Match>, bool) {
    let mut count = Count::new(term);
    while !count.done() {
        count.step(term, regex);
    }
    count.finish()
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
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;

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
    fn counts_are_capped_keeping_the_matches_nearest_the_bottom() {
        let mut h = Harness::new(100, 200);
        for _ in 0..120 {
            h.feed(&[b'x'; 99]);
            h.feed(b"\r\n");
        }
        let mut regex = regex("x", false).unwrap();
        let (matches, capped) = all_matches(&h.term, &mut regex);
        assert_eq!(matches.len(), MAX_MATCHES);
        assert!(capped);
        // 11,880 matches: the top 1,880 are dropped, 18 lines and 98 more.
        assert_eq!(starts(&matches[..1]), [(18, 98)]);
        assert_eq!(starts(&matches[MAX_MATCHES - 1..]), [(119, 98)]);
    }

    #[test]
    fn a_count_in_chunks_finds_what_one_search_does() {
        // "needle" wraps from one row to the next, at every place a chunk could end.
        let mut h = Harness::new(5, 3);
        for n in 0..5 {
            h.feed(format!("{}needle\r\nx\r\n", " ".repeat(n)).as_bytes());
        }
        let mut regex = regex("needle", false).unwrap();
        let (all, _) = all_matches(&h.term, &mut regex);
        assert_eq!(all.len(), 5);
        for lines in 1..4 {
            let mut count = Count::new(&h.term).chunked(lines);
            let mut steps = 0;
            while !count.done() {
                count.step(&h.term, &mut regex);
                steps += 1;
            }
            assert!(steps > 1);
            assert_eq!(count.found(), (5, false));
            assert_eq!(
                starts(&count.finish().0),
                starts(&all),
                "{lines} lines at a time"
            );
        }
    }

    #[test]
    fn a_count_comes_to_the_nearest_matches_first() {
        let mut h = Harness::new(20, 3);
        h.feed(b"old needle\r\n");
        for _ in 0..10 {
            h.feed(b"x\r\n");
        }
        h.feed(b"new needle");
        let mut regex = regex("needle", false).unwrap();
        let mut count = Count::new(&h.term).chunked(2);
        assert_eq!(starts(count.step(&h.term, &mut regex)), [(2, 4)]);
        while !count.done() {
            count.step(&h.term, &mut regex);
        }
        assert_eq!(starts(&count.finish().0), [(-9, 4), (2, 4)]);
    }

    /// 100,000 lines of scrollback below a screen of 50 rows, `cols` wide, each numbered and full
    /// of text, with "needle" once, half way up.
    fn long_scrollback(cols: usize) -> Harness<VoidListener> {
        let config = Config {
            scrolling_history: 100_000,
            ..Config::default()
        };
        let rows = 50;
        let mut h = Harness::with_config(cols, rows, config, VoidListener);
        let filler = "the quick brown fox jumps over the lazy dog ".repeat(cols / 44 + 1);
        let mut bytes = Vec::new();
        for n in 0..100_000 + rows {
            let text = match n {
                50_000 => format!("{n:06} needle {filler}"),
                _ => format!("{n:06} {filler}"),
            };
            bytes.extend_from_slice(&text.as_bytes()[..cols - 1]);
            bytes.extend_from_slice(b"\r\n");
        }
        h.feed(&bytes);
        assert_eq!(h.term.grid().history_size(), 100_000);
        h
    }

    /// PERF-09: Find in 100,000 lines of scrollback shows its first results within 300 ms after
    /// typing stops, 100 ms of which the find bar waits for more typing: the count comes to the
    /// match half way up in time, a chunk at a time. PERF-05: no chunk holds the terminal for
    /// long while output and typing wait.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_find_in_a_hundred_thousand_lines() {
        use crate::perf::bench::{report, report_once, Stats};
        use std::time::{Duration, Instant};

        let mut misses = Vec::new();
        for cols in [80, 200] {
            let h = long_scrollback(cols);
            for (query, what) in [("zqzq", "absent"), ("needle", "rare"), ("fox", "common")] {
                let mut regex = regex(query, false).unwrap();
                let mut chunks = Vec::new();
                let mut first = None;
                let started = Instant::now();
                let mut count = Count::new(&h.term);
                while !count.done() {
                    let chunk = Instant::now();
                    let found = !count.step(&h.term, &mut regex).is_empty();
                    chunks.push(chunk.elapsed());
                    if found && first.is_none() {
                        first = Some(started.elapsed());
                    }
                }
                let total = started.elapsed();
                let name = format!("find {what} {query:?} in 100,000 lines of {cols} columns");
                let stats = Stats::of(chunks);
                report(&format!("{name}, each chunk"), &stats);
                report_once(&format!("{name}, the whole count"), total);
                if let Some(first) = first {
                    report_once(&format!("{name}, the first match"), first);
                }
                if stats.max >= Duration::from_millis(10)
                    || first.unwrap_or_default() >= Duration::from_millis(100)
                {
                    misses.push(name);
                }
            }
        }
        assert!(misses.is_empty(), "too slow: {misses:?}");
    }
}
