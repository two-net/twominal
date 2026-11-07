//! Installed fonts (SI-06).
//!
//! Glyphs the chosen font lacks (emoji, CJK, symbols, Powerline and Nerd Font icons) are drawn
//! by the webview, which falls back through the system's font cascade on its own.

use serde::Serialize;

/// An installed monospaced family and the real faces it has, so the renderer knows when bold
/// must be synthesized (FNT-11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Family {
    pub name: String,
    /// Some face of the family is bold.
    pub bold: bool,
    /// Some face of the family is italic.
    pub italic: bool,
}

/// The families of all installed monospaced fonts, sorted by name. Hidden system families (names
/// starting with `.`) are left out.
#[cfg(target_os = "macos")]
pub fn monospaced_families() -> Vec<Family> {
    use std::collections::BTreeMap;

    use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString};
    use objc2_core_text::{
        kCTFontFamilyNameAttribute, kCTFontSymbolicTrait, kCTFontTraitsAttribute, CTFontCollection,
        CTFontDescriptor, CTFontSymbolicTraits,
    };

    // SAFETY: CoreText is thread-safe; the attribute keys are immutable statics, and each
    // descriptor attribute is checked for its documented type before use.
    let descriptors =
        unsafe { CTFontCollection::from_available_fonts(None).matching_font_descriptors() };
    let Some(descriptors) = descriptors else {
        return Vec::new();
    };
    let descriptors =
        unsafe { CFRetained::cast_unchecked::<CFArray<CTFontDescriptor>>(descriptors) };

    // Each face's family and traits, gathered per family: (monospaced, bold, italic).
    let mut families: BTreeMap<(String, String), (bool, bool, bool)> = BTreeMap::new();
    for descriptor in descriptors.iter() {
        let traits = unsafe { descriptor.attribute(kCTFontTraitsAttribute) }
            .and_then(|traits| traits.downcast::<CFDictionary>().ok());
        let symbolic = traits
            .and_then(|traits| {
                let traits = unsafe {
                    CFRetained::cast_unchecked::<CFDictionary<CFString, CFNumber>>(traits)
                };
                traits.get(unsafe { kCTFontSymbolicTrait })?.as_i64()
            })
            .map_or(0, |bits| bits as u32);
        let Some(name) = unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }
            .and_then(|name| name.downcast::<CFString>().ok())
            .map(|name| name.to_string())
        else {
            continue;
        };
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let has = |trait_: CTFontSymbolicTraits| symbolic & trait_.0 != 0;
        let entry = families
            .entry((name.to_lowercase(), name))
            .or_insert((false, false, false));
        entry.0 |= has(CTFontSymbolicTraits::MonoSpaceTrait);
        entry.1 |= has(CTFontSymbolicTraits::BoldTrait);
        entry.2 |= has(CTFontSymbolicTraits::ItalicTrait);
    }

    let mut list: Vec<Family> = families
        .into_iter()
        .filter(|(_, (mono, _, _))| *mono)
        .map(|((_, name), (_, bold, italic))| Family { name, bold, italic })
        .collect();
    list.dedup_by(|a, b| a.name == b.name);
    list
}

#[cfg(not(target_os = "macos"))]
pub fn monospaced_families() -> Vec<Family> {
    Vec::new()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn lists_monospaced_families_only() {
        let families = monospaced_families();
        let names: Vec<&str> = families.iter().map(|family| family.name.as_str()).collect();
        assert!(names.contains(&"Menlo"), "{names:?}");
        assert!(!names.contains(&"Helvetica"), "{names:?}");
        assert!(!names.iter().any(|name| name.starts_with('.')));

        let mut sorted = names.clone();
        sorted.sort_by_key(|name| name.to_lowercase());
        sorted.dedup();
        assert_eq!(names, sorted);
    }

    #[test]
    fn tells_which_real_faces_a_family_has() {
        let families = monospaced_families();
        let menlo = families.iter().find(|family| family.name == "Menlo");
        assert_eq!(
            menlo.map(|family| (family.bold, family.italic)),
            Some((true, true)),
            "Menlo has Bold and Italic faces"
        );
        // Andale Mono, shipped with macOS, has a regular face only.
        if let Some(andale) = families.iter().find(|family| family.name == "Andale Mono") {
            assert!(!andale.bold, "{andale:?}");
        }
    }
}
