//! Checks that the frontend's cell widths (`src/js/cell-width.js`) are the Terminal Core's: the
//! smart command line lays out its own text, which must take the cells the same characters take
//! in the grid (TERM-06). alacritty_terminal measures characters with `unicode-width`.
//!
//! On a mismatch, the test prints the table to put in the JS file in place of the generated part.

use unicode_width::UnicodeWidthChar;

const JS: &str = include_str!("../../../src/js/cell-width.js");
const BEGIN: &str = "// BEGIN GENERATED";
const END: &str = "// END GENERATED";

/// Inclusive ranges of code points.
type Ranges = Vec<(u32, u32)>;

/// The code points of each width other than 1, by the name of their table.
fn ranges() -> Vec<(&'static str, Ranges)> {
    let mut tables: Vec<(&str, Option<usize>, Ranges)> = vec![
        ("CONTROL", None, Vec::new()),
        ("ZERO", Some(0), Vec::new()),
        ("WIDE", Some(2), Vec::new()),
    ];
    for code in 0..=0x10ffffu32 {
        // Surrogates are no characters; they take the default width.
        let Some(c) = char::from_u32(code) else {
            continue;
        };
        let width = c.width();
        for (_, wanted, ranges) in &mut tables {
            if width != *wanted {
                continue;
            }
            match ranges.last_mut() {
                Some((_, end)) if *end + 1 == code => *end = code,
                _ => ranges.push((code, code)),
            }
        }
    }
    tables
        .into_iter()
        .map(|(name, _, ranges)| (name, ranges))
        .collect()
}

/// The generated part of the JS file.
fn generated() -> String {
    let mut text = format!("{BEGIN} by `cargo test cell_widths` from unicode-width.\n");
    for (name, ranges) in ranges() {
        text.push_str(&format!("const {name} = [\n"));
        for chunk in ranges.chunks(6) {
            let pairs: Vec<String> = chunk
                .iter()
                .map(|(start, end)| format!("0x{start:x}, 0x{end:x},"))
                .collect();
            text.push_str(&format!("  {}\n", pairs.join(" ")));
        }
        text.push_str("];\n");
    }
    text.push_str(END);
    text
}

#[test]
fn the_frontend_measures_cells_like_the_terminal_core() {
    let current = JS.find(BEGIN).and_then(|start| {
        JS[start..]
            .find(END)
            .map(|len| &JS[start..start + len + END.len()])
    });
    let expected = generated();
    if current != Some(expected.as_str()) {
        panic!(
            "src/js/cell-width.js is out of date. Replace its generated part with:\n\n{expected}\n"
        );
    }
}
