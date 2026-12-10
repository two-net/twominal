//! Mouse selection (TERM-09): characters, words, lines and rectangles.
//!
//! The selection lives in the terminal, in grid coordinates, so it follows its text as output
//! scrolls it and survives scrolling back. Callers address cells in the viewport.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::viewport_to_point;
use alacritty_terminal::Term;
use serde::{Deserialize, Serialize};

/// What a drag selects, decided by the click count and modifiers. Copy mode's `v`, `V` and ⌃V
/// select characters, lines and blocks the same way (VIM-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SelectionKind {
    /// Drag: from character to character.
    Chars,
    /// Double-click: whole words.
    Word,
    /// Triple-click: whole lines, including their soft-wrapped continuations.
    Line,
    /// ⌥-drag: a rectangle.
    Block,
}

/// The grid point of viewport cell `(row, col)`, clamped to the viewport.
pub fn grid_point<T>(term: &Term<T>, row: usize, col: usize) -> Point {
    let row = row.min(term.screen_lines().saturating_sub(1));
    let col = col.min(term.last_column().0);
    viewport_to_point(term.grid().display_offset(), Point::new(row, Column(col)))
}

/// `right` says whether the pointer is in the right half of the cell, so a drag selects a cell
/// only once the pointer has crossed its middle.
fn side(right: bool) -> Side {
    if right {
        Side::Right
    } else {
        Side::Left
    }
}

/// Starts a new selection at a viewport cell.
pub fn start<T>(term: &mut Term<T>, kind: SelectionKind, row: usize, col: usize, right: bool) {
    let point = grid_point(term, row, col);
    term.selection = Some(Selection::new(selection_type(kind), point, side(right)));
}

/// Moves the end of the selection to a viewport cell, or starts a character selection there if
/// there is none.
pub fn extend<T>(term: &mut Term<T>, row: usize, col: usize, right: bool) {
    let point = grid_point(term, row, col);
    match &mut term.selection {
        Some(selection) => selection.update(point, side(right)),
        None => term.selection = Some(Selection::new(SelectionType::Simple, point, side(right))),
    }
}

pub fn clear<T>(term: &mut Term<T>) {
    term.selection = None;
}

/// Selects every line, scrollback included.
pub fn select_all<T>(term: &mut Term<T>) {
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    let mut selection = Selection::new(SelectionType::Lines, start, Side::Left);
    selection.update(end, Side::Right);
    term.selection = Some(selection);
}

/// The selected text, one line per row: soft-wrapped lines are joined and trailing blanks
/// dropped. Blank lines after the last text are left out.
pub fn text<T>(term: &Term<T>) -> Option<String> {
    // A block that starts on the right half of the last column starts past it, where
    // alacritty_terminal 0.26 reads the line out of the grid (REL-01). It holds nothing.
    let range = term.selection.as_ref()?.to_range(term)?;
    if range.is_block && range.start.column > term.last_column() {
        return None;
    }
    let text = term.selection_to_string()?;
    let text = text.trim_end_matches('\n');
    (!text.is_empty()).then(|| text.to_owned())
}

/// The text `selection` would copy, as [`text`] reads it, leaving the terminal's own selection
/// as it was.
pub fn text_of<T>(term: &mut Term<T>, selection: Selection) -> Option<String> {
    let kept = term.selection.replace(selection);
    let text = text(term);
    term.selection = kept;
    text
}

/// The alacritty selection type for a kind.
pub fn selection_type(kind: SelectionKind) -> SelectionType {
    match kind {
        SelectionKind::Chars => SelectionType::Simple,
        SelectionKind::Word => SelectionType::Semantic,
        SelectionKind::Line => SelectionType::Lines,
        SelectionKind::Block => SelectionType::Block,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_core::test::Harness;

    fn harness(bytes: &[u8]) -> Harness<alacritty_terminal::event::VoidListener> {
        let mut harness = Harness::new(10, 4);
        harness.feed(bytes);
        harness
    }

    #[test]
    fn a_block_from_the_right_of_the_last_column_copies_nothing() {
        let mut h = harness(b"abcdefghij\r\nklmnopqrst\r\nuvwxyz");
        start(&mut h.term, SelectionKind::Block, 0, 9, true);
        extend(&mut h.term, 2, 9, true);
        assert_eq!(text(&h.term), None);
        h.frame();
        // From its left half, the column is copied.
        start(&mut h.term, SelectionKind::Block, 0, 9, false);
        extend(&mut h.term, 1, 9, true);
        assert_eq!(text(&h.term).as_deref(), Some("j\nt"));
    }

    #[test]
    fn a_drag_selects_from_character_to_character() {
        let mut h = harness(b"hello world\r\nsecond");
        start(&mut h.term, SelectionKind::Chars, 0, 2, false);
        extend(&mut h.term, 2, 2, true);
        // "hello worl" wraps after ten columns, so its rest "d" continues the same line.
        assert_eq!(text(&h.term).as_deref(), Some("llo world\nsec"));
    }

    #[test]
    fn a_click_without_a_drag_selects_nothing() {
        let mut h = harness(b"hello");
        start(&mut h.term, SelectionKind::Chars, 0, 1, false);
        extend(&mut h.term, 0, 1, false);
        assert_eq!(text(&h.term), None);
    }

    #[test]
    fn a_double_click_selects_a_word() {
        let mut h = harness(b"git status");
        start(&mut h.term, SelectionKind::Word, 0, 6, false);
        assert_eq!(text(&h.term).as_deref(), Some("status"));
    }

    #[test]
    fn a_triple_click_selects_the_whole_wrapped_line() {
        let mut h = harness(b"first line goes on\r\nnext");
        start(&mut h.term, SelectionKind::Line, 1, 0, false);
        assert_eq!(text(&h.term).as_deref(), Some("first line goes on"));
    }

    #[test]
    fn an_option_drag_selects_a_rectangle() {
        let mut h = harness(b"abcd\r\nefgh\r\nijkl");
        start(&mut h.term, SelectionKind::Block, 0, 1, false);
        extend(&mut h.term, 2, 2, true);
        assert_eq!(text(&h.term).as_deref(), Some("bc\nfg\njk"));
    }

    #[test]
    fn select_all_includes_scrollback() {
        let mut h = harness(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        select_all(&mut h.term);
        assert_eq!(text(&h.term).as_deref(), Some("1\n2\n3\n4\n5\n6"));
    }

    #[test]
    fn the_selection_follows_its_text_as_output_scrolls() {
        let mut h = harness(b"keep\r\n");
        start(&mut h.term, SelectionKind::Line, 0, 0, false);
        h.feed(b"a\r\nb\r\nc\r\nd\r\n");
        assert_eq!(text(&h.term).as_deref(), Some("keep"));
        let frame = h.frame();
        assert_eq!(frame.selection, None, "scrolled out of view");
    }

    #[test]
    fn the_frame_shows_the_selection_in_view() {
        let mut h = harness(b"abcd\r\nefgh");
        start(&mut h.term, SelectionKind::Chars, 0, 1, false);
        extend(&mut h.term, 1, 1, true);
        assert_eq!(
            h.frame().selection,
            Some(crate::term_core::Span(0, 1, 1, 1, false))
        );
    }
}
