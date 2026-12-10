//! The colours of Settings and Theme: the Dark and Light themes, a higher-contrast variant of each
//! (THM-08), and the user's overrides (THM-09).
//!
//! Every surface takes its colours from here (THM-03). The page gets them as CSS custom
//! properties named after the tokens below (`--term-bg`, `--ansi-1`, …). The window paints its
//! background with them, and sessions use them to answer programs' colour queries (THM-06).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Serialize, Serializer};


#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Contrast {
    Normal,
    More,
}

/// A colour with alpha, written `#rrggbb`, or `#rrggbbaa` when it is translucent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    /// An opaque colour from `0xRRGGBB`.
    const fn from_rgb(hex: u32) -> Self {
        Self::from_rgba(hex << 8 | 0xff)
    }

    /// A colour from `0xRRGGBBAA`.
    const fn from_rgba(hex: u32) -> Self {
        Self {
            r: (hex >> 24) as u8,
            g: (hex >> 16) as u8,
            b: (hex >> 8) as u8,
            a: hex as u8,
        }
    }

    /// Parses `#rrggbb` or `#rrggbbaa`.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix('#')?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            6 => Some(Self::from_rgb(value)),
            8 => Some(Self::from_rgba(value)),
            _ => None,
        }
    }

    /// WCAG 2.2 relative luminance, ignoring alpha. The tests hold every theme to THM-05 with it.
    #[cfg(test)]
    fn luminance(self) -> f64 {
        let channel = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG 2.2 contrast ratio between two opaque colours, from 1 to 21.
    #[cfg(test)]
    fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn rgb(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)?;
        if self.a != 0xff {
            write!(f, "{:02x}", self.a)?;
        }
        Ok(())
    }
}

impl Serialize for Rgba {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

const fn rgb(hex: u32) -> Rgba {
    Rgba::from_rgb(hex)
}

const fn rgba(hex: u32) -> Rgba {
    Rgba::from_rgba(hex)
}

/// Dark, the theme of a dark OS. Text and the chromatic colours meet WCAG 2.2 AA (THM-05).
#[rustfmt::skip]
const DARK: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0x16181d)),
    ("term-fg", rgb(0xd9dce3)),
    ("chrome", rgb(0x1e2128)),
    ("chrome-hover", rgb(0x262a33)),
    ("line", rgb(0x2c303a)),
    ("control", rgb(0x6b7180)),
    ("muted", rgb(0x8a90a0)),
    ("cursor", rgb(0xe8b04a)),
    ("cursor-text", rgb(0x16181d)),
    ("selection", rgba(0xe8b04a47)),
    ("match", rgba(0x6fcbd638)),
    ("match-focused", rgba(0x6fcbd680)),
    ("link", rgb(0x9cbeff)),
    ("error", rgb(0xf0717a)),
    ("dialog-bg", rgb(0x1e2128)),
    ("shadow", rgba(0x00000073)),
    ("suggestion", rgb(0x6b7180)),
    ("syntax-command", rgb(0x8bd49c)),
    ("syntax-keyword", rgb(0xc795ee)),
    ("syntax-option", rgb(0x6fcbd6)),
    ("syntax-string", rgb(0xe8c46a)),
    ("syntax-variable", rgb(0xf2a66e)),
    ("syntax-operator", rgb(0x7aa7f5)),
    ("syntax-comment", rgb(0x8a90a0)),
    ("syntax-error", rgb(0xf0717a)),
    ("ansi-0", rgb(0x2a2e37)),
    ("ansi-1", rgb(0xf0717a)),
    ("ansi-2", rgb(0x8bd49c)),
    ("ansi-3", rgb(0xe8c46a)),
    ("ansi-4", rgb(0x7aa7f5)),
    ("ansi-5", rgb(0xc795ee)),
    ("ansi-6", rgb(0x6fcbd6)),
    ("ansi-7", rgb(0xc9cdd6)),
    ("ansi-8", rgb(0x5c6370)),
    ("ansi-9", rgb(0xff8f96)),
    ("ansi-10", rgb(0xa6e3b4)),
    ("ansi-11", rgb(0xf5d88a)),
    ("ansi-12", rgb(0x9cbeff)),
    ("ansi-13", rgb(0xddb2ff)),
    ("ansi-14", rgb(0x93dee7)),
    ("ansi-15", rgb(0xf2f4f8)),
];

