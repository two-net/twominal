//! Terminal Core: turns `alacritty_terminal` screen state into plain data.
//!
//! Parsing, the grid, scrollback, reflow, selection and search live in `alacritty_terminal`. This
//! module only extracts what a view of the grid needs and offers small queries over it
//! (selection, find, links, moving through the text, the queries a program sends), so it depends
//! on no other component (ARC-02) and is deterministic for a given byte stream, handed on in whole
//! characters (ARC-03).
//!
//! The interface (ARC-01): `screen` gives the `Screen` to draw, from the damage since the last
//! call; `Size`, `Palette`, `flag` and `mode` describe the grid, its cells and its colours;
//! `find`, `links`, `navigate` and `select` read and mark the grid; `queries` and `keyboard` take
//! apart what a program asks, and `osc` caps how long its strings may be; `repair` mends what
//! the parser leaves amiss; `whole_chars` cuts output for the parser.

#[cfg(test)]
mod cell_widths;
pub mod find;
pub mod keyboard;
pub mod links;
pub mod navigate;
pub mod osc;
pub mod queries;
pub mod repair;
pub mod select;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{point_to_viewport, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, NamedColor};
use alacritty_terminal::Term;
use serde::Serialize;

pub use alacritty_terminal::grid::Scroll;
pub use alacritty_terminal::vte::ansi::Rgb;
pub use find::FindStatus;

/// The fewest columns a grid has. alacritty_terminal can't take fewer: a wide character
/// written into one column lands outside the line, and narrowing to one column with a wide
/// character on screen never ends (REL-01).
pub const MIN_COLUMNS: usize = 2;

/// How much of `bytes` ends on a whole UTF-8 character: all of it, unless it stops partway into
/// one. Output goes to the parser in whole characters, with the rest of a cut one held for the
/// next read: the parser (vte 0.15.0) completes a character cut across two reads, but when
/// another cut one follows within three bytes, it drops what came between them.
pub fn whole_chars(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for back in 1..=len.min(3) {
        let needs = match bytes[len - back] {
            0x80..=0xBF => continue,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return len,
        };
        return if needs > back { len - back } else { len };
    }
    len
}

/// Grid size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Default foreground colour.
pub const COLOR_FG: i32 = -1;
/// Default background colour.
pub const COLOR_BG: i32 = -2;
/// Marks a 24-bit colour; the low 24 bits hold `0xRRGGBB`.
pub const COLOR_RGB: i32 = 0x100_0000;

/// The colours programs see when they ask for them (OSC 4, 10, 11 and 12), handed over by the
/// theme as plain data (ARC-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    /// The 16 named colours.
    pub ansi: [Rgb; 16],
}

impl Palette {
    /// The colour at an index of alacritty's colour table: the 256-colour palette, then the
    /// default foreground, background and cursor, then dim variants.
    ///
    /// Above 15, the 6×6×6 cube and the gray ramp are drawn exactly as the renderer draws them.
    pub fn color(&self, index: usize) -> Rgb {
        let gray = |level: u8| Rgb {
            r: level,
            g: level,
            b: level,
        };
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let index = index - 16;
                let level = |step: usize| if step == 0 { 0 } else { (55 + step * 40) as u8 };
                Rgb {
                    r: level(index / 36),
                    g: level(index / 6 % 6),
                    b: level(index % 6),
                }
            }
            232..=255 => gray((8 + (index - 232) * 10) as u8),
            i if i == NamedColor::Background as usize => self.bg,
            i if i == NamedColor::Cursor as usize => self.cursor,
            i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                self.ansi[i - NamedColor::DimBlack as usize]
            }
            _ => self.fg,
        }
    }
}

/// Cell flags as sent to the renderer. Our own bits, independent of alacritty's layout.
pub mod flag {
    pub const BOLD: u16 = 1;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const DOUBLE_UNDERLINE: u16 = 1 << 4;
    pub const CURLY_UNDERLINE: u16 = 1 << 5;
    pub const DOTTED_UNDERLINE: u16 = 1 << 6;
    pub const DASHED_UNDERLINE: u16 = 1 << 7;
    pub const STRIKEOUT: u16 = 1 << 8;
    pub const INVERSE: u16 = 1 << 9;
    pub const HIDDEN: u16 = 1 << 10;
    pub const WIDE: u16 = 1 << 11;
}

/// Terminal modes the frontend needs for input encoding.
pub mod mode {
    pub const APP_CURSOR: u32 = 1;
    pub const BRACKETED_PASTE: u32 = 1 << 1;
    pub const ALT_SCREEN: u32 = 1 << 2;
    pub const SHOW_CURSOR: u32 = 1 << 3;
    pub const APP_KEYPAD: u32 = 1 << 4;
    pub const FOCUS_IN_OUT: u32 = 1 << 5;
    /// Mouse reporting of presses and releases (mode 1000).
    pub const MOUSE_CLICK: u32 = 1 << 6;
    /// Mouse reporting, plus motion while a button is down (1002).
    pub const MOUSE_DRAG: u32 = 1 << 7;
    /// Mouse reporting, plus all motion (1003).
    pub const MOUSE_MOTION: u32 = 1 << 8;
    /// SGR encoding of mouse reports (1006).
    pub const SGR_MOUSE: u32 = 1 << 9;
    /// UTF-8 encoding of mouse report coordinates (1005).
    pub const UTF8_MOUSE: u32 = 1 << 10;
    /// The wheel sends arrow keys on the alternate screen (1007).
    pub const ALTERNATE_SCROLL: u32 = 1 << 11;
    /// The kitty keyboard protocol's disambiguate flag (VIM-22). The grid doesn't keep these
    /// flags (`keyboard::KeyboardModes` does), so `screen` never sets it.
    pub const KITTY_DISAMBIGUATE: u32 = 1 << 12;
}

