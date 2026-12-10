//! Copy mode (VIM-10 – VIM-14): a keyboard cursor that moves through the scrollback with Vim's
//! keys, searches it, selects and copies.
//!
//! The page reads the keys and sends what they mean as [`CopyCommand`]s, in order. The cursor,
//! the selection and the view live here, next to the grid, so they keep to the text they show
//! while output goes on arriving: the view stops following output (VIM-10).
//!
//! Lines here are as the user reads them (see `term_core::navigate`): a soft-wrapped line is one
//! line, while `j`, `k`, `H`, `M` and `L` go by rows.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::Selection;
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::Term;
use serde::{Deserialize, Serialize};

use crate::term_core::links::{self, Found};
use crate::term_core::select::{self, SelectionKind};
use crate::term_core::{find, navigate, Span};

/// Lines history may grow by in copy mode beyond its usual limit, at least: while nothing
/// leaves history, the lines output pushes into it can be counted exactly.
const EXTRA_HISTORY: usize = 10_000;

/// What the page asks of copy mode.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CopyCommand {
    /// ⌘⇧C. Frames echo `seq` while this copy mode lasts.
    Enter { seq: u32 },
    /// Esc, `q` or ⌃C.
    Leave,
    Move {
        motion: Motion,
        #[serde(default)]
        count: u32,
    },
    /// ⌃U, ⌃D, ⌃B and ⌃F.
    Scroll {
        page: Page,
        #[serde(default)]
        count: u32,
    },
    /// `v`, `V` and ⌃V: start a selection, switch its kind, or stop it.
    Visual { kind: SelectionKind },
    /// `y`: copies the selection, or with a motion the text it moves over, then leaves.
    Yank {
        motion: Option<Motion>,
        #[serde(default)]
        count: u32,
    },
    /// `/` or `?` then ↩. An empty pattern searches again for the last one.
    Search {
        pattern: String,
        backward: bool,
        #[serde(default)]
        count: u32,
    },
    /// `gx` shows the link under the cursor, and a second `gx` opens it; so does ↩ (`confirm`),
    /// which otherwise moves down a line.
    Open { confirm: bool },
}

/// Where a key moves the cursor.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Motion {
    /// `h`
    Left,
    /// `l`
    Right,
    /// `k`
    Up,
    /// `j`
    Down,
    /// `w`, `W`
    Word { big: bool },
    /// `b`, `B`
    Back { big: bool },
    /// `e`, `E`
    End { big: bool },
    /// `0`
    LineStart,
    /// `^`
    FirstNonBlank,
    /// `$`
    LineEnd,
    /// `f`, `F`, `t` and `T` with the character typed after them.
    Find {
        target: String,
        back: bool,
        till: bool,
    },
    /// `;`, or `,` (`reverse`).
    RepeatFind { reverse: bool },
    /// `%`
    Bracket,
    /// `gg`
    Top,
    /// `G`
    Bottom,
    /// `H`
    ScreenTop,
    /// `M`
    ScreenMiddle,
    /// `L`
    ScreenBottom,
    /// `[[`
    PromptBack,
    /// `]]`
    PromptForward,
    /// `n`, or `N` (`reverse`).
    SearchNext { reverse: bool },
    /// The line itself, for `yy` and `Y`.
    Line,
    /// A click on a viewport cell.
    Cell { row: usize, col: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Page {
    HalfUp,
    HalfDown,
    Up,
    Down,
}

/// What the session does after a command.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// Copy this to the clipboard, if anything, and leave.
    Yank(Option<String>),
    /// `gx` found this under the cursor: the session decides what it opens, then shows it with
    /// [`CopyMode::show_link`].
    Found {
        found: Found,
        explicit: bool,
    },
    /// Open the link shown before.
    Open(String),
}

/// How copy mode fared as output arrived.
#[derive(Debug, PartialEq, Eq)]
pub enum Follow {
    /// Still on its text; output pushed this many lines into history.
    Stay(usize),
    /// The screen switched to or from the alternate screen: what copy mode showed is gone.
    Leave,
}

/// How much of the text a motion covers when yanked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// Up to the target, without it.
    Exclusive,
    /// Up to the target and with it.
    Inclusive,
    /// Every line from the cursor's to the target's.
    Linewise,
}

/// A motion's result.
struct Target {
    to: Point,
    reach: Reach,
    /// The column `j` and `k` aim for from now on, or `None` to keep it.
    want: Option<usize>,
}

impl Target {
    fn at(to: Point, reach: Reach) -> Self {
        Self {
            to,
            reach,
            want: Some(to.column.0),
        }
    }

    /// A move to another row that keeps the column `j` and `k` aim for.
    fn vertical(to: Point) -> Self {
        Self {
            to,
            reach: Reach::Linewise,
            want: None,
        }
    }
}

/// A link `gx` found, shown until the cursor moves or a second `gx` opens it.
struct ShownLink {
    target: String,
    at: Point,
    start: Point,
    end: Point,
}

/// Copy mode as the renderer shows it (VIM-10 – VIM-14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyStatus {
    /// The number the page gave when it asked for copy mode, so it can tell this copy mode from
    /// one it already left.
    pub seq: u32,
    /// The keyboard cursor in the viewport: `[row, col]`.
    pub cursor: [usize; 2],
    /// The selection being made, if any.
    pub visual: Option<SelectionKind>,
    /// A note for the user, such as a search that found nothing.
    pub message: Option<String>,
    /// The link `gx` found, shown before a second `gx` opens it (SEC-06), and its cells in view.
    pub target: Option<String>,
    pub link: Option<Span>,
}

pub struct CopyMode {
    seq: u32,
    cursor: Point,
    /// The column `j` and `k` aim for; `usize::MAX` keeps to line ends after `$`.
    want: usize,
    /// The selection's kind and where it started.
    visual: Option<(SelectionKind, Point)>,
    /// The last `f`, `F`, `t` or `T`, for `;` and `,`: its character, whether it went back and
    /// whether it stopped next to the character.
    last_find: Option<(String, bool, bool)>,
    /// The last search, its pattern and whether it went backward, for `n` and `N`.
    search: Option<(RegexSearch, String, bool)>,
    link: Option<ShownLink>,
    message: Option<String>,
    /// Copy mode started on the alternate screen.
    alt: bool,
    /// History's size and the view's offset when last seen, to count the lines output pushed
    /// into history since.
    seen: (usize, usize),
    /// History's usual limit, restored when copy mode ends.
    scrollback: usize,
}