/// Light, the theme of a light OS. Every token of `DARK`, and only those.
#[rustfmt::skip]
const LIGHT: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0xf6f7f9)),
    ("term-fg", rgb(0x23262e)),
    ("chrome", rgb(0xe9ebef)),
    ("chrome-hover", rgb(0xdfe2e8)),
    ("line", rgb(0xd3d7de)),
    ("control", rgb(0x7a8090)),
    ("muted", rgb(0x5e6472)),
    ("cursor", rgb(0x9a6a00)),
    ("cursor-text", rgb(0xf6f7f9)),
    ("selection", rgba(0x9a6a0033)),
    ("match", rgba(0x137c8729)),
    ("match-focused", rgba(0x137c8761)),
    ("link", rgb(0x2f5fc4)),
    ("error", rgb(0xc4323f)),
    ("dialog-bg", rgb(0xf6f7f9)),
    ("shadow", rgba(0x14182033)),
    ("suggestion", rgb(0x7a8090)),
    ("syntax-command", rgb(0x2f7d3d)),
    ("syntax-keyword", rgb(0x8e44b8)),
    ("syntax-option", rgb(0x137c87)),
    ("syntax-string", rgb(0x8a6200)),
    ("syntax-variable", rgb(0xa8521a)),
    ("syntax-operator", rgb(0x2f5fc4)),
    ("syntax-comment", rgb(0x5e6472)),
    ("syntax-error", rgb(0xc4323f)),
    ("ansi-0", rgb(0x23262e)),
    ("ansi-1", rgb(0xc4323f)),
    ("ansi-2", rgb(0x2f7d3d)),
    ("ansi-3", rgb(0x8a6200)),
    ("ansi-4", rgb(0x2f5fc4)),
    ("ansi-5", rgb(0x8e44b8)),
    ("ansi-6", rgb(0x137c87)),
    ("ansi-7", rgb(0x6b7180)),
    ("ansi-8", rgb(0x8a90a0)),
    ("ansi-9", rgb(0xd9434f)),
    ("ansi-10", rgb(0x3a8f4a)),
    ("ansi-11", rgb(0xa07400)),
    ("ansi-12", rgb(0x3f70d8)),
    ("ansi-13", rgb(0xa055cc)),
    ("ansi-14", rgb(0x1a8f9b)),
    ("ansi-15", rgb(0x3a3f4b)),
];

