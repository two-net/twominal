//! Feeds a terminal arbitrary program output as a session does, and acts on it as the user might
//! between reads (REL-01). This is what fuzzing drives, both from `cargo test` and from
//! cargo-fuzz (`src-tauri/fuzz`): whatever the bytes, it must never panic or hang.
//!
//! The bytes are a script. Most of it is output, which passes the session's own filters on its
//! way to the parser, with the queries they find answered; the rest picks what to do between
//! reads: resize, draw a frame, select and copy, look for a link, use copy mode, Find and
//! scroll. Each locks the terminal as the session's worker does, with the same repairs first.

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::Processor;
use alacritty_terminal::Term;

use crate::app::copy_mode::{CopyCommand, CopyMode, Follow, Motion, Outcome, Page};
use crate::session::{term_config, Filters};
use crate::session::shell::markers::Marker;
use crate::session::shell::prompt::PromptTracker;
use crate::term_core::keyboard::KeyboardModes;
use crate::term_core::queries::{self, Request};
use crate::term_core::select::{self, SelectionKind};
use crate::term_core::{self, find, links, repair, Size, Span};

/// The scrollback the terminal keeps: small, so it fills.
const SCROLLBACK: usize = 200;
/// The token of a shell with integration, which its prompt markers carry.
pub const TOKEN: &str = "f00d";

/// Runs the script in `data`.
pub fn run(data: &[u8]) {
    let mut script = Script { data, pos: 0 };
    let integrated = script.byte() & 1 == 1;
    let size = Size {
        cols: term_core::MIN_COLUMNS + script.byte() as usize % 120,
        rows: 1 + script.byte() as usize % 40,
    };
    let mut fuzzed = Fuzzed {
        term: Term::new(term_config(SCROLLBACK, true), &size, VoidListener),
        parser: Processor::new(),
        filters: Filters::new(integrated.then_some(TOKEN)),
        tracker: PromptTracker::new(integrated, false),
        keyboard: KeyboardModes::default(),
        copy: None,
        restore_history: false,
        find: None,
    };
    while !script.done() {
        let op = script.byte();
        match op % 16 {
            0..=8 => {
                let len = 1 + usize::from(script.byte()) * (1 + usize::from((op >> 4) & 7));
                let chunk = script.take(len);
                fuzzed.output(chunk);
                // The worker draws after output, while its tab shows.
                if op & 0x80 != 0 {
                    fuzzed.frame(false);
                }
            }
            9 => {
                let cols = term_core::MIN_COLUMNS + usize::from(script.byte()) % 299;
                let rows = 1 + usize::from(script.byte()) % 100;
                fuzzed.resize(Size { cols, rows });
            }
            10 => fuzzed.frame(op & 0x10 != 0),
            11 => {
                let kind = match script.byte() % 4 {
                    0 => SelectionKind::Chars,
                    1 => SelectionKind::Word,
                    2 => SelectionKind::Line,
                    _ => SelectionKind::Block,
                };
                let from = (script.byte(), script.byte());
                let to = (script.byte(), script.byte());
                fuzzed.select(kind, from, to, op & 0x10 != 0);
            }
            12 => fuzzed.link((script.byte(), script.byte())),
            13 => {
                let command = copy_command(&mut script);
                fuzzed.copy_mode(command);
            }
            14 => {
                let len = usize::from(script.byte() % 6);
                let query = String::from_utf8_lossy(script.take(len)).into_owned();
                fuzzed.find(&query, op & 0x10 != 0, script.byte());
            }
            _ => {
                let scroll = match script.byte() % 5 {
                    0 => Scroll::Top,
                    1 => Scroll::Bottom,
                    2 => Scroll::PageUp,
                    3 => Scroll::PageDown,
                    _ => Scroll::Delta(i32::from(script.byte()) - 128),
                };
                fuzzed.scroll(scroll);
            }
        }
    }
    // A last frame, of all of it.
    fuzzed.frame(true);
}

