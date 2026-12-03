//! How typed text matches a candidate (SCL-34): as the start of it exactly, then as its start in
//! any case, then anywhere in it, then as characters in order. Only the best kind of match that
//! any candidate reaches counts. An uppercase letter in the typed text makes every kind
//! case-sensitive.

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
}
