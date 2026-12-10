//! A limit on how long an operating system command (OSC) may be, applied to a pseudo-terminal's
//! output just before alacritty_terminal parses it (REL-01).
//!
//! The parser keeps an OSC whole until it ends, however long, and a program may never end one:
//! `printf '\e]2;'; cat /dev/urandom` would take all the memory there is. So this filter holds
//! each OSC back until it ends, then hands it on whole if it is within its limit, or drops it.
//! Most output has none, and passes through as it is.
//!
//! It follows the parser's states closely enough to see each OSC exactly as the parser will: one
//! starts with `ESC ]`, where the parser lets C0 controls and bytes from 0x7F on come between the
//! two, and ends with BEL, CAN, SUB or ESC. Of an OSC dropped, BEL goes too, as part of it, while
//! CAN, SUB and ESC are handed on, as they act on what follows. The `ESC` that opened it has
//! already been handed on: a CAN after it brings the parser back to where it would have been,
//! and does nothing else.

const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;

/// How long an OSC may be, from its `]` to its end, by its number: clipboard writes (52) may be
/// long, as a copy is; titles (0, 1 and 2) are kept on a stack up to 4096 deep, so they are
/// short; anything else is small.
pub fn limit(number: Option<u32>) -> usize {
    match number {
        Some(52) => 16 << 20,
        Some(0..=2) => 4 << 10,
        _ => 64 << 10,
    }
}

/// The most digits an OSC's number has.
const MAX_DIGITS: usize = 9;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    /// Where an `ESC` starts an escape, whatever the parser is reading.
    #[default]
    Other,
    /// After `ESC`.
    Escape,
    /// In an OSC, held back. Its limit, once its number is read.
    Osc(Option<usize>),
    /// In an OSC over its limit, dropped up to its end.
    Dropping,
}

/// Holds each OSC back until it ends, and drops those over their limit.
#[derive(Debug, Default)]
pub struct OscLimit {
    state: State,
    /// The OSC being read, from its `]`.
    held: Vec<u8>,
}

impl OscLimit {
    /// Whether output with no `ESC` in it must pass this filter, rather than go on as it is.
    pub fn holding(&self) -> bool {
        self.state != State::Other
    }

    /// Appends to `out` what of `input` goes on to the parser.
    pub fn filter(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let mut rest = input;
        while !rest.is_empty() {
            match self.state {
                State::Other => match rest.iter().position(|&byte| byte == ESC) {
                    None => {
                        out.extend_from_slice(rest);
                        return;
                    }
                    Some(at) => {
                        out.extend_from_slice(&rest[..=at]);
                        rest = &rest[at + 1..];
                        self.state = State::Escape;
                    }
                },
                State::Escape => {
                    let byte = rest[0];
                    rest = &rest[1..];
                    match byte {
                        b']' => {
                            self.held.clear();
                            self.held.push(byte);
                            self.state = State::Osc(None);
                        }
                        CAN | SUB => {
                            out.push(byte);
                            self.state = State::Other;
                        }
                        // The parser stays in its escape through these, `ESC` included.
                        0x00..=0x1f | 0x7f..=0xff => out.push(byte),
                        _ => {
                            out.push(byte);
                            self.state = State::Other;
                        }
                    }
                }
                State::Osc(limit) => {
                    let end = rest.iter().position(|&byte| ends_osc(byte));
                    let (body, after) = rest.split_at(end.unwrap_or(rest.len()));
                    self.held.extend_from_slice(body);
                    rest = after;
                    let limit = limit.or_else(|| self.limit());
                    self.state = State::Osc(limit);
                    if self.held.len() > limit.unwrap_or(usize::MAX) {
                        self.held = Vec::new();
                        // The parser had the `ESC` that opened it: this ends that escape.
                        out.push(CAN);
                        self.state = State::Dropping;
                        continue;
                    }
                    let Some((&end, after)) = rest.split_first() else {
                        return;
                    };
                    rest = after;
                    out.append(&mut self.held);
                    out.push(end);
                    self.state = after_osc(end);
                }
                State::Dropping => match rest.iter().position(|&byte| ends_osc(byte)) {
                    None => return,
                    Some(at) => {
                        let end = rest[at];
                        rest = &rest[at + 1..];
                        if end != BEL {
                            out.push(end);
                        }
                        self.state = after_osc(end);
                    }
                },
            }
        }
    }

    /// The limit of the OSC held, once its number is known: its digits, up to the first byte
    /// that is not one.
    fn limit(&self) -> Option<usize> {
        let after = &self.held[1..];
        let digits = after
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == after.len() && digits <= MAX_DIGITS {
            // More digits may come.
            return None;
        }
        let number = (1..=MAX_DIGITS)
            .contains(&digits)
            .then(|| std::str::from_utf8(&after[..digits]).ok()?.parse().ok())
            .flatten();
        Some(limit(number))
    }
}

/// Whether `byte` ends an OSC.
fn ends_osc(byte: u8) -> bool {
    matches!(byte, BEL | CAN | SUB | ESC)
}

