//! Queries the session answers itself, and the mode changes it follows to answer them, taken from
//! a pseudo-terminal's output before alacritty_terminal parses it. alacritty_terminal answers most
//! queries, but not these:
//!
//! - Colour-scheme reports (THM-07). A program asks whether the terminal is dark or light with
//!   `CSI ? 996 n`, and subscribes to changes by setting mode 2031, after checking with DECRQM
//!   (`CSI ? 2031 $ p`) that the terminal knows it. Contour introduced these; kitty, Ghostty and
//!   others answer them, and Neovim uses them to keep its `background` in step. alacritty_terminal
//!   answers DECRQM 2031 with "not recognised", which keeps programs from subscribing.
//! - The kitty keyboard protocol (VIM-22). `CSI ? u` asks for its flags, and `CSI > Ps u`,
//!   `CSI < Ps u` and `CSI = Ps ; Pm u` push, pop and set them. alacritty_terminal 0.26 can panic
//!   when its own stack of them overflows, so the session keeps them instead, one stack per screen
//!   (`keyboard`). For that it follows the alternate screen (mode 1049) and full resets.
//! - DECRQSS (`DCS $ q Pt ST`), which asks for a setting, and XTGETTCAP (`DCS + q Pt ST`), which
//!   asks for terminfo capabilities. Neovim uses curly and coloured underlines only once DECRQSS
//!   reports the `4:3` it just set, and asks both about true colour where `COLORTERM` doesn't
//!   reach, as over SSH (VIM-20). XTGETTCAP also tells whether clipboard writes work (VIM-23).
//!
//! This filter takes the queries out of the stream and reports them, and notes modes 2031 and 1049
//! being set or reset, and full resets, while leaving those sequences for the parser. It knows
//! nothing about themes, keys or the grid: the session decides what to answer. It stops after a
//! DECRQSS, whose answer reads the terminal, so the session can answer it once the output before
//! it is parsed, and before any after it is.

const ESC: u8 = 0x1b;

/// Bytes of a sequence that might still be one of ours are held back until the rest arrives.
/// Our control sequences are short, so anything longer is let through at once.
const MAX_HELD: usize = 32;
/// The same for device control strings, as XTGETTCAP can name several capabilities at once.
const MAX_HELD_DCS: usize = 256;

/// What a program asked, or a change of mode the session follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// `CSI ? 996 n`: report the colour scheme now.
    SchemeQuery,
    /// `CSI ? 2031 $ p`: report whether mode 2031 is set.
    SchemeModeQuery,
    /// `CSI ? 2031 h` or `l`: report every change of colour scheme from now on, or stop.
    Subscribe(bool),
    /// `CSI ? 1049 h` or `l`: the alternate screen shows, or the main screen again.
    AltScreen(bool),
    /// `ESC c`: the terminal was reset, which ends a subscription and clears the keyboard flags.
    Reset,
    /// `CSI ? u`: report the keyboard flags.
    KeyboardQuery,
    /// `CSI > Ps u`: push these keyboard flags.
    KeyboardPush(u32),
    /// `CSI < Ps u`: pop this many keyboard flags.
    KeyboardPop(u32),
    /// `CSI = Ps ; Pm u`: set the keyboard flags to Ps, add them or remove them, as Pm says.
    KeyboardSet(u32, u32),
    /// DECRQSS: report the setting named, such as `m` for the graphic rendition.
    Setting(Vec<u8>),
    /// XTGETTCAP: report each of these capabilities, named in hex.
    Capabilities(Vec<Vec<u8>>),
}

impl Request {
    /// Whether the answer reads the terminal, such as the rendition the output before the query
    /// set: it is right only with that output parsed, and none after it.
    pub fn reads_terminal(&self) -> bool {
        matches!(self, Request::Setting(_))
    }
}

/// The reply to `SchemeQuery`, and the notice sent to subscribers when the scheme changes.
pub fn scheme_report(dark: bool) -> &'static [u8] {
    if dark {
        b"\x1b[?997;1n"
    } else {
        b"\x1b[?997;2n"
    }
}

/// The reply to `SchemeModeQuery`.
pub fn mode_report(subscribed: bool) -> &'static [u8] {
    if subscribed {
        b"\x1b[?2031;1$y"
    } else {
        b"\x1b[?2031;2$y"
    }
}

