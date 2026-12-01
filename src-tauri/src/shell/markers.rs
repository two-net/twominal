//! Prompt markers (A-02). The shell integration reports where prompts and commands begin and end
//! with OSC 133 sequences, the "semantic prompt" marks other terminals use too:
//!
//! - `A`: a prompt begins; `B`: the prompt ends and the line editor waits for input;
//! - `C`: a command starts running; `D;<status>`: it finished.
//!
//! Twominal's own `P;path=<PATH>` reports the shell's command search path whenever it changes,
//! for the smart command line's suggestions (SCL-10). The app's own `PATH` is no guide to it.
//!
//! Each carries the session's token (`tw=<token>`), which only the session's own shell knows: it
//! is never exported to programs. This filter, between the pseudo-terminal and the parser, takes
//! out the marks that carry the token and reports them in order. Every other OSC 133, such as one
//! from a remote host's shell or a file being printed, passes through untouched, so it can never
//! make Twominal think its shell waits at a prompt (SCL-03).

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
/// The start of every marker after ESC.
const PREFIX: &[u8] = b"]133;";

/// Bytes of a sequence that might still be a marker are held back until the rest arrives. Ours
/// are short but for the one carrying `PATH`, so anything longer is let through at once.
const MAX_HELD: usize = 4096;

/// A mark the session's own shell made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    /// A prompt begins.
    PromptStart,
    /// The prompt is drawn and the shell's line editor waits for input. `pending` counts bytes
    /// typed ahead that it will read first.
    InputStart { pending: u32 },
    /// A command starts running.
    CommandStart,
    /// The last command finished, with its status if the shell said.
    CommandEnd { status: Option<i32> },
    /// The shell's `PATH` changed to this.
    Path(String),
}

/// Takes the markers that carry `token` out of a pseudo-terminal's output.
#[derive(Debug)]
pub struct MarkerFilter {
    token: String,
    held: Vec<u8>,
}

enum Scan {
    /// The bytes end before it is clear what the sequence is.
    Incomplete,
    /// Not ours: let this many bytes through and look on from there.
    Other(usize),
    /// Ours: take this many bytes out.
    Taken(usize, Marker),
}

impl MarkerFilter {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            held: Vec::new(),
        }
    }

    /// Whether part of a sequence is held back from earlier output.
    pub fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// Appends `input` to `out` without the session's markers, and adds each to `markers` in the
    /// order they came.
    pub fn filter(&mut self, input: &[u8], out: &mut Vec<u8>, markers: &mut Vec<Marker>) {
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
            match self.scan(&bytes[i..]) {
                Scan::Incomplete => {
                    self.held.extend_from_slice(&bytes[i..]);
                    return;
                }
                Scan::Other(len) => {
                    out.extend_from_slice(&bytes[i..i + len]);
                    i += len;
                }
                Scan::Taken(len, marker) => {
                    markers.push(marker);
                    i += len;
                }
            }
        }
    }

    /// Looks at the sequence starting at `bytes[0]`, an ESC.
    fn scan(&self, bytes: &[u8]) -> Scan {
        // ESC itself, then as much of the prefix as has arrived.
        let rest = &bytes[1..];
        let common = rest.len().min(PREFIX.len());
        if rest[..common] != PREFIX[..common] {
            return Scan::Other(1);
        }
        if rest.len() < PREFIX.len() {
            return Scan::Incomplete;
        }
        let body_start = 1 + PREFIX.len();
        // The sequence ends with BEL or ST (ESC \).
        let mut end = body_start;
        let terminator = loop {
            match bytes.get(end) {
                None if end >= MAX_HELD => return Scan::Other(1),
                None => return Scan::Incomplete,
                Some(&BEL) => break 1,
                Some(&ESC) => match bytes.get(end + 1) {
                    None => return Scan::Incomplete,
                    Some(b'\\') => break 2,
                    Some(_) => return Scan::Other(1),
                },
                Some(_) if end >= MAX_HELD => return Scan::Other(1),
                Some(_) => end += 1,
            }
        };
        match parse(&bytes[body_start..end], &self.token) {
            Some(marker) => Scan::Taken(end + terminator, marker),
            None => Scan::Other(1),
        }
    }
}

