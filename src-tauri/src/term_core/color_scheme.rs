//! Colour-scheme reports (THM-07). A program asks whether the terminal is dark or light with
//! `CSI ? 996 n`, and subscribes to changes by setting mode 2031, after checking with DECRQM
//! (`CSI ? 2031 $ p`) that the terminal knows it. Contour introduced these; kitty, Ghostty and
//! others answer them, and Neovim uses them to keep its `background` in step.
//!
//! alacritty_terminal knows neither, and answers DECRQM 2031 with "not recognised", which keeps
//! programs from subscribing. So this filter sits between the pseudo-terminal and the parser. It
//! takes the two queries out of the stream and reports them, and notes mode 2031 being set or
//! reset while leaving those sequences for the parser, which ignores an unknown mode. It knows
//! nothing about themes: the session decides what to answer.

const ESC: u8 = 0x1b;

/// Bytes of a sequence that might still be one of ours are held back until the rest arrives.
/// Ours are short, so anything longer is let through at once.
const MAX_HELD: usize = 32;

/// What a program asked of the colour-scheme protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemeRequest {
    /// `CSI ? 996 n`: report the colour scheme now.
    Query,
    /// `CSI ? 2031 $ p`: report whether mode 2031 is set.
    QueryMode,
    /// `CSI ? 2031 h` or `l`: report every change from now on, or stop.
    Subscribe(bool),
    /// `ESC c`: the terminal was reset, which ends a subscription.
    Reset,
}

/// The reply to `Query`, and the notice sent to subscribers when the scheme changes.
pub fn scheme_report(dark: bool) -> &'static [u8] {
    if dark {
        b"\x1b[?997;1n"
    } else {
        b"\x1b[?997;2n"
    }
}

/// The reply to `QueryMode`.
pub fn mode_report(subscribed: bool) -> &'static [u8] {
    if subscribed {
        b"\x1b[?2031;1$y"
    } else {
        b"\x1b[?2031;2$y"
    }
}

/// Filters the output of one pseudo-terminal.
#[derive(Debug, Default)]
pub struct SchemeFilter {
    held: Vec<u8>,
}

enum Scan {
    /// The bytes end before it is clear what the sequence is.
    Incomplete,
    /// Not ours: let this many bytes through and look on from there.
    Other(usize),
    /// Ours, answered by the session: take this many bytes out.
    Taken(usize, SchemeRequest),
    /// Ours, but also for the parser: let this many bytes through.
    Noted(usize, SchemeRequest),
}

impl SchemeFilter {
    /// Whether part of a sequence is held back from earlier output.
    pub fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// Appends `input` to `out` without the sequences the session answers, and adds each request
    /// to `requests` in the order they came.
    pub fn filter(&mut self, input: &[u8], out: &mut Vec<u8>, requests: &mut Vec<SchemeRequest>) {
        let joined;
        let bytes = if self.held.is_empty() {
            input
        } else {
            self.held.extend_from_slice(input);
            joined = std::mem::take(&mut self.held);
            &joined[..]
        };
        let mut i = 0;
        while i < bytes.len() {
            let Some(esc) = bytes[i..].iter().position(|&b| b == ESC) else {
                out.extend_from_slice(&bytes[i..]);
                return;
            };
            out.extend_from_slice(&bytes[i..i + esc]);
            i += esc;
            match scan(&bytes[i..]) {
                Scan::Incomplete => {
                    self.held.extend_from_slice(&bytes[i..]);
                    return;
                }
                Scan::Other(len) => {
                    out.extend_from_slice(&bytes[i..i + len]);
                    i += len;
                }
                Scan::Taken(len, request) => {
                    requests.push(request);
                    i += len;
                }
                Scan::Noted(len, request) => {
                    requests.push(request);
                    out.extend_from_slice(&bytes[i..i + len]);
                    i += len;
                }
            }
        }
    }
}

/// Looks at the sequence starting at `bytes[0]`, an ESC.
fn scan(bytes: &[u8]) -> Scan {
    match bytes.get(1) {
        None => Scan::Incomplete,
        Some(b'c') => Scan::Noted(2, SchemeRequest::Reset),
        Some(b'[') => scan_csi(bytes),
        Some(_) => Scan::Other(1),
    }
}

