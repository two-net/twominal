//! How typed text matches a candidate (SCL-34): as the start of it exactly, then as its start in
//! any case, then anywhere in it, then as characters in order. Only the best kind of match that
//! any candidate reaches counts. An uppercase letter in the typed text makes every kind
//! case-sensitive. History search (SCL-42) matches the same way.

use std::ops::Range;

/// Kinds of match, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Prefix,
    PrefixIgnoringCase,
    Substring,
    /// The typed characters appear in the candidate in order, with others between them.
    Fuzzy,
}

impl Tier {
    /// The candidate starts with what was typed, so the shared start of several may extend it.
    pub fn is_prefix(self) -> bool {
        self <= Tier::PrefixIgnoringCase
    }
}

pub struct Matcher {
    typed: String,
    folded: String,
    case_sensitive: bool,
}

impl Matcher {
    pub fn new(typed: &str) -> Self {
        Self {
            typed: typed.to_owned(),
            folded: typed.to_lowercase(),
            case_sensitive: typed.chars().any(char::is_uppercase),
        }
    }

    /// How `candidate` matches, or `None`.
    pub fn tier(&self, candidate: &str) -> Option<Tier> {
        if candidate.starts_with(&self.typed) {
            return Some(Tier::Prefix);
        }
        let folded;
        let (candidate, typed) = if self.case_sensitive {
            (candidate, self.typed.as_str())
        } else {
            folded = candidate.to_lowercase();
            if folded.starts_with(&self.folded) {
                return Some(Tier::PrefixIgnoringCase);
            }
            (folded.as_str(), self.folded.as_str())
        };
        if candidate.contains(typed) {
            Some(Tier::Substring)
        } else if in_order(candidate, typed) {
            Some(Tier::Fuzzy)
        } else {
            None
        }
    }

    /// The `items` whose `key` matches as well as the best of them does, no worse than `worst`,
    /// in their order, with that kind of match.
    pub fn best<T>(&self, items: Vec<T>, key: impl Fn(&T) -> &str, worst: Tier) -> (Tier, Vec<T>) {
        let tiers: Vec<Option<Tier>> = items
            .iter()
            .map(|item| self.tier(key(item)).filter(|tier| *tier <= worst))
            .collect();
        let Some(best) = tiers.iter().flatten().min().copied() else {
            return (worst, Vec::new());
        };
        let kept = items
            .into_iter()
            .zip(tiers)
            .filter(|(_, tier)| *tier == Some(best))
            .map(|(item, _)| item)
            .collect();
        (best, kept)
    }

    /// Where `candidate` holds the typed text, as byte ranges of it, for showing the match: the
    /// first place it appears whole, or else each of its characters in order, neighbours joined
    /// into one range. Empty when nothing was typed or it doesn't match. Characters are compared
    /// one by one, in any case unless matching is case-sensitive, so the ranges always fall on
    /// the candidate's own characters.
    pub fn positions(&self, candidate: &str) -> Vec<Range<usize>> {
        let fold = |c: char| {
            if self.case_sensitive {
                c
            } else {
                c.to_lowercase().next().unwrap_or(c)
            }
        };
        let typed: Vec<char> = self.typed.chars().map(fold).collect();
        if typed.is_empty() {
            return Vec::new();
        }
        let chars: Vec<(usize, char)> = candidate.char_indices().collect();
        let end_of = |index: usize| chars.get(index).map_or(candidate.len(), |&(at, _)| at);
        let whole = chars.windows(typed.len()).position(|window| {
            window
                .iter()
                .zip(&typed)
                .all(|(&(_, c), &wanted)| fold(c) == wanted)
        });
        if let Some(start) = whole {
            return std::iter::once(chars[start].0..end_of(start + typed.len())).collect();
        }
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let mut wanted = typed.iter().peekable();
        for (index, &(at, c)) in chars.iter().enumerate() {
            let Some(&&next) = wanted.peek() else { break };
            if fold(c) != next {
                continue;
            }
            wanted.next();
            let end = end_of(index + 1);
            match ranges.last_mut() {
                Some(last) if last.end == at => last.end = end,
                _ => ranges.push(at..end),
            }
        }
        if wanted.peek().is_some() {
            return Vec::new();
        }
        ranges
    }
}

/// Whether the characters of `typed` appear in `candidate` in the same order.
fn in_order(candidate: &str, typed: &str) -> bool {
    let mut chars = candidate.chars();
    typed.chars().all(|wanted| chars.any(|c| c == wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_go_from_exact_start_to_scattered_characters() {
        let matcher = Matcher::new("ma");
        assert_eq!(matcher.tier("main.rs"), Some(Tier::Prefix));
        assert_eq!(matcher.tier("Makefile"), Some(Tier::PrefixIgnoringCase));
        assert_eq!(matcher.tier("format"), Some(Tier::Substring));
        assert_eq!(matcher.tier("FORMAT"), Some(Tier::Substring));
        assert_eq!(matcher.tier("my_app"), Some(Tier::Fuzzy));
        assert_eq!(matcher.tier("am"), None);
        assert_eq!(Matcher::new("").tier("anything"), Some(Tier::Prefix));
    }

    #[test]
    fn an_uppercase_letter_makes_matching_case_sensitive() {
        let matcher = Matcher::new("Ma");
        assert_eq!(matcher.tier("Makefile"), Some(Tier::Prefix));
        assert_eq!(matcher.tier("main.rs"), None);
        assert_eq!(matcher.tier("CMakeLists"), Some(Tier::Substring));
        assert_eq!(matcher.tier("cmake"), None);
        assert_eq!(matcher.tier("My_app"), Some(Tier::Fuzzy));
    }

    #[test]
    fn only_the_best_tier_counts() {
        let matcher = Matcher::new("ma");
        let items = vec!["format", "main.rs", "Makefile", "make.sh"];
        assert_eq!(
            matcher.best(items.clone(), |s| s, Tier::Fuzzy),
            (Tier::Prefix, vec!["main.rs", "make.sh"])
        );
        let items = vec!["format", "Makefile", "my_app"];
        assert_eq!(
            matcher.best(items.clone(), |s| s, Tier::Fuzzy),
            (Tier::PrefixIgnoringCase, vec!["Makefile"])
        );
        assert_eq!(
            matcher.best(vec!["format", "my_app"], |s| s, Tier::Fuzzy),
            (Tier::Substring, vec!["format"])
        );
        assert_eq!(
            matcher.best(vec!["format"], |s| s, Tier::Prefix),
            (Tier::Prefix, vec![])
        );
        assert!(Tier::PrefixIgnoringCase.is_prefix() && !Tier::Substring.is_prefix());
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn positions_show_where_the_typed_text_matched() {
        let matcher = Matcher::new("ma");
        assert_eq!(matcher.positions("git checkout main"), [13..15]);
        assert_eq!(matcher.positions("Makefile"), [0..2]);
        assert_eq!(matcher.positions("my_app"), [0..1, 3..4]);
        assert_eq!(matcher.positions("am"), Vec::<Range<usize>>::new());
        assert_eq!(Matcher::new("").positions("ls"), Vec::<Range<usize>>::new());
        // Neighbours join; ranges fall on whole characters.
        assert_eq!(Matcher::new("gco").positions("git commit"), [0..1, 4..6]);
        assert_eq!(Matcher::new("é").positions("café é"), [3..5]);
        assert_eq!(Matcher::new("ÉT").positions("café ÉTÉ"), [6..9]);
        // An uppercase letter makes it case-sensitive.
        assert_eq!(
            Matcher::new("Ma").positions("make Make"),
            [5..7],
            "not the first, lowercase one"
        );
    }
}