/// The bytes of a script, read in order, and zeroes once they run out.
struct Script<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Script<'a> {
    fn done(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn byte(&mut self) -> u8 {
        let byte = self.data.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        byte
    }

    fn take(&mut self, len: usize) -> &'a [u8] {
        let start = self.pos.min(self.data.len());
        let end = (start + len).min(self.data.len());
        self.pos = end;
        &self.data[start..end]
    }
}

/// A copy mode command, as the script picks it.
fn copy_command(script: &mut Script<'_>) -> CopyCommand {
    let count = u32::from(script.byte() % 4);
    let motion = |script: &mut Script<'_>| match script.byte() % 22 {
        0 => Motion::Left,
        1 => Motion::Right,
        2 => Motion::Up,
        3 => Motion::Down,
        4 => Motion::Word { big: false },
        5 => Motion::Back { big: true },
        6 => Motion::End { big: false },
        7 => Motion::LineStart,
        8 => Motion::FirstNonBlank,
        9 => Motion::LineEnd,
        10 => Motion::Find {
            target: char::from(script.byte()).to_string(),
            back: script.byte() & 1 == 1,
            till: script.byte() & 1 == 1,
        },
        11 => Motion::RepeatFind { reverse: false },
        12 => Motion::Bracket,
        13 => Motion::Top,
        14 => Motion::Bottom,
        15 => Motion::ScreenTop,
        16 => Motion::ScreenMiddle,
        17 => Motion::PromptBack,
        18 => Motion::PromptForward,
        19 => Motion::SearchNext { reverse: true },
        20 => Motion::Line,
        _ => Motion::Cell {
            row: usize::from(script.byte()),
            col: usize::from(script.byte()),
        },
    };
    match script.byte() % 10 {
        0 => CopyCommand::Enter {
            seq: u32::from(script.byte()),
        },
        1 => CopyCommand::Leave,
        2 => CopyCommand::Scroll {
            page: [Page::HalfUp, Page::HalfDown, Page::Up, Page::Down]
                [usize::from(script.byte() % 4)],
            count,
        },
        3 => CopyCommand::Visual {
            kind: [
                SelectionKind::Chars,
                SelectionKind::Line,
                SelectionKind::Block,
            ][usize::from(script.byte() % 3)],
        },
        4 => CopyCommand::Yank {
            motion: (script.byte() & 1 == 1).then(|| motion(script)),
            count,
        },
        5 => {
            let len = usize::from(script.byte() % 6);
            CopyCommand::Search {
                pattern: String::from_utf8_lossy(script.take(len)).into_owned(),
                backward: script.byte() & 1 == 1,
                count,
            }
        }
        6 => CopyCommand::Open {
            confirm: script.byte() & 1 == 1,
        },
        _ => CopyCommand::Move {
            motion: motion(script),
            count,
        },
    }
}

/// A terminal and what a session keeps beside it.
struct Fuzzed {
    term: Term<VoidListener>,
    parser: Processor,
    filters: Filters,
    tracker: PromptTracker,
    keyboard: KeyboardModes,
    copy: Option<CopyMode>,
    restore_history: bool,
    find: Option<(RegexSearch, find::Count)>,
}

impl Fuzzed {
    /// The terminal, as the worker locks it: the screen repaired, and the whole grid too when
    /// the lock reads the scrollback.
    fn lock(&mut self, whole: bool) -> &mut Term<VoidListener> {
        repair::screen(&mut self.term);
        if whole {
            repair::all(&mut self.term);
        }
        &mut self.term
    }