impl CopyMode {
    /// Starts copy mode with the cursor where the terminal's cursor is, or at the bottom left of
    /// the view when that is scrolled away from it.
    pub fn enter<T: EventListener>(term: &mut Term<T>, seq: u32, scrollback: usize) -> Self {
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        if !alt {
            term.grid_mut()
                .update_history(scrollback + scrollback.max(EXTRA_HISTORY));
        }
        term.selection = None;
        let (top, bottom) = view(term);
        let cursor = term.grid().cursor.point;
        let cursor = if (top..=bottom).contains(&cursor.line) {
            navigate::char_start(term, cursor)
        } else {
            Point::new(bottom, Column(0))
        };
        let mut copy = Self {
            seq,
            cursor,
            want: cursor.column.0,
            visual: None,
            last_find: None,
            search: None,
            link: None,
            message: None,
            alt,
            seen: (0, 0),
            scrollback,
        };
        copy.rebase(term);
        copy
    }

    /// Ends copy mode. Returns true when history's usual limit is still to be restored, once the
    /// screen it was raised on is back: the alternate screen is showing.
    #[must_use]
    pub fn leave<T>(self, term: &mut Term<T>) -> bool {
        term.selection = None;
        if self.alt {
            return false;
        }
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return true;
        }
        term.grid_mut().update_history(self.scrollback);
        false
    }

    /// Keeps the view, the cursor and the selection on the text they show, as output pushes it
    /// into history (VIM-10). Call before anything reads or moves them.
    pub fn follow<T: EventListener>(&mut self, term: &mut Term<T>) -> Follow {
        if term.mode().contains(TermMode::ALT_SCREEN) != self.alt {
            return Follow::Leave;
        }
        let history = term.grid().history_size();
        let offset = term.grid().display_offset();
        let (seen_history, seen_offset) = self.seen;
        let mut pushed = 0;
        // History cleared or the terminal reset: there is nothing to keep to.
        let gone = history < seen_history || (seen_offset > 0 && offset == 0);
        if !gone {
            // While the view is scrolled back, the grid itself keeps it still and counts.
            pushed = if seen_offset > 0 {
                offset.saturating_sub(seen_offset)
            } else {
                history - seen_history
            };
        }
        if pushed > 0 {
            let up = |point: &mut Point| point.line -= pushed as i32;
            up(&mut self.cursor);
            if let Some((_, anchor)) = &mut self.visual {
                up(anchor);
            }
            if let Some(link) = &mut self.link {
                up(&mut link.at);
                up(&mut link.start);
                up(&mut link.end);
            }
            if seen_offset == 0 {
                term.scroll_display(Scroll::Delta(pushed as i32));
            }
        }
        self.clamp(term);
        self.reselect(term);
        self.rebase(term);
        Follow::Stay(pushed)
    }

    /// After the user scrolled the view: the cursor stays on its text if that is still in view,
    /// else goes to the nearest row of it, as in Vim.
    pub fn scrolled<T>(&mut self, term: &mut Term<T>) {
        let (top, bottom) = view(term);
        if !(top..=bottom).contains(&self.cursor.line) {
            let line = self.cursor.line.clamp(top, bottom);
            self.cursor = self.on_row(term, line);
            self.reselect(term);
        }
        self.rebase(term);
    }

    /// The cursor's cell in the view, to put it back on after a resize.
    pub fn view_cell<T>(&self, term: &Term<T>) -> (usize, usize) {
        let [row, col] = self.view_point(term);
        (row, col)
    }

    /// After a resize, which reflows the text: the cursor goes back to the same cell of the view,
    /// and a selection being made is dropped.
    pub fn resized<T>(&mut self, term: &mut Term<T>, (row, col): (usize, usize)) {
        self.cursor = navigate::char_start(term, select::grid_point(term, row, col));
        self.want = self.cursor.column.0;
        self.visual = None;
        self.link = None;
        term.selection = None;
        self.rebase(term);
    }

    pub fn status<T>(&self, term: &Term<T>) -> CopyStatus {
        let link = self.link.as_ref();
        CopyStatus {
            seq: self.seq,
            cursor: self.view_point(term),
            visual: self.visual.map(|(kind, _)| kind),
            message: self.message.clone(),
            target: link.map(|link| link.target.clone()),
            link: link.and_then(|link| Span::in_view(term, link.start, link.end, false)),
        }
    }

    /// The last search's matches in view, and the one at the cursor.
    pub fn matches<T>(&mut self, term: &Term<T>) -> (Vec<Span>, Option<Span>) {
        let Some((regex, _, _)) = &mut self.search else {
            return (Vec::new(), None);
        };
        let found = find::visible_matches(term, regex);
        let span = |m: &Match| Span::in_view(term, *m.start(), *m.end(), false);
        let focused = found
            .iter()
            .find(|m| *m.start() == self.cursor)
            .and_then(span);
        (found.iter().filter_map(span).collect(), focused)
    }

    /// Shows the link `gx` found, with what it opens.
    pub fn show_link(&mut self, target: String, found: &Found) {
        self.link = Some(ShownLink {
            target,
            at: self.cursor,
            start: found.start,
            end: found.end,
        });
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
    }

    pub fn apply<T: EventListener>(&mut self, term: &mut Term<T>, command: CopyCommand) -> Outcome {
        self.message = None;
        if !matches!(command, CopyCommand::Open { .. }) {
            self.link = None;
        }
        let outcome = match command {
            CopyCommand::Enter { .. } => Outcome::Stay,
            CopyCommand::Leave => Outcome::Leave,
            CopyCommand::Move { motion, count } => {
                self.go(term, &motion, count);
                Outcome::Stay
            }
            CopyCommand::Scroll { page, count } => {
                self.page(term, page, count);
                Outcome::Stay
            }
            CopyCommand::Visual { kind } => {
                self.visual = match self.visual {
                    Some((current, _)) if current == kind => None,
                    Some((_, anchor)) => Some((kind, anchor)),
                    None => Some((kind, self.cursor)),
                };
                if self.visual.is_none() {
                    term.selection = None;
                }
                Outcome::Stay
            }
            CopyCommand::Yank { motion, count } => Outcome::Yank(self.yank(term, motion, count)),
            CopyCommand::Search {
                pattern,
                backward,
                count,
            } => {
                self.start_search(term, &pattern, backward, count);
                Outcome::Stay
            }
            CopyCommand::Open { confirm } => self.open(term, confirm),
        };
        self.reselect(term);
        term.scroll_to_point(self.cursor);
        self.rebase(term);
        outcome
    }

    fn go<T: EventListener>(&mut self, term: &mut Term<T>, motion: &Motion, count: u32) {
        if let Some(target) = self.target(term, motion, count, false) {
            self.cursor = target.to;
            if let Some(want) = target.want {
                self.want = want;
            }
        }
    }

    /// Where a motion goes from the cursor, `count` times, or `None` if it can't. With an
    /// operator (`op`), `l` may go just past the line's last character.
    fn target<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        motion: &Motion,
        count: u32,
        op: bool,
    ) -> Option<Target> {
        let n = count.max(1) as usize;
        let from = self.cursor;
        let block = matches!(self.visual, Some((SelectionKind::Block, _)));
        let repeat = |step: &dyn Fn(Point) -> Point| (0..n).fold(from, |at, _| step(at));
        Some(match motion {
            Motion::Left if block => {
                Target::at(self.cell_step(term, from, -(n as i32)), Reach::Exclusive)
            }
            Motion::Right if block => {
                Target::at(self.cell_step(term, from, n as i32), Reach::Exclusive)
            }
            Motion::Left => {
                Target::at(navigate::step(term, from, n, true, false), Reach::Exclusive)
            }
            Motion::Right => Target::at(navigate::step(term, from, n, false, op), Reach::Exclusive),
            Motion::Up | Motion::Down => {
                let lowest = navigate::content_bottom(term).max(from.line);
                let line = if *motion == Motion::Up {
                    (from.line - n as i32).max(term.topmost_line())
                } else {
                    (from.line + n as i32).min(lowest)
                };
                if line == from.line {
                    return None;
                }
                Target::vertical(self.on_row(term, line))
            }
            Motion::Word { big } => {
                let mut last = from;
                let mut to = from;
                for _ in 0..n {
                    last = to;
                    to = navigate::word(term, to, *big);
                }
                // `yw` on a line's last word stops at its end, not on the next line (Vim).
                let end = navigate::line_end(term, last);
                if op && to > end && last <= end {
                    Target::at(end, Reach::Inclusive)
                } else {
                    Target::at(to, Reach::Exclusive)
                }
            }
            Motion::Back { big } => Target::at(
                repeat(&|at| navigate::back(term, at, *big)),
                Reach::Exclusive,
            ),
            Motion::End { big } => Target::at(
                repeat(&|at| navigate::end(term, at, *big)),
                Reach::Inclusive,
            ),
            Motion::LineStart => Target::at(navigate::line_start(term, from), Reach::Exclusive),
            Motion::FirstNonBlank => {
                Target::at(navigate::first_non_blank(term, from), Reach::Exclusive)
            }
            Motion::LineEnd => {
                let mut line = from.line;
                for _ in 1..n {
                    let (_, last) = navigate::line_rows(term, line);
                    if last >= term.bottommost_line() {
                        return None;
                    }
                    line = last + 1;
                }
                let to = navigate::line_end(term, Point::new(line, Column(0)));
                Target {
                    to,
                    reach: Reach::Inclusive,
                    want: Some(usize::MAX),
                }
            }
            Motion::Find { target, back, till } => {
                self.last_find = Some((target.clone(), *back, *till));
                let to = navigate::find_char(term, from, target, *back, *till, n, false)?;
                Target::at(
                    to,
                    if *back {
                        Reach::Exclusive
                    } else {
                        Reach::Inclusive
                    },
                )
            }
            Motion::RepeatFind { reverse } => {
                let (target, back, till) = self.last_find.clone()?;
                let back = back != *reverse;
                let to = navigate::find_char(term, from, &target, back, till, n, true)?;
                Target::at(
                    to,
                    if back {
                        Reach::Exclusive
                    } else {
                        Reach::Inclusive
                    },
                )
            }
            // `{N}%` goes N percent of the way through the scrollback, as in Vim.
            Motion::Bracket if count > 0 => {
                let total = (term.bottommost_line().0 - term.topmost_line().0) as usize + 1;
                let lines = (n.min(100) * total).div_ceil(100).max(1) - 1;
                self.first_non_blank_of(term, term.topmost_line() + lines as i32)
            }
            Motion::Bracket => {
                Target::at(navigate::matching_bracket(term, from)?, Reach::Inclusive)
            }
            Motion::Top | Motion::Bottom => {
                let line = match (count, motion) {
                    (0, Motion::Top) => term.topmost_line(),
                    (0, _) => navigate::content_bottom(term),
                    _ => (term.topmost_line() + (n as i32 - 1)).min(term.bottommost_line()),
                };
                self.first_non_blank_of(term, line)
            }
            Motion::ScreenTop | Motion::ScreenMiddle | Motion::ScreenBottom => {
                let (top, bottom) = view(term);
                let bottom = bottom.min(navigate::content_bottom(term)).max(top);
                let line = match motion {
                    Motion::ScreenTop => (top + (n as i32 - 1)).min(bottom),
                    Motion::ScreenBottom => (bottom - (n as i32 - 1)).max(top),
                    _ => top + (bottom.0 - top.0) / 2,
                };
                self.first_non_blank_of(term, line)
            }
            Motion::PromptBack | Motion::PromptForward => {
                let back = *motion == Motion::PromptBack;
                let mut to = from;
                for _ in 0..n {
                    match navigate::prompt(term, to.line, back) {
                        Some(found) => to = found,
                        None if to == from => return None,
                        None => break,
                    }
                }
                Target {
                    to,
                    reach: Reach::Linewise,
                    want: Some(to.column.0),
                }
            }
            Motion::SearchNext { reverse } => {
                let backward = self.search.as_ref()?.2 != *reverse;
                Target::at(self.search_step(term, backward, n)?, Reach::Exclusive)
            }
            Motion::Line => {
                let mut line = from.line;
                for _ in 1..n {
                    let (_, last) = navigate::line_rows(term, line);
                    line = (last + 1i32).min(term.bottommost_line());
                }
                Target::vertical(Point::new(line, from.column))
            }
            Motion::Cell { row, col } => {
                let to = select::grid_point(term, *row, *col);
                let to = if block {
                    navigate::char_start(term, to)
                } else {
                    navigate::clamp_to_text(term, to)
                };
                Target::at(to, Reach::Exclusive)
            }
        })
    }

    fn first_non_blank_of<T>(&self, term: &Term<T>, line: Line) -> Target {
        let to = navigate::first_non_blank(term, Point::new(line, Column(0)));
        Target {
            to,
            reach: Reach::Linewise,
            want: Some(to.column.0),
        }
    }

    /// The cell `delta` columns along the cursor's row, for a block selection, which may reach
    /// past the text.
    fn cell_step<T>(&self, term: &Term<T>, from: Point, delta: i32) -> Point {
        let column = (from.column.0 as i32 + delta).clamp(0, term.last_column().0 as i32);
        let to = Point::new(from.line, Column(column as usize));
        if delta < 0 {
            navigate::char_start(term, to)
        } else {
            term.expand_wide(to, Direction::Right)
                .min(Point::new(from.line, term.last_column()))
                .max(from)
        }
    }

    /// The point on a row that `j` and `k` land on: the column they aim for, kept within the
    /// row's text except in a block selection.
    fn on_row<T>(&self, term: &Term<T>, line: Line) -> Point {
        let block = matches!(self.visual, Some((SelectionKind::Block, _)));
        let column = if block {
            self.want.min(term.last_column().0)
        } else {
            self.want
                .min(navigate::row_end(term, line).map_or(0, |column| column.0))
        };
        navigate::char_start(term, Point::new(line, Column(column)))
    }

    /// ⌃U and ⌃D scroll half a page, or `count` lines, and move the cursor as far; ⌃B and ⌃F
    /// scroll a page less two lines and keep the cursor in view.
    fn page<T: EventListener>(&mut self, term: &mut Term<T>, page: Page, count: u32) {
        let rows = term.screen_lines() as i32;
        let half = if count > 0 {
            count as i32
        } else {
            (rows / 2).max(1)
        };
        let full = count.max(1) as i32 * (rows - 2).max(1);
        match page {
            Page::HalfUp | Page::HalfDown => {
                let up = page == Page::HalfUp;
                term.scroll_display(Scroll::Delta(if up { half } else { -half }));
                let lowest = navigate::content_bottom(term).max(self.cursor.line);
                let line = if up {
                    (self.cursor.line - half).max(term.topmost_line())
                } else {
                    (self.cursor.line + half).min(lowest)
                };
                self.cursor = self.on_row(term, line);
            }
            Page::Up => term.scroll_display(Scroll::Delta(full)),
            Page::Down => term.scroll_display(Scroll::Delta(-full)),
        }
        let (top, bottom) = view(term);
        if !(top..=bottom).contains(&self.cursor.line) {
            self.cursor = self.on_row(term, self.cursor.line.clamp(top, bottom));
        }
    }

    /// The text to copy: the selection, or what a motion from the cursor moves over.
    fn yank<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        motion: Option<Motion>,
        count: u32,
    ) -> Option<String> {
        let Some(motion) = motion else {
            return self.visual.and(select::text(term));
        };
        let target = self.target(term, &motion, count, true)?;
        let (start, end) = if target.to < self.cursor {
            (target.to, self.cursor)
        } else {
            (self.cursor, target.to)
        };
        let (kind, end_side) = match target.reach {
            Reach::Linewise => (SelectionKind::Line, Side::Right),
            Reach::Inclusive => (SelectionKind::Chars, Side::Right),
            Reach::Exclusive => (SelectionKind::Chars, Side::Left),
        };
        let mut selection = Selection::new(select::selection_type(kind), start, Side::Left);
        selection.update(end, end_side);
        select::text_of(term, selection)
    }

    fn start_search<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        pattern: &str,
        backward: bool,
        count: u32,
    ) {
        if !pattern.is_empty() {
            match RegexSearch::new(pattern) {
                Ok(regex) => self.search = Some((regex, pattern.to_owned(), backward)),
                Err(_) => {
                    self.message = Some(format!("Invalid pattern: {pattern}"));
                    return;
                }
            }
        }
        let Some((_, _, direction)) = &mut self.search else {
            self.message = Some("No previous pattern".into());
            return;
        };
        *direction = backward;
        if let Some(to) = self.search_step(term, backward, count.max(1) as usize) {
            self.cursor = to;
            self.want = to.column.0;
        }
    }

    /// The start of the `count`th match after (or before) the cursor, wrapping around the
    /// scrollback, as `n` finds it. Says so when it wraps or finds nothing.
    fn search_step<T>(&mut self, term: &Term<T>, backward: bool, count: usize) -> Option<Point> {
        let (regex, pattern, _) = self.search.as_mut()?;
        let direction = if backward {
            Direction::Left
        } else {
            Direction::Right
        };
        let mut at = self.cursor;
        let mut wrapped = false;
        for _ in 0..count {
            let origin = if backward {
                at.sub(term, Boundary::None, 1)
            } else {
                at.add(term, Boundary::None, 1)
            };
            let Some(found) = term.search_next(regex, origin, direction, Side::Left, None) else {
                self.message = Some(format!("Pattern not found: {pattern}"));
                return None;
            };
            let start = *found.start();
            wrapped |= if backward { start >= at } else { start <= at };
            at = start;
        }
        if wrapped {
            self.message = Some(
                if backward {
                    "Search hit TOP, continuing at BOTTOM"
                } else {
                    "Search hit BOTTOM, continuing at TOP"
                }
                .into(),
            );
        }
        Some(at)
    }

    fn open<T: EventListener>(&mut self, term: &mut Term<T>, confirm: bool) -> Outcome {
        if let Some(link) = self.link.take() {
            if link.at == self.cursor {
                return Outcome::Open(link.target);
            }
        }
        if confirm {
            self.go(term, &Motion::Down, 1);
            return Outcome::Stay;
        }
        if let Some(found) = links::hyperlink_at(term, self.cursor) {
            return Outcome::Found {
                found,
                explicit: true,
            };
        }
        match links::token_at(term, self.cursor) {
            Some(found) => Outcome::Found {
                found,
                explicit: false,
            },
            None => {
                self.message = Some("No link under the cursor".into());
                Outcome::Stay
            }
        }
    }

    /// Makes the terminal's selection the one being made, from where it started to the cursor,
    /// both included.
    fn reselect<T>(&self, term: &mut Term<T>) {
        if let Some((kind, anchor)) = self.visual {
            let mut selection = Selection::new(select::selection_type(kind), anchor, Side::Left);
            selection.update(self.cursor, Side::Left);
            selection.include_all();
            term.selection = Some(selection);
        }
    }

    /// Keeps the cursor and the selection's start inside the grid.
    fn clamp<T>(&mut self, term: &Term<T>) {
        let clamp = |point: &mut Point| *point = point.grid_clamp(term, Boundary::Grid);
        clamp(&mut self.cursor);
        if let Some((_, anchor)) = &mut self.visual {
            clamp(anchor);
        }
    }

    fn rebase<T>(&mut self, term: &Term<T>) {
        self.seen = (term.grid().history_size(), term.grid().display_offset());
    }

    fn view_point<T>(&self, term: &Term<T>) -> [usize; 2] {
        let offset = term.grid().display_offset() as i32;
        let row = (self.cursor.line.0 + offset).clamp(0, term.screen_lines() as i32 - 1);
        [row as usize, self.cursor.column.0]
    }
}

