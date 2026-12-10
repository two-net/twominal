//! Prompt markers (A-02). The shell integration reports where prompts and commands begin and end
//! with OSC 133 sequences, the "semantic prompt" marks other terminals use too:
//!
//! - `A`: a prompt begins; `B`: the prompt ends and the line editor waits for input;
//! - `C`: a command starts running; `D;<status>`: it finished.
//!
//! Twominal's own `P;path=<PATH>` reports the shell's command search path whenever it changes,
//! for the smart command line's suggestions (SCL-10). The app's own `PATH` is no guide to it.
//! `N;names=<list>` likewise reports its aliases, functions, builtins and a few options, for
//! highlighting (SCL-21). `E;editor=<command>` reports the editor its `VISUAL` or `EDITOR` names,
//! for ⌥E (SI-08, SCL-63), and `R` that its line editor took back the line after a program ran
//! at the prompt (SCL-63, SCL-64).
//!
//! Each carries the session's token (`tw=<token>`), which only the session's own shell knows: it
//! is never exported to programs. This filter, between the pseudo-terminal and the parser, takes
//! out the marks that carry the token and reports them in order. Every other OSC 133, such as one
//! from a remote host's shell or a file being printed, passes through untouched, so it can never
//! make Twominal think its shell waits at a prompt (SCL-03).
//!
//! In place of each prompt's `A`, the filter starts a private OSC 8 link that `B`, `C` or `D`
//! ends, so the parser tags the prompt's cells in the grid. Prompts then keep their place through
//! scrolling, reflow and history overflow, for copy mode's `[[` and `]]` (VIM-13). The links carry
//! no token, and link lookups skip them (`term_core::links`).

use super::names::ShellNames;
use crate::term_core::links::PROMPT_SCHEME;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
/// The start of every marker after ESC.
const PREFIX: &[u8] = b"]133;";
/// Ends an OSC 8 link.
const LINK_END: &[u8] = b"\x1b]8;;\x1b\\";

/// Bytes of a sequence that might still be a marker are held back until the rest arrives. Ours
/// are short but for those carrying `PATH` or the shell's names, so anything longer is let
/// through at once, unless it already shows the session's token.
const MAX_HELD: usize = 4096;
/// How much of a sequence that shows the token is held. The scripts cut the list of names at
/// 64 KB.
const MAX_HELD_OURS: usize = 128 * 1024;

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
    /// The shell's aliases, functions, builtins or options changed to these.
    Names(Box<ShellNames>),
    /// The editor the shell's `VISUAL`, else its `EDITOR`, names changed to this.
    Editor(String),
    /// A program run at the prompt finished, and the line editor took back the line.
    Resumed,
}

/// Takes the markers that carry `token` out of a pseudo-terminal's output.
#[derive(Debug)]
pub struct MarkerFilter {
    token: String,
    held: Vec<u8>,
    /// How far into `held` the search for the end of the sequence got, so a long one is not
    /// searched again from its start with every read.
    searched: usize,
    /// Prompts tagged so far, which numbers the next one.
    prompts: u32,
    /// A prompt's tag is open: its cells are being written.
    tagging: bool,
}