/// The reply to XTGETTCAP for one capability, named in hex as the program asked: its value, also
/// in hex, or that Twominal doesn't have it. `clipboard_writes` says whether programs may write
/// the clipboard (SEC-05), which is what `Ms` stands for.
///
/// Only a name in hex is echoed, so the reply carries nothing else the program wrote (SEC-05).
pub fn capability_report(hex_name: &[u8], clipboard_writes: bool) -> Vec<u8> {
    let name = decode_hex(hex_name);
    let found = name
        .as_deref()
        .and_then(|name| capability(name, clipboard_writes));
    let mut reply = Vec::from(match found {
        Some(_) => b"\x1bP1+r".as_slice(),
        None => b"\x1bP0+r",
    });
    if name.is_some() {
        reply.extend(hex_name.to_ascii_uppercase());
    }
    if let Some(Some(value)) = found {
        reply.push(b'=');
        reply.extend(encode_hex(value.as_bytes()));
    }
    reply.extend(b"\x1b\\");
    reply
}

/// What Twominal reports for a capability Vim or Neovim looks for, in terminfo's notation, with
/// `None` for one that is simply there.
fn capability(name: &[u8], clipboard_writes: bool) -> Option<Option<&'static str>> {
    Some(match name {
        // True colour.
        b"Tc" | b"RGB" => None,
        b"setrgbf" => Some(r"\E[38:2::%p1%d:%p2%d:%p3%dm"),
        b"setrgbb" => Some(r"\E[48:2::%p1%d:%p2%d:%p3%dm"),
        // Underline styles, such as curly, and underline colours.
        b"Su" => None,
        b"Smulx" => Some(r"\E[4:%p1%dm"),
        b"Setulc" => Some(r"\E[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm"),
        // Cursor shapes.
        b"Ss" => Some(r"\E[%p1%d q"),
        b"Se" => Some(r"\E[0 q"),
        // Synchronized updates.
        b"Sync" => Some(r"\E[?2026%?%p1%{1}%-%tl%eh%;"),
        // Clipboard writes (OSC 52), unless they are turned off.
        b"Ms" if clipboard_writes => Some(r"\E]52;%p1%s;%p2%s\007"),
        _ => return None,
    })
}

fn decode_hex(hex: &[u8]) -> Option<Vec<u8>> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
    Some(
        hex.chunks(2)
            .map(|pair| digit(pair[0]) << 4 | digit(pair[1]))
            .collect(),
    )
}

fn encode_hex(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .collect()
}

/// Filters the output of one pseudo-terminal.
#[derive(Debug, Default)]
pub struct QueryFilter {
    held: Vec<u8>,
}

enum Scan {
    /// The bytes end before it is clear what the sequence is.
    Incomplete,
    /// Not ours: let this many bytes through and look on from there.
    Other(usize),
    /// Ours, answered by the session: take this many bytes out.
    Taken(usize),
    /// Ours, but also for the parser: let this many bytes through.
    Noted(usize),
}

impl QueryFilter {
    /// Whether part of a sequence is held back from earlier output.
    pub fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// Appends `input` to `out` without the queries the session answers, and adds each request
    /// to `requests` in the order they came. Returns how much of `input` it took: all of it,
    /// unless it stopped right after a query that reads the terminal
    /// ([`Request::reads_terminal`]). The rest is for another call, once that is answered.
    pub fn filter(
        &mut self,
        input: &[u8],
        out: &mut Vec<u8>,
        requests: &mut Vec<Request>,
    ) -> usize {
        let held = self.held.len();
        let joined;
        let bytes = if held == 0 {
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
                return input.len();
            };
            out.extend_from_slice(&bytes[i..i + esc]);
            i += esc;
            match scan(&bytes[i..], requests) {
                Scan::Incomplete => {
                    self.held.extend_from_slice(&bytes[i..]);
                    return input.len();
                }
                Scan::Other(len) | Scan::Noted(len) => {
                    out.extend_from_slice(&bytes[i..i + len]);
                    i += len;
                }
                Scan::Taken(len) => {
                    i += len;
                    if requests.last().is_some_and(Request::reads_terminal) {
                        // What was held is incomplete, so the query ends in `input`.
                        return i - held;
                    }
                }
            }
        }
        input.len()
    }
}

/// Looks at the sequence starting at `bytes[0]`, an ESC, adding what it finds to `requests`.
fn scan(bytes: &[u8], requests: &mut Vec<Request>) -> Scan {
    match bytes.get(1) {
        None => Scan::Incomplete,
        Some(b'c') => {
            requests.push(Request::Reset);
            Scan::Noted(2)
        }
        Some(b'[') => scan_csi(bytes, requests),
        Some(b'P') => scan_dcs(bytes, requests),
        Some(_) => Scan::Other(1),
    }
}