/// A run of identically styled cells: `[col, text, fg, bg, flags, underline colour]`.
///
/// A run is either one cell (two for a wide character) or a stretch of cells holding one plain
/// character each: ASCII, box drawing or block elements.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Run(pub usize, pub String, pub i32, pub i32, pub u16, pub i32);

/// One rendered viewport row: `[row, runs]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row(pub usize, pub Vec<Run>);

/// Cursor position in the viewport, its shape and whether it blinks: `[row, col, shape, blink]`.
///
/// Shapes: 0 block, 1 underline, 2 beam, 3 hollow block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Cursor(pub usize, pub usize, pub u8, pub bool);

/// Cells of the viewport from one cell to another, both included:
/// `[startRow, startCol, endRow, endCol, block]`. A block covers the same columns on every row;
/// otherwise the range runs like text, to the end of each row but the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Span(pub usize, pub usize, pub usize, pub usize, pub bool);

impl Span {
    /// The part of the grid range `start..=end` inside the viewport, if any.
    pub fn in_view<T>(term: &Term<T>, start: Point, end: Point, block: bool) -> Option<Span> {
        let offset = term.grid().display_offset() as i32;
        let rows = term.screen_lines() as i32;
        let last_col = term.last_column().0;
        let top = Line(-offset);
        let bottom = Line(rows - 1 - offset);
        if end.line < top || start.line > bottom || rows == 0 {
            return None;
        }
        let row = |line: Line| (line.0 + offset) as usize;
        let (start_row, start_col) = if start.line < top {
            (0, if block { start.column.0 } else { 0 })
        } else {
            (row(start.line), start.column.0)
        };
        let (end_row, end_col) = if end.line > bottom {
            (row(bottom), if block { end.column.0 } else { last_col })
        } else {
            (row(end.line), end.column.0)
        };
        Some(Span(
            start_row,
            start_col.min(last_col),
            end_row,
            end_col.min(last_col),
            block,
        ))
    }
}

/// What the grid shows, as the renderer needs it to bring its view up to date.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    /// Every row is included and the renderer should drop rows it has not been sent.
    pub full: bool,
    pub cols: usize,
    pub rows: usize,
    pub lines: Vec<Row>,
    pub cursor: Option<Cursor>,
    pub mode: u32,
    /// Lines scrolled back into history; 0 means the view follows output.
    pub offset: usize,
    /// The line just above the view, while history holds one, and the line just below it, while
    /// scrolled back. Sent with every frame, so a view moved by a fraction of a line for smooth
    /// scrolling (ANI-01) has the line coming in.
    pub above: Option<Vec<Run>>,
    pub below: Option<Vec<Run>>,
    /// The selected cells in view (TERM-09).
    pub selection: Option<Span>,
}

/// Collects damage since the last call and returns what the screen shows, then resets the damage.
///
/// `force_full` sends every row regardless of damage, e.g. when a hidden view shows again.
pub fn screen<T: EventListener>(term: &mut Term<T>, force_full: bool) -> Screen {
    let rows = term.screen_lines();
    let cols = term.columns();

    let damaged: Option<Vec<usize>> = match term.damage() {
        TermDamage::Full => None,
        TermDamage::Partial(lines) => Some(lines.map(|bounds| bounds.line).collect()),
    };
    let full = force_full || damaged.is_none();
    let rows_to_send = match damaged {
        Some(lines) if !full => lines,
        _ => (0..rows).collect(),
    };

    let offset = term.grid().display_offset();
    let lines = rows_to_send
        .into_iter()
        .filter(|&row| row < rows)
        .map(|row| Row(row, row_runs(term, Line(row as i32 - offset as i32))))
        .collect();
    let above =
        (offset < term.grid().history_size()).then(|| row_runs(term, Line(-(offset as i32) - 1)));
    let below = (offset > 0).then(|| row_runs(term, Line(rows as i32 - offset as i32)));

    let blink = term.cursor_style().blinking;
    let content = term.renderable_content();
    let cursor = match content.cursor.shape {
        CursorShape::Hidden => None,
        // Scrolled back, the cursor may be below the view: then there is none to draw.
        shape => point_to_viewport(offset, content.cursor.point)
            .filter(|point| point.line < rows)
            .map(|point| {
                let shape = match shape {
                    CursorShape::Underline => 1,
                    CursorShape::Beam => 2,
                    CursorShape::HollowBlock => 3,
                    _ => 0,
                };
                Cursor(point.line, point.column.0, shape, blink)
            }),
    };
    let selection = content
        .selection
        .and_then(|range| Span::in_view(term, range.start, range.end, range.is_block));
    let mode = encode_mode(*term.mode());

    term.reset_damage();
    Screen {
        full,
        cols,
        rows,
        lines,
        cursor,
        mode,
        offset,
        above,
        below,
        selection,
    }
}

fn encode_mode(term_mode: TermMode) -> u32 {
    [
        (TermMode::APP_CURSOR, mode::APP_CURSOR),
        (TermMode::BRACKETED_PASTE, mode::BRACKETED_PASTE),
        (TermMode::ALT_SCREEN, mode::ALT_SCREEN),
        (TermMode::SHOW_CURSOR, mode::SHOW_CURSOR),
        (TermMode::APP_KEYPAD, mode::APP_KEYPAD),
        (TermMode::FOCUS_IN_OUT, mode::FOCUS_IN_OUT),
        (TermMode::MOUSE_REPORT_CLICK, mode::MOUSE_CLICK),
        (TermMode::MOUSE_DRAG, mode::MOUSE_DRAG),
        (TermMode::MOUSE_MOTION, mode::MOUSE_MOTION),
        (TermMode::SGR_MOUSE, mode::SGR_MOUSE),
        (TermMode::UTF8_MOUSE, mode::UTF8_MOUSE),
        (TermMode::ALTERNATE_SCROLL, mode::ALTERNATE_SCROLL),
    ]
    .into_iter()
    .filter(|(alacritty, _)| term_mode.contains(*alacritty))
    .fold(0, |bits, (_, ours)| bits | ours)
}