enum Scan {
    /// The bytes end before it is clear what the sequence is; the end was searched for up to
    /// here.
    Incomplete(usize),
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
            searched: 0,
            prompts: 0,
            tagging: false,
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
        // Held bytes start with the sequence searched before.
        let mut searched = std::mem::take(&mut self.searched);
        let mut i = 0;
        while i < bytes.len() {
            let Some(esc) = bytes[i..].iter().position(|&b| b == ESC) else {
                out.extend_from_slice(&bytes[i..]);
                return;
            };
            out.extend_from_slice(&bytes[i..i + esc]);
            i += esc;
            match self.scan(&bytes[i..], std::mem::take(&mut searched)) {
                Scan::Incomplete(searched) => {
                    self.held.extend_from_slice(&bytes[i..]);
                    self.searched = searched;
                    return;
                }
                Scan::Other(len) => {
                    out.extend_from_slice(&bytes[i..i + len]);
                    i += len;
                }
                Scan::Taken(len, marker) => {
                    self.tag(&marker, out);
                    markers.push(marker);
                    i += len;
                }
            }
        }
    }

    /// Starts the prompt's tag at `A` and ends it at `B`, `C` or `D`, in place of the marker.
    fn tag(&mut self, marker: &Marker, out: &mut Vec<u8>) {
        let starts = match marker {
            Marker::PromptStart => true,
            Marker::InputStart { .. } | Marker::CommandStart | Marker::CommandEnd { .. } => false,
            _ => return,
        };
        if self.tagging {
            out.extend_from_slice(LINK_END);
            self.tagging = false;
        }
        if starts {
            self.prompts = self.prompts.wrapping_add(1);
            let n = self.prompts;
            out.extend_from_slice(format!("\x1b]8;id=p{n};{PROMPT_SCHEME}{n}\x1b\\").as_bytes());
            self.tagging = true;
        }
    }

    /// Looks at the sequence starting at `bytes[0]`, an ESC, whose end is known not to come
    /// before `searched`.
    fn scan(&self, bytes: &[u8], searched: usize) -> Scan {
        // ESC itself, then as much of the prefix as has arrived.
        let rest = &bytes[1..];
        let common = rest.len().min(PREFIX.len());
        if rest[..common] != PREFIX[..common] {
            return Scan::Other(1);
        }
        if rest.len() < PREFIX.len() {
            return Scan::Incomplete(0);
        }
        let body_start = 1 + PREFIX.len();
        let too_long = |end: usize| {
            end >= MAX_HELD_OURS || end >= MAX_HELD && !self.shows_token(&bytes[body_start..end])
        };
        // The sequence ends with BEL or ST (ESC \).
        let mut end = body_start.max(searched);
        let terminator = loop {
            match bytes.get(end) {
                None if too_long(end) => return Scan::Other(1),
                None => return Scan::Incomplete(end),
                Some(&BEL) => break 1,
                Some(&ESC) => match bytes.get(end + 1) {
                    None => return Scan::Incomplete(end),
                    Some(b'\\') => break 2,
                    Some(_) => return Scan::Other(1),
                },
                Some(_) if too_long(end) => return Scan::Other(1),
                Some(_) => end += 1,
            }
        };
        match parse(&bytes[body_start..end], &self.token) {
            Some(marker) => Scan::Taken(end + terminator, marker),
            None => Scan::Other(1),
        }
    }
}

impl MarkerFilter {
    /// Whether a sequence's body begins with a kind and the session's token, as ours do: it
    /// may be a long one of ours.
    fn shows_token(&self, body: &[u8]) -> bool {
        let token = self.token.as_bytes();
        !token.is_empty()
            && body.len() > 2
            && body[1] == b';'
            && body[2..].starts_with(b"tw=")
            && body[5..].starts_with(token)
            && body.get(5 + token.len()) == Some(&b';')
    }
}

