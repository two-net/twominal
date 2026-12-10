//! Keeps alacritty_terminal's grid in states its own code can take (REL-01).
//!
//! alacritty_terminal 0.26 can make a grid it then mishandles:
//!
//! - Deleting characters (`CSI P`) moves cells without keeping wide characters whole, and
//!   narrowing the grid can move a spacer that lost its character to the start of a line. A wide
//!   character's spacer in column 0 has no character before it, and the code that steps from a
//!   spacer back to its character (drawing the cursor, copying, expanding a selection, searching
//!   backwards) steps out of the grid.
//! - Copying a line that ends in the spacer saying a wide character wrapped to the next line
//!   reads the line above it, which the topmost line doesn't have.
//! - A cell takes any number of combining marks, which every frame would copy.
//! - Scrolling a region that starts below the top line (`CSI M`, say) moves a view scrolled
//!   into the scrollback up as if the lines it scrolled away went into the scrollback, which
//!   they don't: the view can end up above the top of the scrollback.
//!
//! So whatever holds the terminal repairs it first: the screen on every lock, which is cheap,
//! and the whole grid before reading the scrollback and after a resize.

use std::ops::RangeInclusive;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::Term;

/// The most combining marks one cell keeps, more than any script stacks.
pub const MAX_MARKS: usize = 16;

/// Repairs the lines on screen: a look at one or two cells of each.
pub fn screen<T>(term: &mut Term<T>) {
    let grid = term.grid_mut();
    if grid.display_offset() > grid.history_size() {
        // Scrolling by nothing puts the view back within the scrollback.
        grid.scroll_display(Scroll::Delta(0));
    }
    let bottom = Line(term.screen_lines() as i32 - 1);
    lines(term, Line(0)..=bottom);
}

/// Repairs every line, the scrollback's included.
pub fn all<T>(term: &mut Term<T>) {
    let top = Line(-(term.grid().history_size() as i32));
    let bottom = Line(term.screen_lines() as i32 - 1);
    lines(term, top..=bottom);
}

fn lines<T>(term: &mut Term<T>, lines: RangeInclusive<Line>) {
    let top = Line(-(term.grid().history_size() as i32));
    let last = Column(term.columns() - 1);
    let grid = term.grid_mut();
    for line in lines.start().0..=lines.end().0 {
        let row = &mut grid[Line(line)];
        let first = &mut row[Column(0)];
        if first.flags.contains(Flags::WIDE_CHAR_SPACER) {
            first.flags.remove(Flags::WIDE_CHAR_SPACER);
            first.c = ' ';
        }
        if Line(line) == top {
            row[last].flags.remove(Flags::LEADING_WIDE_CHAR_SPACER);
        }
    }
}