/// Dark with Increase Contrast on (THM-08): a deeper background, brighter text and colours, and
/// stronger borders. Laid over `DARK`.
#[rustfmt::skip]
const DARK_MORE: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0x0b0c0f)),
    ("term-fg", rgb(0xf5f7fa)),
    ("chrome", rgb(0x15171c)),
    ("chrome-hover", rgb(0x20232a)),
    ("line", rgb(0x4a505c)),
    ("control", rgb(0x9aa1ae)),
    ("muted", rgb(0xb4bac6)),
    ("cursor", rgb(0xffc457)),
    ("cursor-text", rgb(0x0b0c0f)),
    ("selection", rgba(0xffc45759)),
    ("match", rgba(0x84dbe547)),
    ("match-focused", rgba(0x84dbe599)),
    ("link", rgb(0xb4d0ff)),
    ("error", rgb(0xff8a92)),
    ("dialog-bg", rgb(0x15171c)),
    ("shadow", rgba(0x000000a6)),
    ("suggestion", rgb(0x9aa1ae)),
    ("syntax-command", rgb(0x9de3ad)),
    ("syntax-keyword", rgb(0xd7aaf7)),
    ("syntax-option", rgb(0x84dbe5)),
    ("syntax-string", rgb(0xf5d27a)),
    ("syntax-variable", rgb(0xf7b685)),
    ("syntax-operator", rgb(0x94bbff)),
    ("syntax-comment", rgb(0xb4bac6)),
    ("syntax-error", rgb(0xff8a92)),
    ("ansi-0", rgb(0x3a3f4a)),
    ("ansi-1", rgb(0xff8a92)),
    ("ansi-2", rgb(0x9de3ad)),
    ("ansi-3", rgb(0xf5d27a)),
    ("ansi-4", rgb(0x94bbff)),
    ("ansi-5", rgb(0xd7aaf7)),
    ("ansi-6", rgb(0x84dbe5)),
    ("ansi-7", rgb(0xdde0e7)),
    ("ansi-8", rgb(0x8a90a0)),
    ("ansi-9", rgb(0xffa3a9)),
    ("ansi-10", rgb(0xb8f0c5)),
    ("ansi-11", rgb(0xfae39e)),
    ("ansi-12", rgb(0xb4d0ff)),
    ("ansi-13", rgb(0xe6c4ff)),
    ("ansi-14", rgb(0xa8eaf1)),
    ("ansi-15", rgb(0xffffff)),
];

/// Light with Increase Contrast on (THM-08): a white background, near-black text, darker colours
/// and stronger borders. Laid over `LIGHT`.
#[rustfmt::skip]
const LIGHT_MORE: &[(&str, Rgba)] = &[
    ("term-bg", rgb(0xffffff)),
    ("term-fg", rgb(0x0d0f13)),
    ("chrome", rgb(0xeceef2)),
    ("chrome-hover", rgb(0xe0e3e9)),
    ("line", rgb(0x9097a3)),
    ("control", rgb(0x5d6370)),
    ("muted", rgb(0x3e4350)),
    ("cursor", rgb(0x6e4b00)),
    ("cursor-text", rgb(0xffffff)),
    ("selection", rgba(0x6e4b0047)),
    ("match", rgba(0x0b5f6833)),
    ("match-focused", rgba(0x0b5f6866)),
    ("link", rgb(0x1d48a8)),
    ("error", rgb(0xa8202c)),
    ("dialog-bg", rgb(0xffffff)),
    ("shadow", rgba(0x14182040)),
    ("suggestion", rgb(0x5d6370)),
    ("syntax-command", rgb(0x1f6a2d)),
    ("syntax-keyword", rgb(0x74309b)),
    ("syntax-option", rgb(0x0b5f68)),
    ("syntax-string", rgb(0x6e4b00)),
    ("syntax-variable", rgb(0x8a3f0f)),
    ("syntax-operator", rgb(0x1d48a8)),
    ("syntax-comment", rgb(0x3e4350)),
    ("syntax-error", rgb(0xa8202c)),
    ("ansi-0", rgb(0x0d0f13)),
    ("ansi-1", rgb(0xa8202c)),
    ("ansi-2", rgb(0x1f6a2d)),
    ("ansi-3", rgb(0x6e4b00)),
    ("ansi-4", rgb(0x1d48a8)),
    ("ansi-5", rgb(0x74309b)),
    ("ansi-6", rgb(0x0b5f68)),
    ("ansi-7", rgb(0x4f5563)),
    ("ansi-8", rgb(0x5d6370)),
    ("ansi-9", rgb(0xb8303c)),
    ("ansi-10", rgb(0x25753a)),
    ("ansi-11", rgb(0x7d5800)),
    ("ansi-12", rgb(0x2a56b8)),
    ("ansi-13", rgb(0x8239aa)),
    ("ansi-14", rgb(0x0f6c76)),
    ("ansi-15", rgb(0x23262e)),
];

/// Whether `name` is a colour token every theme has, such as `term-bg` or `ansi-1`, which the
/// settings file can override (THM-09).
pub fn is_token(name: &str) -> bool {
    DARK.iter().any(|(token, _)| *token == name)
}