/// Looks at a CSI sequence: ours all start `CSI ?` and have numeric parameters.
fn scan_csi(bytes: &[u8]) -> Scan {
    match bytes.get(2) {
        None => return Scan::Incomplete,
        Some(b'?') => {}
        Some(_) => return Scan::Other(2),
    }
    let mut end = 3;
    while let Some(b'0'..=b'9' | b';') = bytes.get(end) {
        end += 1;
        if end > MAX_HELD {
            return Scan::Other(end);
        }
    }
    let params = &bytes[3..end];
    let Some(&last) = bytes.get(end) else {
        return Scan::Incomplete;
    };
    match last {
        b'n' if params == b"996" => Scan::Taken(end + 1, SchemeRequest::Query),
        b'$' if params == b"2031" => match bytes.get(end + 1) {
            None => Scan::Incomplete,
            Some(b'p') => Scan::Taken(end + 2, SchemeRequest::QueryMode),
            Some(_) => Scan::Other(end + 1),
        },
        b'h' | b'l' if params.split(|&b| b == b';').any(|mode| mode == b"2031") => {
            Scan::Noted(end + 1, SchemeRequest::Subscribe(last == b'h'))
        }
        _ => Scan::Other(end),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Vec<SchemeRequest>) {
        let mut filter = SchemeFilter::default();
        let (mut out, mut requests) = (Vec::new(), Vec::new());
        for chunk in chunks {
            filter.filter(chunk, &mut out, &mut requests);
        }
        (out, requests)
    }

    #[test]
    fn everything_else_passes_untouched() {
        let stream: &[u8] = b"plain \x1b[1;31mred\x1b[0m \x1b]11;?\x1b\\ \x1b\x1b[?1049h\x1b[?25l\
            \x1b[?996;1n\x1b[?20311h\x1b[?2031$q\x1b[996n\x1b[?1$p\x1bP+q544e\x1b\\\x1b7\xe4\xb8\xad";
        let (out, requests) = run(&[stream]);
        assert_eq!(out, stream);
        assert_eq!(requests, []);
    }

    #[test]
    fn queries_are_taken_out_and_reported() {
        let (out, requests) = run(&[b"a\x1b[?996nb\x1b[?2031$pc"]);
        assert_eq!(out, b"abc");
        assert_eq!(requests, [SchemeRequest::Query, SchemeRequest::QueryMode]);
    }

    #[test]
    fn subscribing_is_noted_and_left_for_the_parser() {
        let stream: &[u8] = b"\x1b[?2031h\x1b[?1049;2031l\x1bc";
        let (out, requests) = run(&[stream]);
        assert_eq!(out, stream);
        assert_eq!(
            requests,
            [
                SchemeRequest::Subscribe(true),
                SchemeRequest::Subscribe(false),
                SchemeRequest::Reset
            ]
        );
    }

    #[test]
    fn sequences_split_across_reads_are_found() {
        let stream: &[u8] = b"x\x1b[?2031h\x1b[1my\x1b[?996n\x1b[?2031$p\x1bcz\x1b[?2031l";
        let whole = run(&[stream]);
        assert_eq!(whole.0, b"x\x1b[?2031h\x1b[1my\x1bcz\x1b[?2031l");
        assert_eq!(whole.1.len(), 5);
        for split in 0..=stream.len() {
            let (a, b) = stream.split_at(split);
            assert_eq!(run(&[a, b]), whole, "split at {split}");
        }
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(run(&bytes), whole, "one byte at a time");
    }

    #[test]
    fn only_a_possible_match_is_held_back() {
        let mut filter = SchemeFilter::default();
        let (mut out, mut requests) = (Vec::new(), Vec::new());
        filter.filter(b"a\x1b[38;2;1", &mut out, &mut requests);
        assert_eq!(out, b"a\x1b[38;2;1", "not ours: nothing waits");
        assert!(!filter.holding());
        filter.filter(b"\x1b[?99", &mut out, &mut requests);
        assert!(filter.holding());
        filter.filter(b"7n", &mut out, &mut requests);
        assert!(!filter.holding());
        assert_eq!(out, b"a\x1b[38;2;1\x1b[?997n");

        let long = [b"\x1b[?".as_slice(), &[b'1'; 40]].concat();
        let (out, _) = run(&[&long]);
        assert_eq!(out, long, "too long to be ours");
    }

    #[test]
    fn replies() {
        assert_eq!(scheme_report(true), b"\x1b[?997;1n");
        assert_eq!(scheme_report(false), b"\x1b[?997;2n");
        assert_eq!(mode_report(true), b"\x1b[?2031;1$y");
        assert_eq!(mode_report(false), b"\x1b[?2031;2$y");
    }
}