/// The bytes that report a focus change to a program that asked for them (mode 1004), else
/// nothing.
pub fn focus_report<T>(term: &Term<T>, focused: bool) -> Option<&'static [u8]> {
    term.mode()
        .contains(TermMode::FOCUS_IN_OUT)
        .then_some(if focused { b"\x1b[I" } else { b"\x1b[O" })
}

/// The reply to DECRQSS (`DCS $ q Pt ST`), which asks for a setting: the graphic rendition new
/// text gets (`m`), which Neovim checks before it uses curly underlines or true colour (VIM-20),
/// or the cursor style (` q`), which Vim asks for. Any other setting is reported as not valid.
pub fn setting_report<T>(term: &Term<T>, setting: &[u8]) -> Vec<u8> {
    let value = match setting {
        b"m" => format!("{}m", rendition(&term.grid().cursor.template)),
        b" q" => format!("{} q", cursor_style(term.cursor_style())),
        _ => return b"\x1bP0$r\x1b\\".to_vec(),
    };
    format!("\x1bP1$r{value}\x1b\\").into_bytes()
}

/// A cell's graphic rendition as SGR parameters, from a reset (0) on.
fn rendition(cell: &Cell) -> String {
    let mut params = vec!["0".to_owned()];
    let attributes = [
        (Flags::BOLD, "1"),
        (Flags::DIM, "2"),
        (Flags::ITALIC, "3"),
        (Flags::UNDERLINE, "4"),
        (Flags::DOUBLE_UNDERLINE, "4:2"),
        (Flags::UNDERCURL, "4:3"),
        (Flags::DOTTED_UNDERLINE, "4:4"),
        (Flags::DASHED_UNDERLINE, "4:5"),
        (Flags::INVERSE, "7"),
        (Flags::HIDDEN, "8"),
        (Flags::STRIKEOUT, "9"),
    ];
    for (flag, param) in attributes {
        if cell.flags.contains(flag) {
            params.push(param.to_owned());
        }
    }
    params.extend(color_param(cell.fg, 30, 90, 38));
    params.extend(color_param(cell.bg, 40, 100, 48));
    if let Some(color) = cell.underline_color() {
        params.extend(color_param(color, 58, 58, 58));
    }
    params.join(";")
}

/// The SGR parameter that sets `color`: `normal` and `bright` start the 8 named colours and their
/// bright variants, and `extended` the 256-colour and 24-bit forms. Default colours need none.
fn color_param(color: Color, normal: u16, bright: u16, extended: u16) -> Option<String> {
    let index = match color {
        Color::Spec(rgb) => return Some(format!("{extended}:2::{}:{}:{}", rgb.r, rgb.g, rgb.b)),
        Color::Indexed(index) => return Some(format!("{extended}:5:{index}")),
        Color::Named(named) => named as u16,
    };
    match index {
        // The underline colour has no named forms.
        _ if normal == extended && index < 16 => Some(format!("{extended}:5:{index}")),
        0..=7 => Some((normal + index).to_string()),
        8..=15 => Some((bright + index - 8).to_string()),
        _ => None,
    }
}

/// DECSCUSR's parameter for a cursor style: 1 and 2 a blinking and a steady block, 3 and 4 an
/// underline, 5 and 6 a bar.
fn cursor_style(style: CursorStyle) -> u8 {
    let blinking = if style.blinking { 1 } else { 2 };
    match style.shape {
        CursorShape::Underline => 2 + blinking,
        CursorShape::Beam => 4 + blinking,
        _ => blinking,
    }
}

/// Builds the styled runs of one grid line.
///
/// Runs cover the line contiguously from column 0 up to the last visible cell, so the row's text
/// reads the same as the line. Characters that a fallback font may draw at its own width get a
/// run of their own, positioned on the grid, so they cannot drift the cells after them (TERM-06):
/// wide characters, anything outside ASCII and box drawing, and characters with combining marks.
fn row_runs<T>(term: &Term<T>, line: Line) -> Vec<Run> {
    let colors = term.colors();
    let row = &term.grid()[line];
    let cols = term.columns();

    let last = (0..cols).rev().find(|&col| !is_blank(&row[Column(col)]));
    let Some(last) = last else { return Vec::new() };

    let mut runs: Vec<Run> = Vec::new();
    // Whether the last run is a single cell that nothing may join.
    let mut last_alone = false;
    for col in 0..=last {
        let cell = &row[Column(col)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }

        let fg = encode_color(cell.fg, colors);
        let bg = encode_color(cell.bg, colors);
        let ul = cell
            .underline_color()
            .map_or(COLOR_FG, |color| encode_color(color, colors));
        let flags = encode_flags(cell.flags);

        let mut text = String::new();
        if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
            text.push(' ');
        } else {
            text.push(cell.c);
            if let Some(zerowidth) = cell.zerowidth() {
                // A line in the scrollback may hold more than the screen keeps (REL-01).
                text.extend(zerowidth.iter().take(repair::MAX_MARKS));
            }
        }

        let alone = flags & flag::WIDE != 0 || !is_plain(&text);
        match runs.last_mut() {
            Some(run)
                if !alone && !last_alone && (run.2, run.3, run.4, run.5) == (fg, bg, flags, ul) =>
            {
                run.1.push_str(&text)
            }
            _ => runs.push(Run(col, text, fg, bg, flags, ul)),
        }
        last_alone = alone;
    }
    runs
}