/// Keeps at most [`MAX_MARKS`] combining marks in each cell on screen, with its underline colour
/// and hyperlink. Marks land only on the cursor's line, so once a line scrolls into the
/// scrollback, its marks stay as they are.
pub fn trim_marks<T>(term: &mut Term<T>) {
    let columns = term.columns();
    let rows = term.screen_lines() as i32;
    let grid = term.grid_mut();
    for line in 0..rows {
        let row = &mut grid[Line(line)];
        for column in 0..columns {
            let cell = &mut row[Column(column)];
            let Some(marks) = cell.zerowidth().filter(|marks| marks.len() > MAX_MARKS) else {
                continue;
            };
            let kept = marks[..MAX_MARKS].to_vec();
            let (underline, link) = (cell.underline_color(), cell.hyperlink());
            cell.extra = None;
            cell.set_underline_color(underline);
            cell.set_hyperlink(link);
            for mark in kept {
                cell.push_zerowidth(mark);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy_mode::{CopyCommand, CopyMode};
    use crate::term_core::test::Harness;
    use crate::term_core::{links, select, Size};
    use alacritty_terminal::grid::Scroll;
    use alacritty_terminal::index::{Direction, Point};
    use alacritty_terminal::term::cell::Cell;

    /// `ESC[H 中 ESC[H ESC[P`: the wide character's spacer is left in column 0.
    const ORPHAN: &[u8] = "\x1b[H中\x1b[H\x1b[P".as_bytes();

    fn first_cell(harness: &Harness<alacritty_terminal::event::VoidListener>, line: i32) -> &Cell {
        &harness.term.grid()[Line(line)][Column(0)]
    }

    #[test]
    fn deleting_half_a_wide_character_leaves_what_alacritty_cannot_take() {
        // What this module is for: alacritty leaves the spacer.
        let mut harness = Harness::new(10, 3);
        harness.feed(ORPHAN);
        assert!(first_cell(&harness, 0)
            .flags
            .contains(Flags::WIDE_CHAR_SPACER));
        screen(&mut harness.term);
        let first = first_cell(&harness, 0);
        assert!(!first.flags.contains(Flags::WIDE_CHAR_SPACER));
        assert_eq!(first.c, ' ');
    }

    /// Without the repair, alacritty steps out of the grid. Should this fail, alacritty takes
    /// the spacer now, and the repair may go.
    #[test]
    #[should_panic]
    fn alacritty_alone_steps_out_of_the_grid_from_the_spacer() {
        let mut harness = Harness::new(10, 3);
        harness.feed(ORPHAN);
        let point = harness
            .term
            .expand_wide(Point::new(Line(0), Column(0)), Direction::Left);
        // In a release build the column wraps around instead, and indexing with it panics.
        let _ = &harness.term.grid()[point];
    }

    #[test]
    fn a_repaired_screen_draws_copies_and_finds_links() {
        let mut harness = Harness::new(10, 3);
        harness.feed(ORPHAN).feed(b"\x1b[1;3Habc\x1b[H");
        screen(&mut harness.term);
        // Each of these stepped out of the grid from the spacer.
        let drawn = harness.frame();
        assert_eq!(
            drawn.cursor.map(|cursor| (cursor.0, cursor.1)),
            Some((0, 0))
        );
        let term = &mut harness.term;
        let start = term.expand_wide(Point::new(Line(0), Column(0)), Direction::Left);
        assert_eq!(start, Point::new(Line(0), Column(0)));
        select::start(term, select::SelectionKind::Chars, 0, 0, false);
        select::extend(term, 0, 5, true);
        assert!(select::text(term).is_some());
        let point = select::grid_point(term, 0, 0);
        assert!(links::token_at(term, point).is_none());
    }

    #[test]
    fn spacers_pushed_into_the_scrollback_are_repaired_with_it() {
        let mut harness = Harness::new(10, 3);
        harness.feed(ORPHAN).feed(b"\r\n\n\n\n\nend");
        assert!(harness.term.grid().history_size() > 0);
        let top = -(harness.term.grid().history_size() as i32);
        assert!(first_cell(&harness, top)
            .flags
            .contains(Flags::WIDE_CHAR_SPACER));
        screen(&mut harness.term);
        assert!(
            first_cell(&harness, top)
                .flags
                .contains(Flags::WIDE_CHAR_SPACER),
            "the screen alone leaves the scrollback"
        );
        all(&mut harness.term);
        assert!(!first_cell(&harness, top)
            .flags
            .contains(Flags::WIDE_CHAR_SPACER));

        // Copy mode searches backwards over it, and copies all of it.
        let mut copy = CopyMode::enter(&mut harness.term, 1, 100);
        for pattern in ["中", "end", "x"] {
            copy.apply(
                &mut harness.term,
                CopyCommand::Search {
                    pattern: pattern.into(),
                    backward: true,
                    count: 3,
                },
            );
        }
        select::select_all(&mut harness.term);
        assert!(select::text(&harness.term).is_some());
        harness.term.scroll_display(Scroll::Top);
        harness.frame();
    }

    #[test]
    fn narrowing_the_grid_with_wide_characters_on_it_stays_valid() {
        let mut harness = Harness::new(8, 4);
        harness.feed("ab中cd中\r\n中中中中\r\nx中\x1b[2;1H\x1b[P\x1b[3;2H\x1b[P".as_bytes());
        for cols in [7, 5, 3, 2, 3, 2, 9, 2, 40] {
            all(&mut harness.term);
            harness.term.resize(Size { cols, rows: 4 });
            all(&mut harness.term);
            for line in -(harness.term.grid().history_size() as i32)..4 {
                assert!(!first_cell(&harness, line)
                    .flags
                    .contains(Flags::WIDE_CHAR_SPACER));
            }
            harness.frame();
            select::select_all(&mut harness.term);
            select::text(&harness.term);
        }
    }

    #[test]
    fn the_topmost_line_never_says_a_wide_character_wrapped_from_it() {
        let mut harness = Harness::new(5, 2);
        // `中` doesn't fit after four cells: it wraps, leaving the spacer that says so.
        harness.feed("abcd中".as_bytes());
        let last = &harness.term.grid()[Line(0)][Column(4)];
        assert!(last.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER));
        all(&mut harness.term);
        let last = &harness.term.grid()[Line(0)][Column(4)];
        assert!(!last.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER));
        // Copying from it reads no line above it.
        select::select_all(&mut harness.term);
        assert!(select::text(&harness.term).is_some_and(|text| text.contains('中')));
    }

    #[test]
    fn a_view_scrolled_back_stays_within_the_scrollback_as_regions_scroll() {
        let mut harness = Harness::new(10, 4);
        harness.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        harness.term.scroll_display(Scroll::Top);
        let history = harness.term.grid().history_size();
        assert_eq!(harness.term.grid().display_offset(), history);
        // Lines deleted below the top: nothing goes into the scrollback, yet the view moves up.
        harness.feed(b"\x1b[2;1H\x1b[M\x1b[M");
        assert!(harness.term.grid().display_offset() > history);
        screen(&mut harness.term);
        assert_eq!(harness.term.grid().display_offset(), history);
        harness.frame();
    }

    #[test]
    fn combining_marks_are_kept_to_a_few_per_cell() {
        let mut harness = Harness::new(10, 3);
        let mut bytes = b"\x1b]8;;https://example.com\x1b\\\x1b[4:3m\x1b[58:5:1ma".to_vec();
        for _ in 0..10_000 {
            bytes.extend_from_slice("\u{301}".as_bytes());
        }
        harness.feed(&bytes);
        trim_marks(&mut harness.term);
        let cell = &harness.term.grid()[Line(0)][Column(0)];
        assert_eq!(cell.zerowidth().map(<[char]>::len), Some(MAX_MARKS));
        assert!(cell.hyperlink().is_some(), "the link is kept");
        assert!(
            cell.underline_color().is_some(),
            "the underline colour is kept"
        );
        // Marks again on a trimmed cell stop at the same number.
        harness.feed("\u{301}\u{302}".as_bytes());
        trim_marks(&mut harness.term);
        let cell = &harness.term.grid()[Line(0)][Column(0)];
        assert_eq!(cell.zerowidth().map(<[char]>::len), Some(MAX_MARKS));
    }
}