    /// Output as the event loop's thread reads it: filtered, parsed, and the queries the filters
    /// found answered, those that read the terminal before the output after them is parsed.
    fn output(&mut self, mut input: &[u8]) {
        let (mut out, mut requests, mut found) = (Vec::new(), Vec::new(), Vec::new());
        loop {
            out.clear();
            let took = self
                .filters
                .filter(input, &mut out, &mut requests, &mut found);
            self.parser.advance(&mut self.term, &out);
            for request in requests.drain(..) {
                self.answer(request);
            }
            for marker in found.drain(..) {
                if !matches!(
                    marker,
                    Marker::Path(_) | Marker::Names(_) | Marker::Editor(_)
                ) {
                    self.tracker.marker(marker, || true);
                }
            }
            if took >= input.len() {
                break;
            }
            input = &input[took..];
        }
        // The worker's turn after output.
        repair::trim_marks(self.lock(false));
        self.follow_copy();
    }

    fn answer(&mut self, request: Request) {
        match request {
            Request::SchemeQuery => drop(queries::scheme_report(true)),
            Request::SchemeModeQuery => drop(queries::mode_report(false)),
            Request::Subscribe(_) => {}
            Request::AltScreen(on) => self.keyboard.screen(on),
            Request::Reset => self.keyboard.reset(),
            Request::KeyboardQuery => drop(self.keyboard.report()),
            Request::KeyboardPush(flags) => self.keyboard.push(flags),
            Request::KeyboardPop(count) => self.keyboard.pop(count),
            Request::KeyboardSet(flags, how) => self.keyboard.set(flags, how),
            Request::Setting(setting) => {
                let term = self.lock(false);
                drop(term_core::setting_report(term, &setting));
            }
            Request::Capabilities(names) => {
                for name in names {
                    drop(queries::capability_report(&name, true));
                }
            }
        }
    }