/// Every colour of a theme, by token name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Palette(BTreeMap<&'static str, Rgba>);

impl Palette {
    /// The colours of `theme` at `contrast`, with the user's `overrides` for that theme on top.
    /// An override that names no token or isn't a colour is skipped, so the theme's own colour
    /// stays (SET-03).
    pub fn new(theme: Theme, contrast: Contrast, overrides: &BTreeMap<String, String>) -> Self {
        let (base, more) = match theme {
            Theme::Dark => (DARK, DARK_MORE),
            Theme::Light => (LIGHT, LIGHT_MORE),
        };
        let mut colors: BTreeMap<&'static str, Rgba> = base.iter().copied().collect();
        if contrast == Contrast::More {
            colors.extend(more.iter().copied());
        }
        for (name, value) in overrides {
            let token = colors.keys().copied().find(|token| *token == name.as_str());
            if let (Some(token), Some(color)) = (token, Rgba::parse(value.trim())) {
                colors.insert(token, color);
            }
        }
        Self(colors)
    }

    /// The colour of a token. Every theme has all of them.
    pub fn get(&self, token: &str) -> Rgba {
        self.0
            .get(token)
            .copied()
            .unwrap_or_else(|| panic!("no colour {token}"))
    }

    /// The colours programs see (THM-06), as plain data for the Terminal Core.
    pub fn terminal(&self) -> TerminalColors {
        TerminalColors {
            fg: self.get("term-fg").rgb(),
            bg: self.get("term-bg").rgb(),
            cursor: self.get("cursor").rgb(),
            ansi: std::array::from_fn(|n| self.get(&format!("ansi-{n}")).rgb()),
        }
    }
}

/// The colours programs see when they ask for them (OSC 4, 10, 11 and 12), as red, green and
/// blue: plain data the Session hands the Terminal Core (ARC-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalColors {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub cursor: [u8; 3],
    /// The 16 named colours.
    pub ansi: [[u8; 3]; 16],
}

#[cfg(test)]
mod tests {
    use super::*;

    const VARIANTS: [(Theme, Contrast); 4] = [
        (Theme::Dark, Contrast::Normal),
        (Theme::Light, Contrast::Normal),
        (Theme::Dark, Contrast::More),
        (Theme::Light, Contrast::More),
    ];

    fn palette(theme: Theme, contrast: Contrast) -> Palette {
        Palette::new(theme, contrast, &BTreeMap::new())
    }

    /// Each pair THM-05 measures (plus readable UI text), with the ratio it needs.
    fn checked_pairs() -> Vec<(String, &'static str, f64)> {
        let mut pairs: Vec<(String, &'static str, f64)> = vec![
            // Default text.
            ("term-fg".into(), "term-bg", 4.5),
            ("term-fg".into(), "chrome", 4.5),
            ("term-fg".into(), "dialog-bg", 4.5),
            // Secondary text, links and errors are still text.
            ("muted".into(), "term-bg", 4.5),
            ("muted".into(), "chrome", 4.5),
            ("link".into(), "term-bg", 4.5),
            ("error".into(), "term-bg", 4.5),
            ("error".into(), "dialog-bg", 4.5),
            // Autosuggestions.
            ("suggestion".into(), "term-bg", 3.0),
            // UI controls: input and button borders, and the focus ring.
            ("control".into(), "term-bg", 3.0),
            ("control".into(), "chrome", 3.0),
            ("control".into(), "dialog-bg", 3.0),
            ("cursor".into(), "term-bg", 3.0),
            ("cursor".into(), "chrome", 3.0),
            ("cursor".into(), "dialog-bg", 3.0),
            ("cursor-text".into(), "cursor", 3.0),
        ];
        for token in [
            "command", "keyword", "option", "string", "variable", "operator", "comment", "error",
        ] {
            pairs.push((format!("syntax-{token}"), "term-bg", 3.0));
        }
        // The chromatic terminal colours; 0, 7, 8 and 15 are the grays.
        for n in (1..=6).chain(9..=14) {
            pairs.push((format!("ansi-{n}"), "term-bg", 3.0));
        }
        pairs
    }