/// Text that the terminal font draws one cell per character: ASCII, box drawing and block
/// elements, with no combining marks.
fn is_plain(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c))
        && text.chars().count() == 1
}

/// A cell that renders as nothing: a space on the default background with no decoration.
fn is_blank(cell: &Cell) -> bool {
    let decorations = Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT;
    cell.c == ' '
        && cell.bg == Color::Named(NamedColor::Background)
        && !cell.flags.intersects(decorations)
        && cell.zerowidth().is_none()
}

fn encode_flags(flags: Flags) -> u16 {
    [
        (Flags::BOLD, flag::BOLD),
        (Flags::DIM, flag::DIM),
        (Flags::ITALIC, flag::ITALIC),
        (Flags::UNDERLINE, flag::UNDERLINE),
        (Flags::DOUBLE_UNDERLINE, flag::DOUBLE_UNDERLINE),
        (Flags::UNDERCURL, flag::CURLY_UNDERLINE),
        (Flags::DOTTED_UNDERLINE, flag::DOTTED_UNDERLINE),
        (Flags::DASHED_UNDERLINE, flag::DASHED_UNDERLINE),
        (Flags::STRIKEOUT, flag::STRIKEOUT),
        (Flags::INVERSE, flag::INVERSE),
        (Flags::HIDDEN, flag::HIDDEN),
        (Flags::WIDE_CHAR, flag::WIDE),
    ]
    .into_iter()
    .filter(|(alacritty, _)| flags.contains(*alacritty))
    .fold(0, |bits, (_, ours)| bits | ours)
}

/// Encodes a colour as a palette index, a default marker, or 24-bit RGB.
///
/// Palette entries redefined by the program (OSC 4/10/11) are sent as RGB so they win over
/// the theme.
fn encode_color(color: Color, colors: &Colors) -> i32 {
    let rgb = |rgb: Rgb| {
        COLOR_RGB | (i32::from(rgb.r) << 16) | (i32::from(rgb.g) << 8) | i32::from(rgb.b)
    };
    let index = match color {
        Color::Spec(spec) => return rgb(spec),
        Color::Indexed(index) => usize::from(index),
        Color::Named(named) => named as usize,
    };
    if let Some(spec) = colors[index] {
        return rgb(spec);
    }
    match index {
        0..=255 => index as i32,
        i if i == NamedColor::Background as usize => COLOR_BG,
        // Dim variants of the 16 named colours.
        i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
            (i - NamedColor::DimBlack as usize) as i32
        }
        _ => COLOR_FG,
    }
}

#[cfg(test)]
pub mod test {
    use super::*;
    use alacritty_terminal::event::{Event, VoidListener};
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;
    use std::sync::{Arc, Mutex};

    /// Collects terminal events so tests can assert on them.
    #[derive(Clone, Default)]
    pub struct Events(pub Arc<Mutex<Vec<Event>>>);

    impl EventListener for Events {
        fn send_event(&self, event: Event) {
            self.0.lock().unwrap().push(event);
        }
    }

    /// Drives a `Term` with the same parser the session event loop uses, without a window or PTY.
    pub struct Harness<T: EventListener> {
        pub term: Term<T>,
        parser: Processor,
    }

    impl Harness<VoidListener> {
        pub fn new(cols: usize, rows: usize) -> Self {
            Self::with_listener(cols, rows, VoidListener)
        }
    }

    impl<T: EventListener> Harness<T> {
        pub fn with_listener(cols: usize, rows: usize, listener: T) -> Self {
            Self::with_config(cols, rows, Config::default(), listener)
        }

        pub fn with_config(cols: usize, rows: usize, config: Config, listener: T) -> Self {
            let term = Term::new(config, &Size { cols, rows }, listener);
            Self {
                term,
                parser: Processor::new(),
            }
        }

        pub fn feed(&mut self, bytes: &[u8]) -> &mut Self {
            self.parser.advance(&mut self.term, bytes);
            self
        }

        pub fn frame(&mut self) -> Screen {
            super::screen(&mut self.term, false)
        }
    }

    fn row(frame: &Screen, row: usize) -> &[Run] {
        frame
            .lines
            .iter()
            .find(|line| line.0 == row)
            .map(|line| line.1.as_slice())
            .unwrap_or(&[])
    }

    fn text(frame: &Screen, row_index: usize) -> String {
        row(frame, row_index)
            .iter()
            .map(|run| run.1.as_str())
            .collect()
    }

    #[test]
    fn output_is_cut_between_whole_characters() {
        assert_eq!(whole_chars(b""), 0);
        assert_eq!(whole_chars(b"abc"), 3);
        assert_eq!(whole_chars("été".as_bytes()), 5);
        assert_eq!(whole_chars(&"été".as_bytes()[..4]), 3);
        assert_eq!(whole_chars(&"a🎉".as_bytes()[..2]), 1);
        assert_eq!(whole_chars(&"a🎉".as_bytes()[..4]), 1);
        assert_eq!(whole_chars("a🎉".as_bytes()), 5);
        // Bytes that start no character go on: the parser shows them as they are.
        assert_eq!(whole_chars(b"a\x80\x80\x80"), 4);
        assert_eq!(whole_chars(b"a\xff"), 2);

        // Handed over whole, a character cut across two reads loses nothing after it.
        let bytes = "été à Noël".as_bytes();
        for cut in 1..bytes.len() {
            let mut h = Harness::new(20, 1);
            let whole = whole_chars(&bytes[..cut]);
            h.feed(&bytes[..whole]).feed(&bytes[whole..]);
            assert_eq!(text(&h.frame(), 0), "été à Noël", "cut at {cut}");
        }
    }

    #[test]
    fn same_bytes_produce_the_same_frame() {
        let bytes = b"hello \x1b[1;31mworld\x1b[0m\r\n\x1b[38;2;1;2;3mrgb\x1b[0m \xe4\xb8\xad!";
        let a = Harness::new(20, 4).feed(bytes).frame();
        let b = Harness::new(20, 4).feed(bytes).frame();
        assert_eq!(a, b);
    }