/// Reads a marker's body, e.g. `D;0;tw=…` or `B;tw=…;pending=3`, if it carries `token`.
fn parse(body: &[u8], token: &str) -> Option<Marker> {
    let body = std::str::from_utf8(body).ok()?;
    // `path` comes last and takes the rest, since `PATH` may hold `;`.
    let (body, path) = match body.split_once(";path=") {
        Some((body, path)) => (body, Some(path)),
        None => (body, None),
    };
    let mut parts = body.split(';');
    let kind = parts.next()?;
    let mut ours = false;
    let mut status = None;
    let mut pending = 0;
    for part in parts {
        match part.split_once('=') {
            Some(("tw", value)) => ours = !token.is_empty() && value == token,
            Some(("pending", value)) => pending = value.parse().ok()?,
            Some(_) => {}
            None => status = part.parse().ok(),
        }
    }
    if !ours {
        return None;
    }
    Some(match kind {
        "A" => Marker::PromptStart,
        "B" => Marker::InputStart { pending },
        "C" => Marker::CommandStart,
        "D" => Marker::CommandEnd { status },
        "P" => Marker::Path(path?.to_owned()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(filter: &mut MarkerFilter, chunks: &[&[u8]]) -> (Vec<u8>, Vec<Marker>) {
        let mut out = Vec::new();
        let mut markers = Vec::new();
        for chunk in chunks {
            filter.filter(chunk, &mut out, &mut markers);
        }
        (out, markers)
    }

    #[test]
    fn markers_with_the_token_are_taken_out_and_reported() {
        let mut filter = MarkerFilter::new("abc");
        let (out, markers) = run(
            &mut filter,
            &[b"\x1b]133;D;1;tw=abc\x07\x1b]133;A;tw=abc\x07% \x1b]133;B;tw=abc;pending=0\x1b\\"],
        );
        assert_eq!(out, b"% ");
        assert_eq!(
            markers,
            [
                Marker::CommandEnd { status: Some(1) },
                Marker::PromptStart,
                Marker::InputStart { pending: 0 },
            ]
        );
        let (_, markers) = run(
            &mut filter,
            &[b"\x1b]133;B;tw=abc;pending=5\x07\x1b]133;C;tw=abc\x07"],
        );
        assert_eq!(
            markers,
            [Marker::InputStart { pending: 5 }, Marker::CommandStart]
        );
    }

    #[test]
    fn markers_without_the_token_pass_through() {
        let mut filter = MarkerFilter::new("abc");
        let foreign: &[&[u8]] = &[
            b"\x1b]133;B\x07",
            b"\x1b]133;B;tw=abd\x07",
            b"\x1b]133;B;tw=\x07",
            b"\x1b]133;A;tw=abcd\x1b\\",
            b"\x1b]1337;SetMark\x07",
            b"\x1b]0;title\x07",
            b"\x1b[31mred\x1b[0m",
        ];
        for sequence in foreign {
            let (out, markers) = run(&mut filter, &[sequence]);
            assert_eq!(&out, sequence);
            assert!(markers.is_empty(), "{markers:?}");
        }
        // A session without a token takes nothing, even a marker with an empty one.
        let mut empty = MarkerFilter::new("");
        let (out, markers) = run(&mut empty, &[b"\x1b]133;B;tw=\x07"]);
        assert_eq!(out, b"\x1b]133;B;tw=\x07");
        assert!(markers.is_empty());
    }

    #[test]
    fn markers_split_across_reads_are_held_until_complete() {
        let bytes = b"ab\x1b]133;B;tw=tok;pending=2\x1b\\cd";
        for split in 0..bytes.len() {
            let mut filter = MarkerFilter::new("tok");
            let (out, markers) = run(&mut filter, &[&bytes[..split], &bytes[split..]]);
            assert_eq!(out, b"abcd", "split at {split}");
            assert_eq!(markers, [Marker::InputStart { pending: 2 }]);
            assert!(!filter.holding());
        }
    }

    #[test]
    fn the_shell_path_is_reported_whole() {
        let path = format!("/opt/a;b/bin:{}:/usr/bin", "/x".repeat(1000));
        let bytes = format!("\x1b]133;P;tw=tok;path={path}\x07% ").into_bytes();
        for split in [0, 7, 40, bytes.len() - 3] {
            let mut filter = MarkerFilter::new("tok");
            let (out, markers) = run(&mut filter, &[&bytes[..split], &bytes[split..]]);
            assert_eq!(out, b"% ", "split at {split}");
            assert_eq!(markers, [Marker::Path(path.clone())]);
        }
        // Without the token, or without a path, it is not ours.
        for foreign in [
            &b"\x1b]133;P;tw=abc;path=/bin\x07"[..],
            b"\x1b]133;P;tw=tok\x07",
        ] {
            let (out, markers) = run(&mut MarkerFilter::new("tok"), &[foreign]);
            assert_eq!(out, foreign);
            assert!(markers.is_empty());
        }
    }

    #[test]
    fn long_or_unfinished_sequences_are_let_through() {
        let mut filter = MarkerFilter::new("tok");
        let mut long = b"\x1b]133;B;".to_vec();
        long.extend(std::iter::repeat_n(b'x', MAX_HELD));
        long.extend_from_slice(b";tw=tok\x07");
        let (out, markers) = run(&mut filter, &[&long]);
        assert_eq!(out, long);
        assert!(markers.is_empty());

        // An ESC that starts something else ends the would-be marker.
        let (out, markers) = run(&mut filter, &[b"\x1b]133;A\x1b[0m"]);
        assert_eq!(out, b"\x1b]133;A\x1b[0m");
        assert!(markers.is_empty());
    }
}