    /// Copy mode keeps to its text as output comes, and ends when the screen switches.
    fn follow_copy(&mut self) {
        if self.restore_history && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.term.grid_mut().update_history(SCROLLBACK);
            self.restore_history = false;
        }
        let Some(copy) = &mut self.copy else { return };
        repair::all(&mut self.term);
        if let Follow::Leave = copy.follow(&mut self.term) {
            self.leave_copy();
        }
    }

    fn leave_copy(&mut self) {
        if let Some(copy) = self.copy.take() {
            self.restore_history |= copy.leave(&mut self.term);
        }
    }

    fn resize(&mut self, size: Size) {
        self.follow_copy();
        self.lock(true);
        let cell = self.copy.as_ref().map(|copy| copy.view_cell(&self.term));
        self.term.resize(size);
        // Narrowing can move a wide character's spacer to the start of a line.
        repair::all(&mut self.term);
        if let (Some(copy), Some(cell)) = (&mut self.copy, cell) {
            copy.resized(&mut self.term, cell);
        }
    }

    fn frame(&mut self, full: bool) {
        self.follow_copy();
        let whole = self.find.is_some()
            || self.copy.is_some()
            || self.term.selection.is_some()
            || self.term.grid().display_offset() > 0;
        self.lock(whole);
        let frame = term_core::screen(&mut self.term, full);
        drop(frame);
        if let Some((regex, _)) = &mut self.find {
            for found in find::visible_matches(&self.term, regex) {
                let _ = Span::in_view(&self.term, *found.start(), *found.end(), false);
            }
        }
        if let Some(copy) = &mut self.copy {
            drop(copy.status(&self.term));
            drop(copy.matches(&self.term));
        }
    }

    fn select(&mut self, kind: SelectionKind, from: (u8, u8), to: (u8, u8), all: bool) {
        self.leave_copy();
        let (rows, cols) = (self.term.screen_lines(), self.term.columns());
        let cell = |(row, col): (u8, u8)| (usize::from(row) % rows, usize::from(col) % cols);
        let term = self.lock(true);
        if all {
            select::select_all(term);
        } else {
            let ((row, col), (to_row, to_col)) = (cell(from), cell(to));
            select::start(term, kind, row, col, from.0 & 1 == 1);
            select::extend(term, to_row, to_col, to.0 & 1 == 1);
        }
        drop(select::text(term));
    }

    fn link(&mut self, (row, col): (u8, u8)) {
        let (rows, cols) = (self.term.screen_lines(), self.term.columns());
        let term = self.lock(true);
        let point = select::grid_point(term, usize::from(row) % rows, usize::from(col) % cols);
        let found = links::hyperlink_at(term, point).or_else(|| links::token_at(term, point));
        if let Some(found) = found {
            let _ = Span::in_view(term, found.start, found.end, false);
            drop(links::classify(&found.text));
        }
    }

    fn copy_mode(&mut self, command: CopyCommand) {
        self.follow_copy();
        self.lock(true);
        if let CopyCommand::Enter { seq } = command {
            self.leave_copy();
            self.find = None;
            self.copy = Some(CopyMode::enter(&mut self.term, seq, SCROLLBACK));
            return;
        }
        let Some(copy) = &mut self.copy else { return };
        match copy.apply(&mut self.term, command) {
            Outcome::Leave | Outcome::Yank(_) | Outcome::Open(_) => self.leave_copy(),
            Outcome::Stay | Outcome::Found { .. } => {}
        }
    }

    /// Find: counts every match, a chunk at a time, then steps to one.
    fn find(&mut self, query: &str, case_sensitive: bool, step: u8) {
        self.leave_copy();
        let Some(mut regex) = find::regex(query, case_sensitive) else {
            self.find = None;
            return;
        };
        let term = self.lock(true);
        let mut count = find::Count::new(term);
        while !count.done() {
            count.step(term, &mut regex);
        }
        let (matches, _) = count.finish();
        if !matches.is_empty() {
            let found = &matches[usize::from(step) % matches.len()];
            term.scroll_to_point(*found.start());
        }
        self.find = Some((regex, find::Count::new(term)));
    }

    fn scroll(&mut self, scroll: Scroll) {
        self.follow_copy();
        let term = self.lock(true);
        term.scroll_display(scroll);
        if let Some(copy) = &mut self.copy {
            copy.scrolled(&mut self.term);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A random number generator that needs no crate: xorshift, as `shell::words` tests use.
    pub(crate) struct Rng(u64);

    impl Rng {
        pub(crate) fn new(seed: u64) -> Self {
            Self(seed | 1)
        }

        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
            &items[self.below(items.len())]
        }
    }

    /// A random parameter for a control sequence: small, large, empty or odd.
    fn param(rng: &mut Rng) -> String {
        match rng.below(6) {
            0 => String::new(),
            1 => "0".into(),
            2 => rng.below(10).to_string(),
            3 => rng.below(300).to_string(),
            4 => (u32::MAX as u64 + rng.below(5) as u64).to_string(),
            _ => format!("{}:{}", rng.below(6), rng.below(300)),
        }
    }

    /// A piece of output: mostly escape sequences, as programs send, and as they never should.
    fn piece(rng: &mut Rng, out: &mut Vec<u8>) {
        let esc = |out: &mut Vec<u8>| out.push(0x1b);
        match rng.below(22) {
            0..=3 => {
                // CSI with random parameters, ending in one of the finals that edit the grid.
                esc(out);
                out.push(b'[');
                if rng.below(3) == 0 {
                    out.push(*rng.pick(b"?>=<"));
                }
                let params: Vec<String> = (0..rng.below(4)).map(|_| param(rng)).collect();
                out.extend_from_slice(params.join(";").as_bytes());
                if rng.below(8) == 0 {
                    out.push(*rng.pick(b" $\"!"));
                }
                out.push(*rng.pick(b"PX@KJrLMhlHABCDGdfmSTuZIEFtnqcs`ab"));
            }
            4..=5 => {
                // OSC, sometimes with controls or high bytes between ESC and `]`, sometimes
                // unended or long.
                esc(out);
                if rng.below(4) == 0 {
                    out.push(*rng.pick(b"\x00\x07\x0a\x7f\x80\xff\x1b"));
                }
                out.push(b']');
                let number = rng.pick(&[
                    "0", "1", "2", "4", "7", "8", "10", "11", "52", "133", "1337", "",
                ]);
                out.extend_from_slice(number.as_bytes());
                out.push(b';');
                let len = match rng.below(10) {
                    0 => 5_000,
                    _ => rng.below(40),
                };
                for _ in 0..len {
                    out.push(*rng.pick(b"abc;=:/?.x0\xc3\xa9\x1b"));
                }
                const ENDS: [&[u8]; 4] = [b"\x07", b"\x1b\\", b"\x18", b"\x1a"];
                if rng.below(5) != 0 {
                    out.extend_from_slice(rng.pick(&ENDS));
                }
            }
            6 => {
                // OSC 8 hyperlinks around text.
                out.extend_from_slice(b"\x1b]8;;https://example.com/a\x1b\\link\x1b]8;;\x1b\\");
            }
            7 => {
                // Our prompt markers, whole or broken.
                let marker = rng.pick(&["A", "B", "C", "D;0", "D", "P;/bin", "R", "E;vim", "N"]);
                out.extend_from_slice(format!("\x1b]133;{TOKEN};{marker}").as_bytes());
                if rng.below(4) != 0 {
                    out.push(0x07);
                }
            }
            8 => {
                // DECRQSS and XTGETTCAP.
                let query = rng.pick(&[
                    "$qm",
                    "$qr",
                    "$q\"q",
                    "$q q",
                    "+q544e",
                    "+q436f;524742",
                    "$q",
                ]);
                out.extend_from_slice(format!("\x1bP{query}").as_bytes());
                if rng.below(4) != 0 {
                    out.extend_from_slice(b"\x1b\\");
                }
            }
            9..=11 => {
                // Wide characters, and characters with combining marks.
                let text = rng.pick(&[
                    "中",
                    "文字",
                    "🎉",
                    "é",
                    "e\u{301}\u{302}\u{303}",
                    "\u{301}",
                    "\u{200b}",
                    "a\u{fe0f}",
                    "\u{1f1fa}\u{1f1f8}",
                ]);
                for _ in 0..1 + rng.below(30) {
                    out.extend_from_slice(text.as_bytes());
                }
            }
            17..=18 => {
                // Edits within a line, which move cells without keeping wide characters whole.
                const EDITS: [&str; 14] = [
                    "\r",
                    "\x08",
                    "\x1b[H",
                    "\x1b[G",
                    "\x1b[2G",
                    "\x1b[P",
                    "\x1b[2P",
                    "\x1b[@",
                    "\x1b[X",
                    "\x1b[K",
                    "\x1b[1K",
                    "\x1b[2;1H",
                    "\x1b[3L",
                    "\x1b[M",
                ];
                for _ in 0..1 + rng.below(4) {
                    out.extend_from_slice(rng.pick(&EDITS).as_bytes());
                }
            }
            12 => {
                // Invalid or cut UTF-8.
                const CUT: [&[u8]; 6] = [
                    b"\xff",
                    b"\xe4\xb8",
                    b"\xc3",
                    b"\xf0\x9f\x8e",
                    b"\xed\xa0\x80",
                    b"\x80\x80",
                ];
                out.extend_from_slice(rng.pick(&CUT));
            }
            13..=14 => {
                // C0 and C1 controls.
                for _ in 0..1 + rng.below(4) {
                    out.push(*rng.pick(b"\x00\x05\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f\x18\x1a\x1b\x7f\x84\x85\x8d\x90\x9b\x9c\x9d"));
                }
            }
            15 => {
                // Screens, modes and resets.
                let text = rng.pick(&[
                    "\x1b[?1049h",
                    "\x1b[?1049l",
                    "\x1b[?47h",
                    "\x1bc",
                    "\x1b[?2026h",
                    "\x1b[?2026l",
                    "\x1b[4h",
                    "\x1b[4l",
                    "\x1b[?7l",
                    "\x1b[?7h",
                    "\x1b[?6h",
                    "\x1b#8",
                    "\x1b(0",
                    "\x1b(B",
                    "\x1b7",
                    "\x1b8",
                ]);
                out.extend_from_slice(text.as_bytes());
            }
            16 => {
                // Lines of text.
                for _ in 0..rng.below(5) {
                    out.extend_from_slice(b"hello world /tmp/x https://example.com\r\n");
                }
            }
            _ => {
                // Raw bytes.
                for _ in 0..rng.below(16) {
                    out.push(rng.next() as u8);
                }
            }
        }
    }

    /// A script of output and actions, as `run` takes it.
    pub(crate) fn script(rng: &mut Rng) -> Vec<u8> {
        let mut data = vec![rng.next() as u8, rng.next() as u8, rng.next() as u8];
        for _ in 0..1 + rng.below(30) {
            if rng.below(4) != 0 {
                let mut out = Vec::new();
                for _ in 0..1 + rng.below(12) {
                    piece(rng, &mut out);
                }
                // As several reads, at most 255 × 8 bytes each, most of them drawn.
                for chunk in out.chunks(255 * 8) {
                    let scale = (chunk.len() - 1) / 255;
                    let drawn = if rng.below(4) != 0 { 0x80 } else { 0 };
                    data.push(drawn | ((scale as u8) << 4) | rng.below(9) as u8);
                    data.push(((chunk.len() - 1) / (scale + 1)) as u8);
                    let len = 1 + (chunk.len() - 1) / (scale + 1) * (scale + 1);
                    data.extend_from_slice(&chunk[..len.min(chunk.len())]);
                }
            } else {
                // An action, with its own bytes.
                data.push((9 + rng.below(7) as u8) | ((rng.below(2) as u8) << 4));
                for _ in 0..8 {
                    data.push(rng.next() as u8);
                }
            }
        }
        data
    }

    /// Runs the script of each seed on a thread of its own, failing with the seed on a panic,
    /// or on a hang of more than `limit`.
    pub(crate) fn run_seeds(seeds: impl Iterator<Item = u64>, limit: Duration) -> usize {
        let mut ran = 0;
        for seed in seeds {
            let data = script(&mut Rng::new(seed));
            let (done, finished) = std::sync::mpsc::channel();
            let worker = std::thread::Builder::new()
                .name(format!("fuzz-{seed}"))
                .spawn(move || {
                    run(&data);
                    let _ = done.send(());
                })
                .unwrap();
            match finished.recv_timeout(limit) {
                Ok(()) => worker.join().unwrap(),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    panic!(
                        "seed {seed} hung for {limit:?}; TWOMINAL_FUZZ_SEED={seed} runs it alone"
                    )
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = worker.join();
                    panic!("seed {seed} panicked; TWOMINAL_FUZZ_SEED={seed} runs it alone")
                }
            }
            ran += 1;
        }
        ran
    }

    /// The Terminal Core is deterministic and needs no window (ARC-03): the same bytes give the
    /// same screen and the same history, whether they come at once, a byte at a time, or in
    /// chunks of any size, handed on in whole characters.
    #[test]
    fn the_same_bytes_give_the_same_screen() {
        type Shown = (term_core::Screen, Vec<Vec<(char, String)>>);
        fn shown<'a>(size: Size, chunks: impl Iterator<Item = &'a [u8]>) -> Shown {
            let mut term = Term::new(term_config(SCROLLBACK, true), &size, VoidListener);
            let mut parser: Processor = Processor::new();
            // In whole characters, as the session hands them on.
            let mut cut = Vec::new();
            for chunk in chunks {
                cut.extend_from_slice(chunk);
                let whole = term_core::whole_chars(&cut);
                parser.advance(&mut term, &cut[..whole]);
                cut.drain(..whole);
            }
            let history = (term.topmost_line().0..=term.bottommost_line().0)
                .map(|line| {
                    let row = &term.grid()[alacritty_terminal::index::Line(line)];
                    (0..term.columns())
                        .map(|col| {
                            let cell = &row[alacritty_terminal::index::Column(col)];
                            let style = format!("{:?} {:?} {:?}", cell.fg, cell.bg, cell.flags);
                            (cell.c, style)
                        })
                        .collect()
                })
                .collect();
            (term_core::screen(&mut term, true), history)
        }
        let sample = "hello \x1b[1;31mworld\x1b[0m\r\n\x1b[38;2;1;2;3mrgb\x1b[0m 中!\x1b[2;5H\x1b[Kend\r\n";
        let outputs = std::iter::once(sample.repeat(40).into_bytes()).chain((0..200).map(|seed| {
            let mut rng = Rng::new(seed);
            let mut out = Vec::new();
            for _ in 0..1 + rng.below(40) {
                piece(&mut rng, &mut out);
            }
            out
        }));
        for (case, bytes) in outputs.enumerate() {
            let mut rng = Rng::new(case as u64 + 1);
            let size = Size {
                cols: term_core::MIN_COLUMNS + rng.below(80),
                rows: 1 + rng.below(30),
            };
            let whole = shown(size, std::iter::once(&bytes[..]));
            assert_eq!(whole, shown(size, bytes.chunks(1)), "case {case}, a byte at a time");
            let mut cuts = Vec::new();
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                let (chunk, after) = rest.split_at((1 + rng.below(64)).min(rest.len()));
                cuts.push(chunk);
                rest = after;
            }
            assert_eq!(whole, shown(size, cuts.into_iter()), "case {case}, in chunks");
        }
    }

    #[test]
    fn random_output_never_crashes_or_hangs() {
        let ran = run_seeds(0..2_000, Duration::from_secs(20));
        assert_eq!(ran, 2_000);
    }

    /// Fuzzes for `TWOMINAL_FUZZ_SECONDS` (60 by default) from random seeds, or runs the one
    /// `TWOMINAL_FUZZ_SEED` names. In a debug build, so overflows panic.
    #[test]
    #[ignore = "fuzz: cargo test -- --ignored fuzz_"]
    fn fuzz_random_output() {
        if let Some(seed) = std::env::var("TWOMINAL_FUZZ_SEED")
            .ok()
            .and_then(|s| s.parse().ok())
        {
            run_seeds(std::iter::once(seed), Duration::from_secs(60));
            return;
        }
        let seconds = std::env::var("TWOMINAL_FUZZ_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(60);
        let until = Instant::now() + Duration::from_secs(seconds);
        let start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |since| since.as_nanos() as u64);
        let mut rng = Rng::new(start);
        let seeds = std::iter::from_fn(|| (Instant::now() < until).then(|| rng.next()));
        let ran = run_seeds(seeds, Duration::from_secs(20));
        eprintln!("fuzzed {ran} scripts in {seconds} s");
    }

    #[test]
    fn the_regressions_run_clean() {
        // Each of these crashed or hung alacritty_terminal before the session repaired it.
        for output in [
            "\x1b[H中\x1b[H\x1b[P".as_bytes(),
            "abcd中".as_bytes(),
            b"\x1b]2;",
            b"\x1b\x00]2;",
        ] {
            let mut data = vec![0, 8, 3];
            data.push(0);
            data.push(output.len() as u8 - 1);
            data.extend_from_slice(output);
            // Select all and copy, look for a link, copy mode searching back, a frame, and
            // narrowing to the fewest columns.
            data.extend_from_slice(&[0x1b, 0, 0, 0, 0, 0, 12, 0, 0, 13, 0, 0, 0]);
            data.extend_from_slice(&[13, 0, 5, 2, b'x', 1, 10, 9, 0, 3, 9, 1, 3, 10]);
            run(&data);
        }
    }
}