    #[test]
    fn first_frame_is_full_and_plain_text_uses_default_colors() {
        let frame = Harness::new(10, 3).feed(b"hi").frame();
        assert!(frame.full);
        assert_eq!(frame.lines.len(), 3);
        assert_eq!(
            row(&frame, 0),
            &[Run(0, "hi".into(), COLOR_FG, COLOR_BG, 0, COLOR_FG)]
        );
        assert!(row(&frame, 1).is_empty());
        assert_eq!(frame.cursor, Some(Cursor(0, 2, 0, false)));
    }

    #[test]
    fn colors_and_flags_are_encoded() {
        let frame = Harness::new(20, 2)
            .feed(b"\x1b[1;31mr\x1b[0m\x1b[38;5;200mi\x1b[0m\x1b[38;2;1;2;3mt\x1b[0m\x1b[4:3mu")
            .frame();
        let runs = row(&frame, 0);
        assert_eq!(
            runs[0],
            Run(0, "r".into(), 1, COLOR_BG, flag::BOLD, COLOR_FG)
        );
        assert_eq!(runs[1].2, 200);
        assert_eq!(runs[2].2, COLOR_RGB | 0x010203);
        assert_eq!(runs[3].4, flag::CURLY_UNDERLINE);
    }

    #[test]
    fn wide_characters_get_their_own_run() {
        let frame = Harness::new(10, 1).feed("a中b".as_bytes()).frame();
        assert_eq!(
            row(&frame, 0),
            &[
                Run(0, "a".into(), COLOR_FG, COLOR_BG, 0, COLOR_FG),
                Run(1, "中".into(), COLOR_FG, COLOR_BG, flag::WIDE, COLOR_FG),
                Run(3, "b".into(), COLOR_FG, COLOR_BG, 0, COLOR_FG),
            ]
        );
    }

    #[test]
    fn inner_blanks_are_kept_so_text_reads_like_the_line() {
        let frame = Harness::new(20, 1).feed(b"a   b   ").frame();
        assert_eq!(text(&frame, 0), "a   b");
    }

    #[test]
    fn later_frames_only_carry_damaged_rows() {
        let mut harness = Harness::new(10, 5);
        harness.feed(b"one").frame();
        let frame = harness.feed(b"\x1b[3;1Hthree").frame();
        assert!(!frame.full);
        let rows: Vec<usize> = frame.lines.iter().map(|line| line.0).collect();
        assert!(rows.contains(&2), "row 2 was written: {rows:?}");
        assert!(!rows.contains(&4), "row 4 was untouched: {rows:?}");
        assert_eq!(text(&frame, 2), "three");
    }

    #[test]
    fn cursor_position_shape_and_modes_follow_the_program() {
        let frame = Harness::new(10, 5)
            .feed(b"\x1b[3;5H\x1b[6 q\x1b[?1h\x1b[?2004h")
            .frame();
        assert_eq!(frame.cursor, Some(Cursor(2, 4, 2, false)));
        assert_eq!(frame.mode & mode::APP_CURSOR, mode::APP_CURSOR);
        assert_eq!(frame.mode & mode::BRACKETED_PASTE, mode::BRACKETED_PASTE);

        let frame = Harness::new(10, 5).feed(b"\x1b[?25l\x1b[?1049h").frame();
        assert_eq!(frame.cursor, None);
        assert_eq!(frame.mode & mode::ALT_SCREEN, mode::ALT_SCREEN);
    }

    #[test]
    fn osc_titles_become_title_events() {
        let events = Events::default();
        let mut harness = Harness::with_listener(10, 2, events.clone());
        harness.feed(b"\x1b]2;vim main.rs\x07\x1b]0;\x07");
        let titles: Vec<String> = events
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Event::Title(title) => Some(title.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["vim main.rs", ""]);
    }

    #[test]
    fn palette_answers_like_the_renderer_draws() {
        let rgb = |r, g, b| Rgb { r, g, b };
        let palette = Palette {
            fg: rgb(1, 1, 1),
            bg: rgb(2, 2, 2),
            cursor: rgb(3, 3, 3),
            ansi: std::array::from_fn(|n| rgb(n as u8, 0, 100)),
        };
        // The same values as `cssColor` in terminal-view.js.
        for (index, expected) in [
            (1, rgb(1, 0, 100)),
            (15, rgb(15, 0, 100)),
            (16, rgb(0, 0, 0)),
            (21, rgb(0, 0, 255)),
            (110, rgb(135, 175, 215)),
            (196, rgb(255, 0, 0)),
            (231, rgb(255, 255, 255)),
            (232, rgb(8, 8, 8)),
            (255, rgb(238, 238, 238)),
            (NamedColor::Foreground as usize, rgb(1, 1, 1)),
            (NamedColor::Background as usize, rgb(2, 2, 2)),
            (NamedColor::Cursor as usize, rgb(3, 3, 3)),
            (NamedColor::DimRed as usize, rgb(1, 0, 100)),
        ] {
            assert_eq!(palette.color(index), expected, "colour {index}");
        }
    }

    // Conformance (TERM-03 – TERM-08, ARC-08). These pin down the behaviour Twominal relies on,
    // whoever implements it.

    use alacritty_terminal::grid::Scroll;

    fn screen(harness: &mut Harness<impl EventListener>) -> Vec<String> {
        let frame = super::screen(&mut harness.term, true);
        (0..frame.rows).map(|r| text(&frame, r)).collect()
    }

    fn cursor(harness: &Harness<impl EventListener>) -> (i32, usize) {
        let point = harness.term.grid().cursor.point;
        (point.line.0, point.column.0)
    }