    #[test]
    fn every_theme_meets_wcag_aa() {
        for (theme, contrast) in VARIANTS {
            let palette = palette(theme, contrast);
            for (fg, bg, needed) in checked_pairs() {
                let ratio = palette.get(&fg).contrast(palette.get(bg));
                assert!(
                    ratio >= needed,
                    "{theme:?} {contrast:?}: {fg} on {bg} is {ratio:.2}:1, needs {needed}:1"
                );
            }
        }
    }

    #[test]
    fn more_contrast_is_more_contrast() {
        for theme in [Theme::Dark, Theme::Light] {
            let normal = palette(theme, Contrast::Normal);
            let more = palette(theme, Contrast::More);
            let text = more.get("term-fg").contrast(more.get("term-bg"));
            assert!(text >= 7.0, "{theme:?}: text is {text:.2}:1");
            for (fg, bg, _) in checked_pairs() {
                let before = normal.get(&fg).contrast(normal.get(bg));
                let after = more.get(&fg).contrast(more.get(bg));
                assert!(
                    after >= before,
                    "{theme:?}: {fg} on {bg} drops from {before:.2} to {after:.2}"
                );
            }
        }
    }

    #[test]
    fn all_variants_have_the_same_tokens() {
        fn tokens(table: &[(&'static str, Rgba)]) -> Vec<&'static str> {
            let mut names: Vec<&str> = table.iter().map(|(name, _)| *name).collect();
            names.sort_unstable();
            names
        }
        let dark = tokens(DARK);
        assert_eq!(dark.len(), DARK.len(), "no duplicates");
        for table in [LIGHT, DARK_MORE, LIGHT_MORE] {
            assert_eq!(tokens(table), dark);
        }
    }

    #[test]
    fn overrides_replace_single_colours_of_their_theme() {
        let overrides = BTreeMap::from([
            ("term-bg".to_owned(), "#000000".to_owned()),
            ("selection".to_owned(), " #ff000080 ".to_owned()),
            ("no-such-token".to_owned(), "#123456".to_owned()),
            ("ansi-1".to_owned(), "red".to_owned()),
            ("ansi-2".to_owned(), "#12345".to_owned()),
        ]);
        let palette = Palette::new(Theme::Dark, Contrast::More, &overrides);
        assert_eq!(palette.get("term-bg"), rgb(0x000000));
        assert_eq!(palette.get("selection"), rgba(0xff000080));
        assert_eq!(
            palette.get("ansi-1"),
            rgb(0xff8a92),
            "invalid colours are skipped"
        );
        assert_eq!(palette.get("ansi-2"), rgb(0x9de3ad));
        assert_eq!(palette.get("term-fg"), rgb(0xf5f7fa));
        let json = serde_json::to_value(&palette).unwrap();
        assert!(json.get("no-such-token").is_none());
    }

    #[test]
    fn colours_serialize_as_css_hex() {
        let json = serde_json::to_value(palette(Theme::Dark, Contrast::Normal)).unwrap();
        assert_eq!(json["term-bg"], "#16181d");
        assert_eq!(json["selection"], "#e8b04a47");
        assert_eq!(Rgba::parse("#E8B04A"), Some(rgb(0xe8b04a)));
        assert_eq!(Rgba::parse("e8b04a"), None);
        assert_eq!(Rgba::parse("#+8b04a"), None);
    }

    #[test]
    fn terminal_colours_come_from_the_theme() {
        let palette = palette(Theme::Light, Contrast::Normal);
        let terminal = palette.terminal();
        assert_eq!(terminal.bg, palette.get("term-bg").rgb());
        assert_eq!(terminal.fg, palette.get("term-fg").rgb());
        assert_eq!(terminal.cursor, palette.get("cursor").rgb());
        assert_eq!(terminal.ansi[9], palette.get("ansi-9").rgb());
    }
}