/// Looks at a control sequence: ours start `CSI ?`, `CSI >`, `CSI <` or `CSI =`, and have
/// numeric parameters.
fn scan_csi(bytes: &[u8], requests: &mut Vec<Request>) -> Scan {
    let lead = match bytes.get(2) {
        None => return Scan::Incomplete,
        Some(&lead @ (b'?' | b'>' | b'<' | b'=')) => lead,
        Some(_) => return Scan::Other(2),
    };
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
    let request = match (lead, last) {
        (b'?', b'n') if params == b"996" => Request::SchemeQuery,
        (b'?', b'$') if params == b"2031" => match bytes.get(end + 1) {
            None => return Scan::Incomplete,
            Some(b'p') => {
                requests.push(Request::SchemeModeQuery);
                return Scan::Taken(end + 2);
            }
            Some(_) => return Scan::Other(end + 1),
        },
        (b'?', b'h' | b'l') => {
            let on = last == b'h';
            let before = requests.len();
            for mode in params.split(|&b| b == b';') {
                match mode {
                    b"2031" => requests.push(Request::Subscribe(on)),
                    b"1049" => requests.push(Request::AltScreen(on)),
                    _ => {}
                }
            }
            return match requests.len() > before {
                true => Scan::Noted(end + 1),
                false => Scan::Other(end + 1),
            };
        }
        (b'?', b'u') if params.is_empty() => Request::KeyboardQuery,
        (b'>', b'u') => Request::KeyboardPush(param(params, 0, 0)),
        (b'<', b'u') => Request::KeyboardPop(param(params, 0, 1)),
        (b'=', b'u') => Request::KeyboardSet(param(params, 0, 0), param(params, 1, 1)),
        _ => return Scan::Other(end),
    };
    requests.push(request);
    Scan::Taken(end + 1)
}

/// The parameter at `index`, or `default` when it is missing or 0, as alacritty_terminal reads
/// them.
fn param(params: &[u8], index: usize, default: u32) -> u32 {
    params
        .split(|&b| b == b';')
        .nth(index)
        .and_then(|param| std::str::from_utf8(param).ok()?.parse().ok())
        .filter(|&value| value != 0)
        .unwrap_or(default)
}