    #[test]
    fn cursor_addressing() {
        let mut h = Harness::new(10, 5);
        h.feed(b"\x1b[3;5HX\x1b[AY\x1b[2BZ\x1b[3D\x1b[1CW");
        assert_eq!(screen(&mut h)[1..4], ["     Y", "    X", "     WZ"]);
        assert_eq!(cursor(&h), (3, 6));
    }

    #[test]
    fn scrolling_regions() {
        let mut h = Harness::new(10, 5);
        h.feed(b"1\r\n2\r\n3\r\n4\r\n5\x1b[2;4r\x1b[4;1H\n");
        assert_eq!(screen(&mut h), ["1", "3", "4", "", "5"]);
        h.feed(b"\x1b[2;1H\x1bM");
        assert_eq!(screen(&mut h), ["1", "", "3", "4", "5"]);
    }

    #[test]
    fn insert_delete_and_erase() {
        let mut h = Harness::new(10, 4);
        h.feed(b"abcdef\x1b[1;2H\x1b[2@");
        assert_eq!(screen(&mut h)[0], "a  bcdef");
        h.feed(b"\x1b[P");
        assert_eq!(screen(&mut h)[0], "a bcdef");
        h.feed(b"\x1b[3X");
        assert_eq!(screen(&mut h)[0], "a   def");
        h.feed(b"\x1b[K");
        assert_eq!(screen(&mut h)[0], "a");

        let mut h = Harness::new(10, 4);
        h.feed(b"1\r\n2\r\n3\x1b[2;1H\x1b[L");
        assert_eq!(screen(&mut h), ["1", "", "2", "3"]);
        h.feed(b"\x1b[M");
        assert_eq!(screen(&mut h), ["1", "2", "3", ""]);
        h.feed(b"\x1b[2J");
        assert_eq!(screen(&mut h), ["", "", "", ""]);
    }

    #[test]
    fn alternate_screen_saves_and_restores_the_main_screen() {
        let mut h = Harness::new(10, 3);
        h.feed(b"main\x1b[?1049h");
        assert_eq!(screen(&mut h), ["", "", ""]);
        assert_ne!(h.frame().mode & mode::ALT_SCREEN, 0);
        h.feed(b"\x1b[2;2Halt\x1b[?1049l");
        assert_eq!(screen(&mut h), ["main", "", ""]);
        assert_eq!(cursor(&h), (0, 4));
        assert_eq!(h.frame().mode & mode::ALT_SCREEN, 0);
    }

    #[test]
    fn mouse_focus_and_paste_modes_are_reported() {
        let mut h = Harness::new(10, 2);
        let modes = h.frame().mode;
        assert_eq!(modes & (mode::MOUSE_CLICK | mode::FOCUS_IN_OUT), 0);
        assert_ne!(modes & mode::ALTERNATE_SCROLL, 0, "on by default");
        assert_eq!(focus_report(&h.term, true), None);

        h.feed(b"\x1b[?1000h\x1b[?1006h\x1b[?1004h\x1b[?2004h");
        let modes = h.frame().mode;
        for bit in [
            mode::MOUSE_CLICK,
            mode::SGR_MOUSE,
            mode::FOCUS_IN_OUT,
            mode::BRACKETED_PASTE,
        ] {
            assert_ne!(modes & bit, 0, "{bit:#x}");
        }
        assert_eq!(focus_report(&h.term, true), Some(&b"\x1b[I"[..]));
        assert_eq!(focus_report(&h.term, false), Some(&b"\x1b[O"[..]));

        h.feed(b"\x1b[?1002h\x1b[?1005h");
        assert_ne!(h.frame().mode & (mode::MOUSE_DRAG | mode::UTF8_MOUSE), 0);
        h.feed(b"\x1b[?1003h");
        assert_ne!(h.frame().mode & mode::MOUSE_MOTION, 0);
        h.feed(b"\x1b[?1003l\x1b[?1002l\x1b[?1000l");
        assert_eq!(
            h.frame().mode & (mode::MOUSE_CLICK | mode::MOUSE_DRAG | mode::MOUSE_MOTION),
            0
        );
    }

    #[test]
    fn cursor_shape_and_blink_requests() {
        let mut h = Harness::new(10, 2);
        for (request, shape, blink) in [
            (&b"\x1b[1 q"[..], 0, true),
            (b"\x1b[2 q", 0, false),
            (b"\x1b[3 q", 1, true),
            (b"\x1b[4 q", 1, false),
            (b"\x1b[5 q", 2, true),
            (b"\x1b[6 q", 2, false),
        ] {
            let frame = h.feed(request).frame();
            let cursor = frame.cursor.unwrap();
            assert_eq!((cursor.2, cursor.3), (shape, blink), "{request:?}");
        }
    }

    fn rendition_after(bytes: &[u8]) -> String {
        let mut h = Harness::new(10, 2);
        h.feed(bytes);
        String::from_utf8(setting_report(&h.term, b"m")).unwrap()
    }

    #[test]
    fn the_rendition_is_reported_as_neovim_checks_it() {
        // Neovim's checks for curly underlines and true colour.
        assert_eq!(rendition_after(b"\x1b[0m\x1b[4:3m"), "\x1bP1$r0;4:3m\x1b\\");
        assert_eq!(
            rendition_after(b"\x1b[0m\x1b[48;2;1;2;3m"),
            "\x1bP1$r0;48:2::1:2:3m\x1b\\"
        );
        assert_eq!(rendition_after(b""), "\x1bP1$r0m\x1b\\");
    }

