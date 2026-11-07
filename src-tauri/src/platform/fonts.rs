//! Installed fonts (SI-06).
//!
//! Glyphs the chosen font lacks (emoji, CJK, symbols, Powerline and Nerd Font icons) are drawn
//! by the webview, which falls back through the system's font cascade on its own.

/// The families of all installed monospaced fonts, sorted and without duplicates. Hidden system
/// families (names starting with `.`) are left out.
#[cfg(target_os = "macos")]
pub fn monospaced_families() -> Vec<String> {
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

    let mut families: Vec<String> = descriptors
        .iter()
        .filter(|descriptor| {
            let traits = unsafe { descriptor.attribute(kCTFontTraitsAttribute) }
                .and_then(|traits| traits.downcast::<CFDictionary>().ok());
            let symbolic = traits.and_then(|traits| {
                let traits = unsafe {
                    CFRetained::cast_unchecked::<CFDictionary<CFString, CFNumber>>(traits)
                };
                traits.get(unsafe { kCTFontSymbolicTrait })?.as_i64()
            });
            symbolic.is_some_and(|bits| bits as u32 & CTFontSymbolicTraits::MonoSpaceTrait.0 != 0)
        })
        .filter_map(|descriptor| {
            unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }?
                .downcast::<CFString>()
                .ok()
                .map(|name| name.to_string())
        })
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .collect();
    families.sort_by_cached_key(|name| name.to_lowercase());
    families.dedup();
    families
}

#[cfg(not(target_os = "macos"))]
pub fn monospaced_families() -> Vec<String> {
    Vec::new()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn lists_monospaced_families_only() {
        let families = monospaced_families();
        assert!(families.iter().any(|name| name == "Menlo"), "{families:?}");
        assert!(
            !families.iter().any(|name| name == "Helvetica"),
            "{families:?}"
        );
        assert!(!families.iter().any(|name| name.starts_with('.')));

        let mut sorted = families.clone();
        sorted.sort_by_key(|name| name.to_lowercase());
        sorted.dedup();
        assert_eq!(families, sorted);
    }
}