/// Where the parser is after an OSC that `end` ended.
fn after_osc(end: u8) -> State {
    if end == ESC {
        State::Escape
    } else {
        State::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::{Params, Parser, Perform};

    fn filtered(chunks: &[&[u8]]) -> (Vec<u8>, OscLimit) {
        let mut limit = OscLimit::default();
        let mut out = Vec::new();
        for chunk in chunks {
            limit.filter(chunk, &mut out);
        }
        (out, limit)
    }

    /// What the parser does with `bytes`, as text.
    fn parsed(bytes: &[u8]) -> Vec<String> {
        #[derive(Default)]
        struct Log(Vec<String>);
        impl Perform for Log {
            fn print(&mut self, c: char) {
                self.0.push(format!("print {c}"));
            }
            fn execute(&mut self, byte: u8) {
                self.0.push(format!("execute {byte:02x}"));
            }
            fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
                let params: Vec<String> = params
                    .iter()
                    .map(|param| String::from_utf8_lossy(param).into_owned())
                    .collect();
                self.0.push(format!("osc {params:?} {bell}"));
            }
            fn csi_dispatch(&mut self, params: &Params, _: &[u8], _: bool, action: char) {
                self.0.push(format!("csi {params:?} {action}"));
            }
            fn esc_dispatch(&mut self, intermediates: &[u8], _: bool, byte: u8) {
                self.0.push(format!("esc {intermediates:?} {byte:02x}"));
            }
        }
        let mut log = Log::default();
        Parser::new().advance(&mut log, bytes);
        log.0
    }

    #[test]
    fn output_with_short_commands_passes_as_it_is_however_it_is_split() {
        let input = b"a\x1b]0;title\x07b\x1b]8;;https://x\x1b\\c\x1b\x00\x07]2;t\x18d\x1b[1mz";
        for split in 0..=input.len() {
            let (out, limit) = filtered(&[&input[..split], &input[split..]]);
            assert_eq!(out, input, "split at {split}");
            assert!(!limit.holding());
        }
    }

    #[test]
    fn random_output_within_the_limits_passes_as_it_is() {
        let alphabet = b"\x1b]\x07\x18\x1a\x00\x7f\x80\xff;0125 a[P\\";
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..2_000 {
            let len = (next() % 200) as usize;
            let input: Vec<u8> = (0..len)
                .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                .collect();
            let mut limit = OscLimit::default();
            let mut out = Vec::new();
            let mut rest = input.as_slice();
            while !rest.is_empty() {
                let take = 1 + (next() % 16) as usize;
                let (chunk, after) = rest.split_at(take.min(rest.len()));
                limit.filter(chunk, &mut out);
                rest = after;
            }
            // What is still held is an OSC not ended yet: the parser holds it too.
            let held = limit.held.len();
            assert_eq!(out, input[..input.len() - held], "{input:?}");
        }
    }

    /// The CAN that ends the escape of a command dropped, which alacritty does nothing with.
    const ENDED: &str = "execute 18";

    #[test]
    fn a_title_too_long_is_dropped_and_what_follows_parses_as_before() {
        let mut long = b"a\x1b]2;".to_vec();
        long.extend(std::iter::repeat_n(b'x', 5_000));
        long.extend_from_slice(b"\x07b\x1b]2;ok\x07c");
        let (out, _) = filtered(&[&long]);
        assert_eq!(parsed(&out), parsed(b"a\x18b\x1b]2;ok\x07c"));
        assert_eq!(parsed(&out)[1], ENDED);

        // Ended by ESC, the escape it starts is the parser's.
        let mut long = b"\x1b]0;".to_vec();
        long.extend(std::iter::repeat_n(b'x', 5_000));
        long.extend_from_slice(b"\x1b[31mred");
        let (out, _) = filtered(&[&long]);
        assert_eq!(parsed(&out), parsed(b"\x18\x1b[31mred"));

        // Ended by SUB, which the parser carries out after it, as ever.
        let mut long = b"\x1b]0;".to_vec();
        long.extend(std::iter::repeat_n(b'x', 5_000));
        long.extend_from_slice(b"\x1aend");
        let (out, _) = filtered(&[&long]);
        assert_eq!(parsed(&out), parsed(b"\x18\x1aend"));
    }

    #[test]
    fn clipboard_writes_may_be_long() {
        let mut copy = b"\x1b]52;c;".to_vec();
        copy.extend(std::iter::repeat_n(b'A', 8 << 20));
        copy.push(BEL);
        let (out, _) = filtered(&[&copy]);
        assert_eq!(out, copy);
        let mut other = b"\x1b]1337;File=".to_vec();
        other.extend(std::iter::repeat_n(b'A', 100 << 10));
        other.push(BEL);
        let (out, _) = filtered(&[&other]);
        assert_eq!(parsed(&out), [ENDED]);
    }

    #[test]
    fn a_command_that_never_ends_holds_no_more_than_its_limit() {
        let mut limit = OscLimit::default();
        let mut out = Vec::new();
        limit.filter(b"\x1b]2;", &mut out);
        let chunk = vec![b'x'; 64 << 10];
        for _ in 0..1_000 {
            limit.filter(&chunk, &mut out);
            assert!(limit.held.capacity() <= super::limit(Some(2)) + chunk.len());
        }
        assert!(limit.holding());
        assert_eq!(out, b"\x1b\x18", "the escape handed on, and ended");
        limit.filter(b"\x07done", &mut out);
        assert!(!limit.holding());
        assert_eq!(parsed(&out), parsed(b"\x18done"));
    }

    #[test]
    fn controls_between_esc_and_the_bracket_still_open_a_command() {
        // The parser lets C0 controls and high bytes come between the two.
        let mut chunks: Vec<Vec<u8>> = vec![b"\x1b\x00\x07\x80".to_vec(), b"]2;".to_vec()];
        chunks.push(vec![b'x'; 5_000]);
        chunks.push(b"\x07after".to_vec());
        let slices: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        let (out, limit) = filtered(&slices);
        assert!(!limit.holding());
        // The controls before the bracket were carried out; the command never was.
        assert_eq!(parsed(&out), parsed(b"\x00\x07\x18after"));
        // With an intermediate byte between, `]` ends an escape instead.
        let input = b"\x1b ]2;title\x07";
        assert_eq!(filtered(&[input]).0, input);
    }
}