    #[test]
    fn every_attribute_and_colour_is_reported() {
        assert_eq!(
            rendition_after(b"\x1b[1;2;3;7;8;9;31;102m\x1b[4:2m\x1b[58:2::4:5:6m"),
            "\x1bP1$r0;1;2;3;4:2;7;8;9;31;102;58:2::4:5:6m\x1b\\"
        );
        assert_eq!(
            rendition_after(b"\x1b[4;38;5;200;48:5:3;58;5;9m"),
            "\x1bP1$r0;4;38:5:200;48:5:3;58:5:9m\x1b\\"
        );
        assert_eq!(
            rendition_after(b"\x1b[4:4;97m\x1b[4:5;39;49m"),
            "\x1bP1$r0;4:5m\x1b\\"
        );
    }

    #[test]
    fn the_cursor_style_is_reported_and_other_settings_are_not_valid() {
        let mut h = Harness::with_config(
            10,
            2,
            alacritty_terminal::term::Config {
                default_cursor_style: CursorStyle {
                    shape: CursorShape::Block,
                    blinking: true,
                },
                ..Default::default()
            },
            VoidListener,
        );
        assert_eq!(setting_report(&h.term, b" q"), b"\x1bP1$r1 q\x1b\\");
        for (request, param) in [(&b"\x1b[6 q"[..], 6), (b"\x1b[3 q", 3), (b"\x1b[2 q", 2)] {
            h.feed(request);
            let report = format!("\x1bP1$r{param} q\x1b\\");
            assert_eq!(
                setting_report(&h.term, b" q"),
                report.as_bytes(),
                "{request:?}"
            );
        }
        for setting in [&b"r"[..], b"\"p", b"", b"mm"] {
            assert_eq!(setting_report(&h.term, setting), b"\x1bP0$r\x1b\\");
        }
    }

    #[test]
    fn synchronized_updates_show_all_at_once() {
        let mut h = Harness::new(10, 2);
        h.feed(b"\x1b[?2026hhidden");
        assert_eq!(screen(&mut h)[0], "");
        h.feed(b"\x1b[?2026l");
        assert_eq!(screen(&mut h)[0], "hidden");
    }

    #[test]
    fn text_attributes() {
        let frame = Harness::new(20, 1)
            .feed(b"\x1b[2mD\x1b[0m\x1b[3mI\x1b[0m\x1b[7mR\x1b[0m\x1b[9mS\x1b[0m\x1b[1mB\x1b[0m")
            .frame();
        let flags: Vec<u16> = row(&frame, 0).iter().map(|run| run.4).collect();
        assert_eq!(
            flags,
            [
                flag::DIM,
                flag::ITALIC,
                flag::INVERSE,
                flag::STRIKEOUT,
                flag::BOLD
            ]
        );

        let frame = Harness::new(20, 1)
            .feed(b"\x1b[4:1ma\x1b[4:2mb\x1b[4:3mc\x1b[4:4md\x1b[4:5me\x1b[24m")
            .frame();
        let flags: Vec<u16> = row(&frame, 0).iter().map(|run| run.4).collect();
        assert_eq!(
            flags,
            [
                flag::UNDERLINE,
                flag::DOUBLE_UNDERLINE,
                flag::CURLY_UNDERLINE,
                flag::DOTTED_UNDERLINE,
                flag::DASHED_UNDERLINE
            ]
        );

        let frame = Harness::new(20, 1)
            .feed(b"\x1b[4:3;58:2::255:0:0mx\x1b[58;5;196my\x1b[59mz")
            .frame();
        let colors: Vec<i32> = row(&frame, 0).iter().map(|run| run.5).collect();
        assert_eq!(colors, [COLOR_RGB | 0xff0000, 196, COLOR_FG]);
    }

    #[test]
    fn sixteen_256_and_true_colors() {
        let frame = Harness::new(20, 1)
            .feed(b"\x1b[31ma\x1b[91mb\x1b[38;5;123mc\x1b[48;5;232md\x1b[0m\x1b[38;2;10;20;30me")
            .frame();
        let colors: Vec<(i32, i32)> = row(&frame, 0).iter().map(|run| (run.2, run.3)).collect();
        assert_eq!(
            colors,
            [
                (1, COLOR_BG),
                (9, COLOR_BG),
                (123, COLOR_BG),
                (123, 232),
                (COLOR_RGB | 0x0a141e, COLOR_BG)
            ]
        );
    }