/// Looks at a device control string: ours are DECRQSS (`DCS $ q Pt ST`) and XTGETTCAP
/// (`DCS + q Pt ST`).
fn scan_dcs(bytes: &[u8], requests: &mut Vec<Request>) -> Scan {
    let setting = match bytes.get(2) {
        None => return Scan::Incomplete,
        Some(b'$') => true,
        Some(b'+') => false,
        Some(_) => return Scan::Other(2),
    };
    match bytes.get(3) {
        None => return Scan::Incomplete,
        Some(b'q') => {}
        Some(_) => return Scan::Other(3),
    }
    let mut end = 4;
    loop {
        match bytes.get(end) {
            None => return Scan::Incomplete,
            Some(&ESC) => break,
            // A control character ends the string some other way: it isn't ours after all.
            Some(&b) if b < 0x20 => return Scan::Other(end),
            Some(_) => {
                end += 1;
                if end > MAX_HELD_DCS {
                    return Scan::Other(end);
                }
            }
        }
    }
    // Only ST, `ESC \`, ends the string; any other ESC starts a sequence of its own.
    match bytes.get(end + 1) {
        None => return Scan::Incomplete,
        Some(b'\\') => {}
        Some(_) => return Scan::Other(end),
    }
    let body = &bytes[4..end];
    requests.push(match setting {
        true => Request::Setting(body.to_vec()),
        false => Request::Capabilities(body.split(|&b| b == b';').map(<[u8]>::to_vec).collect()),
    });
    Scan::Taken(end + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Vec<Request>) {
        let mut filter = QueryFilter::default();
        let (mut out, mut requests) = (Vec::new(), Vec::new());
        for chunk in chunks {
            let mut rest = *chunk;
            while !rest.is_empty() {
                rest = &rest[filter.filter(rest, &mut out, &mut requests)..];
            }
        }
        (out, requests)
    }

    #[test]
    fn everything_else_passes_untouched() {
        let stream: &[u8] = b"plain \x1b[1;31mred\x1b[0m \x1b]11;?\x1b\\ \x1b\x1b[?1047h\x1b[?25l\
            \x1b[?996;1n\x1b[?20311h\x1b[?2031$q\x1b[996n\x1b[?1$p\x1b[u\x1b[>4;2m\x1b[?1u\x1b[>q\
            \x1b[=c\x1b[<0;5;7M\x1b[>1:2u\x1bPq#0;2;0;0;0\x1b\\\x1bP1$r0m\x1b\\\x1bP$p\x1b\\\x1b7\
            \xe4\xb8\xad";
        let (out, requests) = run(&[stream]);
        assert_eq!(out, stream);
        assert_eq!(requests, []);
    }

    #[test]
    fn colour_scheme_queries_are_taken_out_and_reported() {
        let (out, requests) = run(&[b"a\x1b[?996nb\x1b[?2031$pc"]);
        assert_eq!(out, b"abc");
        assert_eq!(requests, [Request::SchemeQuery, Request::SchemeModeQuery]);
    }

    #[test]
    fn modes_and_resets_are_noted_and_left_for_the_parser() {
        let stream: &[u8] = b"\x1b[?2031h\x1b[?1049h\x1b[?1049;2031l\x1b[?25;1049h\x1bc";
        let (out, requests) = run(&[stream]);
        assert_eq!(out, stream);
        assert_eq!(
            requests,
            [
                Request::Subscribe(true),
                Request::AltScreen(true),
                Request::AltScreen(false),
                Request::Subscribe(false),
                Request::AltScreen(true),
                Request::Reset
            ]
        );
    }

    #[test]
    fn keyboard_flags_are_taken_out_and_reported() {
        let (out, requests) =
            run(&[b"a\x1b[?ub\x1b[>1uc\x1b[>ud\x1b[<ue\x1b[<3uf\x1b[=5;2ug\x1b[=1uh\x1b[=0;0u"]);
        assert_eq!(out, b"abcdefgh");
        assert_eq!(
            requests,
            [
                Request::KeyboardQuery,
                Request::KeyboardPush(1),
                Request::KeyboardPush(0),
                Request::KeyboardPop(1),
                Request::KeyboardPop(3),
                Request::KeyboardSet(5, 2),
                Request::KeyboardSet(1, 1),
                Request::KeyboardSet(0, 1),
            ]
        );
    }

    #[test]
    fn settings_and_capabilities_are_taken_out_and_reported() {
        let (out, requests) =
            run(&[b"a\x1b[0m\x1b[4:3m\x1bP$qm\x1b\\b\x1bP$q q\x1b\\c\x1bP+q5463;524742\x1b\\d"]);
        assert_eq!(out, b"a\x1b[0m\x1b[4:3mbcd");
        assert_eq!(
            requests,
            [
                Request::Setting(b"m".to_vec()),
                Request::Setting(b" q".to_vec()),
                Request::Capabilities(vec![b"5463".to_vec(), b"524742".to_vec()]),
            ]
        );
    }

    #[test]
    fn the_filter_stops_after_a_query_that_reads_the_terminal() {
        let mut filter = QueryFilter::default();
        let (mut out, mut requests) = (Vec::new(), Vec::new());
        let input = b"a\x1b[?u\x1b[4:3m\x1bP$qm\x1b\\\x1b[0mb\x1bP$q q\x1b\\";
        let took = filter.filter(input, &mut out, &mut requests);
        assert_eq!(&input[took..], b"\x1b[0mb\x1bP$q q\x1b\\");
        assert_eq!(out, b"a\x1b[4:3m");
        assert_eq!(
            requests,
            [Request::KeyboardQuery, Request::Setting(b"m".to_vec())]
        );
        let rest = &input[took..];
        assert_eq!(filter.filter(rest, &mut out, &mut requests), rest.len());
        assert_eq!(out, b"a\x1b[4:3m\x1b[0mb");
        assert_eq!(requests.len(), 3);
        // Split across reads, it stops as soon as the query ends.
        filter.filter(b"\x1bP$", &mut out, &mut requests);
        assert_eq!(filter.filter(b"qm\x1b\\c", &mut out, &mut requests), 4);
        // Others don't stop it.
        let input = b"\x1b[?996n\x1bP+q5463\x1b\\d";
        assert_eq!(filter.filter(input, &mut out, &mut requests), input.len());
        assert!(!Request::Capabilities(vec![]).reads_terminal());
    }

    #[test]
    fn a_string_ended_any_other_way_is_not_ours() {
        // BEL doesn't end a device control string, and a new ESC sequence cuts it short.
        let stream: &[u8] = b"\x1bP$qm\x07x\x1bP+q544E\x1b[0m";
        let (out, requests) = run(&[stream]);
        assert_eq!(out, stream);
        assert_eq!(requests, []);
        // The sequence that cut it short is looked at in its own right.
        let (out, requests) = run(&[b"\x1bP$qm\x1b[?996n"]);
        assert_eq!(out, b"\x1bP$qm");
        assert_eq!(requests, [Request::SchemeQuery]);
    }

    #[test]
    fn sequences_split_across_reads_are_found() {
        let stream: &[u8] = b"x\x1b[?2031h\x1b[1my\x1b[?996n\x1b[?2031$p\x1bcz\x1b[?2031l\
            \x1b[?u\x1b[>1u\x1b[?1049h\x1b[<u\x1b[=1;3u\x1bP$qm\x1b\\\x1bP+q5463\x1b\\w";
        let whole = run(&[stream]);
        assert_eq!(
            whole.0,
            b"x\x1b[?2031h\x1b[1my\x1bcz\x1b[?2031l\x1b[?1049hw".as_slice()
        );
        assert_eq!(whole.1.len(), 12);
        for split in 0..=stream.len() {
            let (a, b) = stream.split_at(split);
            assert_eq!(run(&[a, b]), whole, "split at {split}");
        }
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(run(&bytes), whole, "one byte at a time");
    }

    #[test]
    fn only_a_possible_match_is_held_back() {
        let mut filter = QueryFilter::default();
        let (mut out, mut requests) = (Vec::new(), Vec::new());
        filter.filter(b"a\x1b[38;2;1", &mut out, &mut requests);
        assert_eq!(out, b"a\x1b[38;2;1", "not ours: nothing waits");
        assert!(!filter.holding());
        filter.filter(b"\x1b[?99", &mut out, &mut requests);
        assert!(filter.holding());
        filter.filter(b"7n", &mut out, &mut requests);
        assert!(!filter.holding());
        filter.filter(b"\x1bP+q54", &mut out, &mut requests);
        assert!(filter.holding());
        filter.filter(b"63\x1b", &mut out, &mut requests);
        assert!(filter.holding());
        filter.filter(b"\\", &mut out, &mut requests);
        assert!(!filter.holding());
        assert_eq!(out, b"a\x1b[38;2;1\x1b[?997n");

        let long = [b"\x1b[?".as_slice(), &[b'1'; 40]].concat();
        let (out, _) = run(&[&long]);
        assert_eq!(out, long, "too long to be ours");
        let long = [b"\x1bP+q".as_slice(), &[b'4'; 400], b"\x1b\\"].concat();
        let (out, requests) = run(&[&long]);
        assert_eq!(out, long, "too long to be ours");
        assert_eq!(requests, []);
    }

    #[test]
    fn replies() {
        assert_eq!(scheme_report(true), b"\x1b[?997;1n");
        assert_eq!(scheme_report(false), b"\x1b[?997;2n");
        assert_eq!(mode_report(true), b"\x1b[?2031;1$y");
        assert_eq!(mode_report(false), b"\x1b[?2031;2$y");
    }

    fn hex(text: &str) -> Vec<u8> {
        encode_hex(text.as_bytes())
    }

    #[test]
    fn capabilities_are_reported_in_hex() {
        assert_eq!(capability_report(&hex("Tc"), true), b"\x1bP1+r5463\x1b\\");
        assert_eq!(
            capability_report(b"536d756c78", true),
            [
                b"\x1bP1+r536D756C78=".as_slice(),
                &hex(r"\E[4:%p1%dm"),
                b"\x1b\\"
            ]
            .concat(),
            "the name comes back as asked, in capitals"
        );
        assert_eq!(
            capability_report(&hex("kbs"), true),
            b"\x1bP0+r6B6273\x1b\\"
        );
    }

    #[test]
    fn programs_learn_clipboard_writes_work_only_while_they_do() {
        let on = capability_report(&hex("Ms"), true);
        assert!(on.starts_with(b"\x1bP1+r4D73="), "{on:?}");
        assert_eq!(capability_report(&hex("Ms"), false), b"\x1bP0+r4D73\x1b\\");
    }

    #[test]
    fn only_a_name_in_hex_is_echoed() {
        for name in [b"".as_slice(), b"546", b"5x", b"+5", b"\x1b[0n", b"\r"] {
            assert_eq!(capability_report(name, true), b"\x1bP0+r\x1b\\", "{name:?}");
        }
    }
}