/// Reads a marker's body, e.g. `D;0;tw=…` or `B;tw=…;pending=3`, if it carries `token`.
fn parse(body: &[u8], token: &str) -> Option<Marker> {
    let body = std::str::from_utf8(body).ok()?;
    // `path`, `names` or `editor` comes last and takes the rest, since each may hold `;`.
    let last = [";path=", ";names=", ";editor="]
        .into_iter()
        .filter_map(|key| body.find(key).map(|at| (at, key)))
        .min();
    let (body, last) = match last {
        Some((at, key)) => (&body[..at], Some((key, &body[at + key.len()..]))),
        None => (body, None),
    };
    let value = |wanted: &str| {
        last.filter(|(key, _)| *key == wanted)
            .map(|(_, value)| value)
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
        "P" => Marker::Path(value(";path=")?.to_owned()),
        "N" => Marker::Names(Box::new(ShellNames::parse(value(";names=")?))),
        "E" => Marker::Editor(value(";editor=")?.to_owned()),
        "R" => Marker::Resumed,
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
        assert_eq!(
            out,
            [prompt_tag(1), b"% ".to_vec(), LINK_END.to_vec()].concat()
        );
        assert_eq!(
            markers,
            [
                Marker::CommandEnd { status: Some(1) },
                Marker::PromptStart,
                Marker::InputStart { pending: 0 },
            ]
        );
        let (out, markers) = run(
            &mut filter,
            &[b"\x1b]133;B;tw=abc;pending=5\x07\x1b]133;C;tw=abc\x07"],
        );
        assert_eq!(out, b"", "no tag is open");
        assert_eq!(
            markers,
            [Marker::InputStart { pending: 5 }, Marker::CommandStart]
        );
    }

    fn prompt_tag(n: u32) -> Vec<u8> {
        format!("\x1b]8;id=p{n};twominal-prompt:{n}\x1b\\").into_bytes()
    }

    #[test]
    fn each_prompt_is_tagged_until_input_or_a_command_starts() {
        let mut filter = MarkerFilter::new("t");
        let (out, _) = run(
            &mut filter,
            &[
                b"\x1b]133;A;tw=t\x07one\x1b]133;P;tw=t;path=/bin\x07$ \x1b]133;B;tw=t\x07ls\r\n",
                b"\x1b]133;C;tw=t\x07out\r\n\x1b]133;D;0;tw=t\x07",
                // A prompt without `B`, e.g. cut short by ⌃C: the next `A` ends it.
                b"\x1b]133;A;tw=t\x07$ \x1b]133;A;tw=t\x07$ \x1b]133;C;tw=t\x07",
            ],
        );
        let expected = [
            prompt_tag(1),
            b"one$ ".to_vec(),
            LINK_END.to_vec(),
            b"ls\r\nout\r\n".to_vec(),
            prompt_tag(2),
            b"$ ".to_vec(),
            LINK_END.to_vec(),
            prompt_tag(3),
            b"$ ".to_vec(),
            LINK_END.to_vec(),
        ]
        .concat();
        assert_eq!(
            String::from_utf8_lossy(&out),
            String::from_utf8_lossy(&expected)
        );
    }

    #[test]
    fn a_prompt_mark_split_across_reads_is_tagged_once() {
        let bytes = b"x\x1b]133;A;tw=tok\x07% ";
        for split in 0..bytes.len() {
            let mut filter = MarkerFilter::new("tok");
            let (out, _) = run(&mut filter, &[&bytes[..split], &bytes[split..]]);
            assert_eq!(out, [b"x".to_vec(), prompt_tag(1), b"% ".to_vec()].concat());
        }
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
    fn the_shells_names_are_reported_whole_however_long() {
        let functions: String = (0..5_000).map(|n| format!("\nffunction_{n}")).collect();
        let list = format!("oautocd\nall;x{functions}");
        let bytes = format!("\x1b]133;N;tw=tok;names={list}\x07% ").into_bytes();
        assert!(bytes.len() > 64 * 1024);
        let mut filter = MarkerFilter::new("tok");
        let chunks: Vec<&[u8]> = bytes.chunks(1024).collect();
        let (out, markers) = run(&mut filter, &chunks);
        assert!(out == b"% ", "{} bytes through", out.len());
        let [Marker::Names(names)] = &markers[..] else {
            panic!("{} markers", markers.len());
        };
        assert!(names.autocd && names.aliases.contains("ll;x"));
        assert_eq!(names.functions.len(), 5_000);
        assert!(!filter.holding());

        // As long, but without the token, it is not held: it goes through as it came.
        let foreign = format!("\x1b]133;N;tw=abc;names={list}\x07").into_bytes();
        let chunks: Vec<&[u8]> = foreign.chunks(1024).collect();
        let (out, markers) = run(&mut MarkerFilter::new("tok"), &chunks);
        assert!(
            out == foreign,
            "{} of {} bytes through",
            out.len(),
            foreign.len()
        );
        assert!(markers.is_empty());
    }

    #[test]
    fn the_shells_editor_and_its_line_taken_back_are_reported() {
        let mut filter = MarkerFilter::new("tok");
        let (out, markers) = run(
            &mut filter,
            &[b"\x1b]133;E;tw=tok;editor=code --wait;x\x07\x1b]133;E;tw=tok;editor=\x07% \x1b]133;R;tw=tok\x07"],
        );
        assert_eq!(out, b"% ");
        assert_eq!(
            markers,
            [
                Marker::Editor("code --wait;x".into()),
                Marker::Editor(String::new()),
                Marker::Resumed,
            ]
        );
        // Not ours without the token; an editor marker needs its value.
        for foreign in [&b"\x1b]133;R;tw=abc\x07"[..], b"\x1b]133;E;tw=tok\x07"] {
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