    #[test]
    fn unicode_occupies_the_right_cells_and_keeps_the_cursor_aligned() {
        let mut h = Harness::new(20, 1);
        h.feed("e\u{301}x".as_bytes());
        assert_eq!(cursor(&h), (0, 2), "a combining mark takes no cell");
        let frame = h.frame();
        assert_eq!(row(&frame, 0)[0].1, "e\u{301}");
        assert_eq!(row(&frame, 0)[1].0, 1);

        let mut h = Harness::new(20, 1);
        h.feed("中\u{1f600}|".as_bytes());
        assert_eq!(cursor(&h), (0, 5), "wide characters take two cells");

        // A ZWJ sequence takes the cells that `wcwidth` gives each of its parts, as shells count
        // them, so the cursor stays where the shell expects it.
        let mut h = Harness::new(20, 1);
        h.feed("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}|".as_bytes());
        assert_eq!(cursor(&h), (0, 7));
        assert_eq!(
            text(&h.frame(), 0),
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}|"
        );
    }

    #[test]
    fn characters_from_fallback_fonts_are_placed_one_by_one() {
        let frame = Harness::new(20, 1).feed("ab→cd ──│é".as_bytes()).frame();
        let runs: Vec<(usize, &str)> = row(&frame, 0)
            .iter()
            .map(|run| (run.0, run.1.as_str()))
            .collect();
        assert_eq!(runs, [(0, "ab"), (2, "→"), (3, "cd ──│"), (9, "é")]);
    }

    #[test]
    fn ligatures_can_form_only_within_one_style() {
        // Each run is drawn on its own, so a font can join characters only inside a run (FNT-07).
        let frame = Harness::new(20, 1).feed(b"!= [31m![32m=[0m").frame();
        let runs: Vec<(usize, &str)> = row(&frame, 0)
            .iter()
            .map(|run| (run.0, run.1.as_str()))
            .collect();
        assert_eq!(runs, [(0, "!= "), (3, "!"), (4, "=")]);
    }

    #[test]
    fn resizing_reflows_wrapped_lines() {
        let mut h = Harness::new(10, 4);
        h.feed(b"abcdefghijkl\r\nnext");
        assert_eq!(screen(&mut h)[..3], ["abcdefghij", "kl", "next"]);
        h.term.resize(Size { cols: 20, rows: 4 });
        assert_eq!(screen(&mut h)[..2], ["abcdefghijkl", "next"]);
        h.term.resize(Size { cols: 5, rows: 4 });
        assert_eq!(
            screen(&mut h)[..2],
            ["kl", "next"],
            "the rest went into scrollback"
        );
        select::select_all(&mut h.term);
        assert_eq!(select::text(&h.term).as_deref(), Some("abcdefghijkl\nnext"));
    }

    #[test]
    fn scrollback_keeps_the_configured_number_of_lines() {
        let config = alacritty_terminal::term::Config {
            scrolling_history: 3,
            ..Config::default()
        };
        let mut h = Harness::with_config(10, 2, config, VoidListener);
        for n in 0..10 {
            h.feed(format!("{n}\r\n").as_bytes());
        }
        assert_eq!(h.term.grid().history_size(), 3);
    }

    #[test]
    fn frames_carry_the_lines_just_outside_the_view() {
        let runs_text = |runs: &Option<Vec<Run>>| {
            runs.as_ref()
                .map(|runs| runs.iter().map(|run| run.1.as_str()).collect::<String>())
        };
        let mut h = Harness::new(10, 3);
        h.feed(b"0\r\n1");
        let frame = h.frame();
        assert_eq!((frame.above, frame.below), (None, None), "no history yet");

        // Lines 0 to 9 and an empty last line: the screen shows 8, 9 and the empty line.
        h.feed(b"\r\n");
        for n in 2..10 {
            h.feed(format!("{n}\r\n").as_bytes());
        }
        let frame = h.frame();
        assert_eq!(runs_text(&frame.above).as_deref(), Some("7"));
        assert_eq!(frame.below, None, "nothing below the bottom");

        h.term.scroll_display(Scroll::Delta(2));
        let frame = h.frame();
        assert_eq!(text(&frame, 0), "6");
        assert_eq!(runs_text(&frame.above).as_deref(), Some("5"));
        assert_eq!(runs_text(&frame.below).as_deref(), Some("9"));

        h.term.scroll_display(Scroll::Top);
        let frame = h.frame();
        assert_eq!(text(&frame, 0), "0");
        assert_eq!(frame.above, None, "nothing above the oldest line");
        assert_eq!(runs_text(&frame.below).as_deref(), Some("3"));
    }

    #[test]
    fn a_view_scrolled_back_past_the_cursor_has_none() {
        // The page lays out the command line from the cursor: one far below the view moved the
        // grid that far up, out of sight, as when Find scrolled to a match in a long scrollback.
        let mut h = Harness::new(10, 3);
        for n in 0..10 {
            h.feed(format!("{n}\r\n").as_bytes());
        }
        assert_eq!(h.frame().cursor.map(|cursor| cursor.0), Some(2));
        h.term.scroll_display(Scroll::Delta(1));
        assert_eq!(h.frame().cursor, None, "a row below the view");
        h.term.scroll_display(Scroll::Delta(5));
        assert_eq!(h.frame().cursor, None);
        h.term.scroll_display(Scroll::Bottom);
        assert_eq!(h.frame().cursor.map(|cursor| cursor.0), Some(2));
    }

    #[test]
    fn output_does_not_move_a_view_scrolled_back() {
        let mut h = Harness::new(10, 3);
        for n in 0..10 {
            h.feed(format!("{n}\r\n").as_bytes());
        }
        h.term.scroll_display(Scroll::Delta(2));
        let before = screen(&mut h);
        h.feed(b"more\r\nand more\r\n");
        assert_eq!(screen(&mut h), before);
        assert_eq!(h.term.grid().display_offset(), 4);
    }

    /// PERF-05: the Terminal Core's part of printing 1,000,000 lines of 80 characters, fed as the
    /// session's event loop reads them and drawn as often: a frame after every read, serialised
    /// as the page receives it. The whole run has 5 s, the pseudo-terminal and the page included.
    #[test]
    #[ignore = "performance: cargo test --release -- --ignored perf_"]
    fn perf_a_million_lines_parse_and_frame() {
        use crate::perf::bench::report_once;
        use std::time::{Duration, Instant};

        const LINES: usize = 1_000_000;
        let config = Config {
            scrolling_history: 10_000,
            ..Config::default()
        };
        let mut h = Harness::with_config(80, 24, config, VoidListener);
        let line = [&[b'x'; 80][..], b"\r\n"].concat();
        // As many whole lines as one read of the event loop takes.
        let per_read = 64 * 1024 / line.len();
        let read = line.repeat(per_read);
        let started = Instant::now();
        let (mut printed, mut frames, mut json) = (0, 0, 0);
        while printed < LINES {
            let lines = per_read.min(LINES - printed);
            h.feed(&read[..lines * line.len()]);
            printed += lines;
            json += serde_json::to_string(&h.frame()).unwrap().len();
            frames += 1;
        }
        let took = started.elapsed();
        report_once(
            &format!("1,000,000 lines parsed and framed ({frames} frames, {json} bytes of JSON)"),
            took,
        );
        assert!(took < Duration::from_millis(2_500), "{took:?}");
    }
}