/// The first and last lines in view.
fn view<T>(term: &Term<T>) -> (Line, Line) {
    let top = Line(-(term.grid().display_offset() as i32));
    (top, top + (term.screen_lines() as i32 - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_core::test::Harness;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;

    fn at(line: i32, column: usize) -> Point {
        Point::new(Line(line), Column(column))
    }

    fn harness(cols: usize, rows: usize, scrollback: usize, text: &str) -> Harness<VoidListener> {
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        let mut h = Harness::with_config(cols, rows, config, VoidListener);
        h.feed(text.replace('\n', "\r\n").as_bytes());
        h
    }

    struct Session {
        h: Harness<VoidListener>,
        copy: CopyMode,
    }

    impl Session {
        fn new(cols: usize, rows: usize, text: &str) -> Self {
            Self::with_scrollback(cols, rows, 1000, text)
        }

        fn with_scrollback(cols: usize, rows: usize, scrollback: usize, text: &str) -> Self {
            let mut h = harness(cols, rows, scrollback, text);
            let copy = CopyMode::enter(&mut h.term, 1, scrollback);
            Self { h, copy }
        }

        fn run(&mut self, command: CopyCommand) -> Outcome {
            assert_eq!(self.copy.follow(&mut self.h.term), Follow::Stay(0));
            self.copy.apply(&mut self.h.term, command)
        }

        fn go(&mut self, motion: Motion, count: u32) -> Point {
            self.run(CopyCommand::Move { motion, count });
            self.copy.cursor
        }

        fn put(&mut self, point: Point) {
            self.copy.cursor = point;
            self.copy.want = point.column.0;
        }

        fn yank(&mut self, motion: Option<Motion>, count: u32) -> Option<String> {
            match self.run(CopyCommand::Yank { motion, count }) {
                Outcome::Yank(text) => text,
                other => panic!("{other:?}"),
            }
        }

        fn feed(&mut self, text: &str) {
            self.h.feed(text.replace('\n', "\r\n").as_bytes());
        }

        /// The text of the view's rows.
        fn screen(&mut self) -> Vec<String> {
            let frame = crate::term_core::screen(&mut self.h.term, true);
            (0..frame.rows)
                .map(|row| {
                    frame
                        .lines
                        .iter()
                        .find(|line| line.0 == row)
                        .map(|line| line.1.iter().map(|run| run.1.as_str()).collect())
                        .unwrap_or_default()
                })
                .collect()
        }

        /// The character under the cursor.
        fn under(&self) -> char {
            self.h.term.grid()[self.copy.cursor].c
        }
    }

    fn numbered(lines: usize) -> String {
        (1..=lines).map(|n| format!("line {n}\n")).collect()
    }

    #[test]
    fn the_cursor_starts_where_the_terminals_is() {
        let s = Session::new(20, 5, "one\ntwo $ ");
        assert_eq!(s.copy.cursor, at(1, 6));
        assert_eq!(s.copy.status(&s.h.term).cursor, [1, 6]);

        // Scrolled away from it, the cursor starts at the bottom left of the view.
        let mut h = harness(20, 3, 100, &numbered(10));
        h.term.scroll_display(Scroll::Delta(4));
        let copy = CopyMode::enter(&mut h.term, 1, 100);
        assert_eq!(copy.status(&h.term).cursor, [2, 0]);
    }

    #[test]
    fn output_does_not_move_the_view_or_the_cursor_at_the_bottom() {
        let mut s = Session::new(20, 4, &numbered(6));
        assert_eq!(s.screen(), ["line 4", "line 5", "line 6", ""]);
        s.go(Motion::Up, 2);
        assert_eq!(s.under(), 'l');
        let text = |s: &Session| s.h.term.grid()[s.copy.cursor.line][Column(5)].c;
        assert_eq!(text(&s), '5');

        // Output starts on the empty row in view, then pushes lines into history.
        s.feed(&numbered(5));
        assert_eq!(s.copy.follow(&mut s.h.term), Follow::Stay(5));
        let shown = ["line 4", "line 5", "line 6", "line 1"];
        assert_eq!(s.screen(), shown, "the view stays on its text");
        assert_eq!(text(&s), '5', "so does the cursor");
        assert_eq!(s.copy.status(&s.h.term).cursor, [1, 0]);

        // Once scrolled back, the grid keeps the view still; it is counted all the same.
        s.feed(&numbered(3));
        assert_eq!(s.copy.follow(&mut s.h.term), Follow::Stay(3));
        assert_eq!(s.screen(), shown);
        assert_eq!(text(&s), '5');
    }

    #[test]
    fn nothing_leaves_a_full_history_while_in_copy_mode() {
        let mut s = Session::with_scrollback(20, 3, 3, &numbered(10));
        assert_eq!(s.h.term.grid().history_size(), 3);
        assert_eq!(s.screen(), ["line 9", "line 10", ""]);
        s.feed(&numbered(20));
        assert_eq!(s.copy.follow(&mut s.h.term), Follow::Stay(20));
        assert_eq!(s.screen(), ["line 9", "line 10", "line 1"]);

        // Leaving puts the usual limit back.
        assert!(!s.copy.leave(&mut s.h.term));
        assert_eq!(s.h.term.grid().history_size(), 3);
    }

    #[test]
    fn a_selection_keeps_to_its_text_as_output_arrives() {
        let mut s = Session::new(20, 4, "alpha\nbeta\ngamma");
        s.put(at(1, 0));
        s.run(CopyCommand::Visual {
            kind: SelectionKind::Line,
        });
        s.feed("\nmore\nand more\n");
        s.copy.follow(&mut s.h.term);
        assert_eq!(select::text(&s.h.term).as_deref(), Some("beta"));
    }

    #[test]
    fn clearing_history_or_switching_screens_is_survived() {
        let mut s = Session::new(20, 3, &numbered(10));
        s.go(Motion::Top, 0);
        s.feed("\x1b[3J");
        assert_eq!(s.copy.follow(&mut s.h.term), Follow::Stay(0));
        assert!(s.copy.cursor.line >= s.h.term.topmost_line());

        s.feed("\x1b[?1049h");
        assert_eq!(s.copy.follow(&mut s.h.term), Follow::Leave);
        let copy = std::mem::replace(&mut s.copy, CopyMode::enter(&mut s.h.term, 2, 1000));
        assert!(
            copy.leave(&mut s.h.term),
            "the limit waits for the main screen"
        );
    }

    #[test]
    fn a_resize_puts_the_cursor_back_on_its_cell() {
        let mut s = Session::new(20, 4, "abcdef\nghi");
        s.put(at(0, 3));
        let cell = s.copy.view_cell(&s.h.term);
        s.h.term
            .resize(crate::term_core::Size { cols: 10, rows: 4 });
        s.copy.resized(&mut s.h.term, cell);
        assert_eq!(s.copy.cursor, at(0, 3));
    }

    #[test]
    fn h_and_l_stay_on_the_line_and_j_and_k_keep_their_column() {
        let mut s = Session::new(20, 6, "a long line\nab\n\nanother long one");
        s.put(at(0, 0));
        assert_eq!(s.go(Motion::Right, 3), at(0, 3));
        assert_eq!(s.go(Motion::Right, 99), at(0, 10), "never past the text");
        assert_eq!(s.go(Motion::Left, 2), at(0, 8));
        assert_eq!(s.go(Motion::Down, 1), at(1, 1), "within the row's text");
        assert_eq!(s.go(Motion::Down, 1), at(2, 0));
        assert_eq!(s.go(Motion::Down, 1), at(3, 8), "the column was remembered");
        assert_eq!(s.go(Motion::Down, 5), at(3, 8), "the last line of output");
        assert_eq!(s.go(Motion::LineEnd, 0), at(3, 15));
        assert_eq!(s.go(Motion::Up, 3), at(0, 10), "`$` keeps to line ends");
        assert_eq!(s.go(Motion::LineStart, 0), at(0, 0));
    }

    #[test]
    fn word_motions_counts_and_line_motions() {
        let mut s = Session::new(30, 4, "  git commit -m msg\nnext");
        s.put(at(0, 0));
        assert_eq!(s.go(Motion::Word { big: false }, 2), at(0, 6));
        assert_eq!(s.go(Motion::End { big: true }, 0), at(0, 11));
        assert_eq!(s.go(Motion::Back { big: false }, 2), at(0, 2));
        assert_eq!(
            s.go(Motion::Back { big: false }, 1),
            at(0, 0),
            "the start of the text"
        );
        assert_eq!(s.go(Motion::FirstNonBlank, 0), at(0, 2));
        assert_eq!(s.go(Motion::LineEnd, 2), at(1, 3));
    }

    #[test]
    fn find_and_repeat_on_the_line() {
        let mut s = Session::new(20, 3, "a,b,c,d");
        s.put(at(0, 0));
        assert_eq!(
            s.go(
                Motion::Find {
                    target: ",".into(),
                    back: false,
                    till: true
                },
                2
            ),
            at(0, 2)
        );
        assert_eq!(s.go(Motion::RepeatFind { reverse: false }, 0), at(0, 4));
        assert_eq!(s.go(Motion::RepeatFind { reverse: true }, 0), at(0, 2));
        let missing = Motion::Find {
            target: "z".into(),
            back: false,
            till: false,
        };
        assert_eq!(
            s.go(missing, 0),
            at(0, 2),
            "nothing found: the cursor stays"
        );
    }

    #[test]
    fn gg_g_and_counts_go_through_the_scrollback() {
        let mut s = Session::new(20, 4, &numbered(10));
        assert_eq!(s.go(Motion::Top, 0), at(-7, 0));
        assert_eq!(s.screen()[0], "line 1");
        assert_eq!(
            s.go(Motion::Bottom, 0).line,
            Line(3),
            "the terminal cursor's row"
        );
        assert_eq!(s.go(Motion::Bottom, 3), at(-5, 0));
        assert_eq!(s.h.term.grid()[Line(-5)][Column(5)].c, '3');
        assert_eq!(s.go(Motion::Top, 4), at(-4, 0));
        assert_eq!(
            s.go(Motion::Bracket, 50).line,
            Line(-2),
            "`50%`: line 6 of 11"
        );
    }

    #[test]
    fn h_m_and_l_go_to_the_rows_in_view() {
        let mut s = Session::new(20, 5, &numbered(20));
        s.h.term.scroll_display(Scroll::Delta(5));
        s.copy.scrolled(&mut s.h.term);
        assert_eq!(s.screen()[0], "line 12");
        assert_eq!(s.go(Motion::ScreenTop, 0), at(-5, 0));
        assert_eq!(s.go(Motion::ScreenTop, 2), at(-4, 0));
        assert_eq!(s.go(Motion::ScreenBottom, 0), at(-1, 0));
        assert_eq!(s.go(Motion::ScreenBottom, 2), at(-2, 0));
        assert_eq!(s.go(Motion::ScreenMiddle, 0), at(-3, 0));
        assert_eq!(s.h.term.grid().display_offset(), 5, "the view stayed");
    }

    #[test]
    fn half_and_full_pages_scroll_and_take_the_cursor() {
        let mut s = Session::new(20, 6, &numbered(30));
        let start = s.copy.cursor;
        s.run(CopyCommand::Scroll {
            page: Page::HalfUp,
            count: 0,
        });
        assert_eq!(s.copy.cursor.line, start.line - 3);
        assert_eq!(s.h.term.grid().display_offset(), 3);
        s.run(CopyCommand::Scroll {
            page: Page::Up,
            count: 0,
        });
        assert_eq!(s.h.term.grid().display_offset(), 7);
        let (top, bottom) = view(&s.h.term);
        assert!((top..=bottom).contains(&s.copy.cursor.line), "kept in view");
        s.run(CopyCommand::Scroll {
            page: Page::HalfDown,
            count: 2,
        });
        assert_eq!(s.h.term.grid().display_offset(), 5);
    }

    #[test]
    fn selections_copy_characters_lines_and_blocks() {
        let mut s = Session::new(20, 5, "abcd efgh\nijkl mnop\nqrst uvwx");
        s.put(at(0, 2));
        s.run(CopyCommand::Visual {
            kind: SelectionKind::Chars,
        });
        s.go(Motion::Down, 1);
        assert_eq!(s.copy.status(&s.h.term).visual, Some(SelectionKind::Chars));
        assert_eq!(select::text(&s.h.term).as_deref(), Some("cd efgh\nijk"));

        s.run(CopyCommand::Visual {
            kind: SelectionKind::Line,
        });
        assert_eq!(
            select::text(&s.h.term).as_deref(),
            Some("abcd efgh\nijkl mnop")
        );

        s.run(CopyCommand::Visual {
            kind: SelectionKind::Block,
        });
        s.go(Motion::Down, 1);
        s.go(Motion::Right, 3);
        assert_eq!(s.yank(None, 0).as_deref(), Some("cd e\nkl m\nst u"));

        // The same key again stops selecting.
        let mut s = Session::new(20, 5, "abc");
        s.put(at(0, 0));
        let visual = CopyCommand::Visual {
            kind: SelectionKind::Chars,
        };
        s.run(visual.clone());
        s.run(visual);
        assert_eq!(s.copy.status(&s.h.term).visual, None);
        assert_eq!(s.h.term.selection, None);
        assert_eq!(s.yank(None, 0), None, "nothing to copy");
    }

    #[test]
    fn a_block_selection_reaches_past_short_lines() {
        let mut s = Session::new(20, 5, "abcdef\nab\nabcdef");
        s.put(at(0, 3));
        s.run(CopyCommand::Visual {
            kind: SelectionKind::Block,
        });
        s.go(Motion::Down, 2);
        assert_eq!(s.copy.cursor, at(2, 3));
        s.go(Motion::Right, 1);
        assert_eq!(s.yank(None, 0).as_deref(), Some("de\n\nde"));
    }

    #[test]
    fn y_with_a_motion_copies_what_it_moves_over() {
        let text = "one two three\nfour (five) six\nseven";
        let yank = |from: Point, motion: Motion, count: u32| {
            let mut s = Session::new(30, 5, text);
            s.put(from);
            s.yank(Some(motion), count)
        };
        let word = Motion::Word { big: false };
        assert_eq!(yank(at(0, 0), word.clone(), 0).as_deref(), Some("one "));
        assert_eq!(yank(at(0, 0), word.clone(), 2).as_deref(), Some("one two "));
        assert_eq!(
            yank(at(0, 8), word, 0).as_deref(),
            Some("three"),
            "`yw` on a line's last word stops at its end"
        );
        assert_eq!(
            yank(at(0, 0), Motion::End { big: false }, 0).as_deref(),
            Some("one")
        );
        assert_eq!(
            yank(at(0, 4), Motion::LineEnd, 0).as_deref(),
            Some("two three")
        );
        assert_eq!(
            yank(at(0, 4), Motion::Back { big: false }, 0).as_deref(),
            Some("one ")
        );
        assert_eq!(yank(at(0, 4), Motion::Right, 0).as_deref(), Some("t"));
        assert_eq!(yank(at(0, 12), Motion::Right, 0).as_deref(), Some("e"));
        assert_eq!(
            yank(at(1, 1), Motion::Line, 0).as_deref(),
            Some("four (five) six")
        );
        assert_eq!(
            yank(at(1, 1), Motion::Line, 2).as_deref(),
            Some("four (five) six\nseven")
        );
        assert_eq!(
            yank(at(0, 5), Motion::Down, 0).as_deref(),
            Some("one two three\nfour (five) six")
        );
        let till = Motion::Find {
            target: ")".into(),
            back: false,
            till: false,
        };
        assert_eq!(yank(at(1, 5), till, 0).as_deref(), Some("(five)"));
        assert_eq!(
            yank(at(1, 0), Motion::Bracket, 0).as_deref(),
            Some("four (five)")
        );
    }

    #[test]
    fn slash_and_question_mark_search_and_n_repeats() {
        let mut s = Session::new(30, 6, "an error\nfine\nerror again\nError: X\n$ ");
        let search = |pattern: &str, backward| CopyCommand::Search {
            pattern: pattern.into(),
            backward,
            count: 0,
        };
        let n = |reverse| Motion::SearchNext { reverse };
        s.run(search("error", true));
        assert_eq!(
            s.copy.cursor,
            at(3, 0),
            "the nearest match above, in any case"
        );
        assert_eq!(s.copy.message, None);
        assert_eq!(s.go(n(false), 0), at(2, 0), "`n` keeps going up");
        assert_eq!(s.go(n(false), 0), at(0, 3));
        assert_eq!(s.go(n(false), 0), at(3, 0), "wrapped");
        assert_eq!(
            s.copy.message.as_deref(),
            Some("Search hit TOP, continuing at BOTTOM")
        );
        assert_eq!(s.go(n(true), 0), at(0, 3), "`N` goes the other way");
        assert_eq!(
            s.copy.message.as_deref(),
            Some("Search hit BOTTOM, continuing at TOP")
        );
        assert_eq!(s.go(n(true), 2), at(3, 0), "with a count");

        s.run(search("", false));
        assert_eq!(
            s.copy.cursor,
            at(0, 3),
            "an empty pattern searches for the last one"
        );

        // Smart case: a capital letter makes the search match case.
        s.run(search("Error", false));
        assert_eq!(s.copy.cursor, at(3, 0));
        s.run(search("err.r a", false));
        assert_eq!(s.copy.cursor, at(2, 0), "a regular expression");

        s.run(search("nowhere", false));
        assert_eq!(s.copy.cursor, at(2, 0));
        assert_eq!(
            s.copy.message.as_deref(),
            Some("Pattern not found: nowhere")
        );
        s.run(search("(", false));
        assert_eq!(s.copy.message.as_deref(), Some("Invalid pattern: ("));
        assert_eq!(s.copy.matches(&s.h.term), (Vec::new(), None));
    }

    #[test]
    fn found_matches_are_shown() {
        let mut s = Session::new(30, 6, "an error\nerror again");
        s.run(CopyCommand::Search {
            pattern: "error".into(),
            backward: true,
            count: 0,
        });
        let (matches, focused) = s.copy.matches(&s.h.term);
        assert_eq!(matches, [Span(0, 3, 0, 7, false), Span(1, 0, 1, 4, false)]);
        assert_eq!(focused, Some(Span(1, 0, 1, 4, false)));
    }

    #[test]
    fn prompts_are_reached_with_brackets() {
        let mut s = Session::new(
            20,
            8,
            "\x1b]8;id=p1;twominal-prompt:1\x1b\\$ \x1b]8;;\x1b\\ls\na\nb\n\
             \x1b]8;id=p2;twominal-prompt:2\x1b\\$ \x1b]8;;\x1b\\pwd\n/\n\
             \x1b]8;id=p3;twominal-prompt:3\x1b\\$ \x1b]8;;\x1b\\",
        );
        assert_eq!(s.go(Motion::PromptBack, 0), at(3, 2));
        assert_eq!(s.go(Motion::PromptBack, 0), at(0, 2));
        assert_eq!(
            s.go(Motion::PromptBack, 0),
            at(0, 2),
            "no prompt above the first"
        );
        assert_eq!(s.go(Motion::PromptForward, 2), at(5, 2));
        s.put(at(5, 0));
        assert_eq!(
            s.yank(Some(Motion::PromptBack), 0).as_deref(),
            Some("$ pwd\n/\n$")
        );
    }

    #[test]
    fn gx_shows_the_link_first_and_opens_it_the_second_time() {
        let mut s = Session::new(40, 3, "see https://example.com/a now");
        s.put(at(0, 8));
        let Outcome::Found { found, explicit } = s.run(CopyCommand::Open { confirm: false }) else {
            panic!("a link is under the cursor");
        };
        assert!(!explicit);
        assert_eq!(found.text, "https://example.com/a");
        s.copy.show_link(found.text.clone(), &found);
        let status = s.copy.status(&s.h.term);
        assert_eq!(status.target.as_deref(), Some("https://example.com/a"));
        assert_eq!(status.link, Some(Span(0, 4, 0, 24, false)));
        assert_eq!(
            s.run(CopyCommand::Open { confirm: true }),
            Outcome::Open("https://example.com/a".into())
        );

        // Moving away forgets it.
        s.copy.show_link(found.text.clone(), &found);
        s.go(Motion::Right, 1);
        assert_eq!(s.copy.status(&s.h.term).target, None);
        assert_eq!(
            s.run(CopyCommand::Open { confirm: true }),
            Outcome::Stay,
            "↩ moves down when no link is shown"
        );
        s.put(at(0, 0));
        s.run(CopyCommand::Open { confirm: false });
        assert!(matches!(
            s.run(CopyCommand::Open { confirm: false }),
            Outcome::Found { .. }
        ));
        s.put(at(0, 3));
        assert_eq!(s.run(CopyCommand::Open { confirm: false }), Outcome::Stay);
        assert_eq!(s.copy.message.as_deref(), Some("No link under the cursor"));
    }

    #[test]
    fn at_13_a_line_found_by_searching_up_is_copied() {
        let mut s = Session::new(
            40,
            8,
            "make\ncc -c main.c\nmain.c:3: error: boom\n1 error generated.\n$ ",
        );
        s.run(CopyCommand::Search {
            pattern: "error".into(),
            backward: true,
            count: 0,
        });
        s.run(CopyCommand::Visual {
            kind: SelectionKind::Line,
        });
        assert_eq!(s.yank(None, 0).as_deref(), Some("1 error generated."));

        let mut s = Session::new(40, 8, "cc -c main.c\nmain.c:3: error: boom\n$ ");
        s.run(CopyCommand::Search {
            pattern: "error".into(),
            backward: true,
            count: 0,
        });
        s.run(CopyCommand::Visual {
            kind: SelectionKind::Line,
        });
        assert_eq!(s.yank(None, 0).as_deref(), Some("main.c:3: error: boom"));
    }

    #[test]
    fn commands_arrive_as_the_page_sends_them() {
        let command: CopyCommand = serde_json::from_str(
            r#"{"type":"move","motion":{"type":"find","target":"x","back":true,"till":false},"count":3}"#,
        )
        .unwrap();
        assert_eq!(
            command,
            CopyCommand::Move {
                motion: Motion::Find {
                    target: "x".into(),
                    back: true,
                    till: false
                },
                count: 3
            }
        );
        let command: CopyCommand =
            serde_json::from_str(r#"{"type":"scroll","page":"halfDown"}"#).unwrap();
        assert_eq!(
            command,
            CopyCommand::Scroll {
                page: Page::HalfDown,
                count: 0
            }
        );
        let command: CopyCommand =
            serde_json::from_str(r#"{"type":"yank","motion":null}"#).unwrap();
        assert_eq!(
            command,
            CopyCommand::Yank {
                motion: None,
                count: 0
            }
        );
        let command: CopyCommand =
            serde_json::from_str(r#"{"type":"visual","kind":"block"}"#).unwrap();
        assert_eq!(
            command,
            CopyCommand::Visual {
                kind: SelectionKind::Block
            }
        );
    }

    /// A wide character's spacer pushed into the scrollback, as `ESC[H 中 ESC[H ESC[P` leaves it,
    /// is repaired before copy mode searches over it (REL-01).
    #[test]
    fn copy_mode_searches_back_over_a_repaired_scrollback() {
        let mut harness = Harness::new(10, 3);
        harness.feed("\x1b[H中\x1b[H\x1b[P".as_bytes()).feed(b"\r\n\n\n\n\nend");
        crate::term_core::repair::all(&mut harness.term);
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
        harness.frame();
    }
}
