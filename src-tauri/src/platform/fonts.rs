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

/// The families of all installed monospaced fonts, sorted by name, as Pango lists them. Read on
/// GTK's main loop, waiting for it from another thread.
#[cfg(target_os = "linux")]
pub fn monospaced_families() -> Vec<Family> {
    use std::time::Duration;

    let context = glib::MainContext::default();
    if context.is_owner() {
        return pango_families();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    context.invoke(move || {
        let _ = tx.send(pango_families());
    });
    // Fontconfig may scan the fonts first, the first time.
    rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default()
}

/// The monospaced families GDK's Pango context knows. On GTK's main thread only.
#[cfg(target_os = "linux")]
fn pango_families() -> Vec<Family> {
    use pango::prelude::*;
    use pango::{Style, Weight};

    if !gtk::is_initialized_main_thread() {
        return Vec::new();
    }
    let Some(context) = gdk::pango_context_get() else {
        return Vec::new();
    };
    let faces = context
        .list_families()
        .into_iter()
        .filter(|family| family.is_monospace())
        .flat_map(|family| {
            let name = family.name().to_string();
            family.list_faces().into_iter().map(move |face| {
                let real = !face.is_synthesized();
                let description = face.describe();
                let bold = real && description.weight() >= Weight::Bold;
                let italic = real && matches!(description.style(), Style::Italic | Style::Oblique);
                (name.clone(), true, bold, italic)
            })
        });
    gather(faces)
}

/// The families of all installed monospaced fonts, sorted by name, as DirectWrite lists them.
#[cfg(target_os = "windows")]
pub fn monospaced_families() -> Vec<Family> {
    use windows::core::{w, Interface, BOOL};
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteFont1, IDWriteFontCollection,
        IDWriteLocalizedStrings, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_SIMULATIONS_NONE,
        DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_OBLIQUE, DWRITE_FONT_WEIGHT_BOLD,
    };

    /// The family's English name, else its first.
    fn name(names: &IDWriteLocalizedStrings) -> Option<String> {
        let (mut index, mut exists) = (0, BOOL(0));
        // SAFETY: the index and flag outlive the call, and the buffer holds the name and its NUL.
        unsafe {
            names
                .FindLocaleName(w!("en-us"), &mut index, &mut exists)
                .ok()?;
            if !exists.as_bool() {
                index = 0;
            }
            let mut buf = vec![0u16; names.GetStringLength(index).ok()? as usize + 1];
            names.GetString(index, &mut buf).ok()?;
            let end = buf.iter().position(|&unit| unit == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        }
    }

    // SAFETY: the shared factory and the objects it gives are thread-safe, and each output
    // pointer outlives the call that fills it.
    let collection = unsafe {
        let factory: IDWriteFactory = match DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) {
            Ok(factory) => factory,
            Err(_) => return Vec::new(),
        };
        let mut collection: Option<IDWriteFontCollection> = None;
        if factory
            .GetSystemFontCollection(&mut collection, false)
            .is_err()
        {
            return Vec::new();
        }
        let Some(collection) = collection else {
            return Vec::new();
        };
        collection
    };
    let mut faces = Vec::new();
    // SAFETY: as above.
    unsafe {
        for i in 0..collection.GetFontFamilyCount() {
            let Ok(family) = collection.GetFontFamily(i) else {
                continue;
            };
            let Some(name) = family.GetFamilyNames().ok().as_ref().and_then(name) else {
                continue;
            };
            for j in 0..family.GetFontCount() {
                let Ok(font) = family.GetFont(j) else {
                    continue;
                };
                let mono = font
                    .cast::<IDWriteFont1>()
                    .is_ok_and(|font| font.IsMonospacedFont().as_bool());
                let real = font.GetSimulations() == DWRITE_FONT_SIMULATIONS_NONE;
                let bold = real && font.GetWeight().0 >= DWRITE_FONT_WEIGHT_BOLD.0;
                let style = font.GetStyle();
                let italic = real
                    && (style == DWRITE_FONT_STYLE_ITALIC || style == DWRITE_FONT_STYLE_OBLIQUE);
                faces.push((name.clone(), mono, bold, italic));
            }
        }
    }
    gather(faces)
}

/// The monospaced families among `faces`, each a face's family name and whether it is
/// monospaced, bold and italic: sorted by name, once each, hidden ones left out.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn gather(faces: impl IntoIterator<Item = (String, bool, bool, bool)>) -> Vec<Family> {
    use std::collections::BTreeMap;

    let mut families: BTreeMap<(String, String), (bool, bool, bool)> = BTreeMap::new();
    for (name, mono, bold, italic) in faces {
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let entry = families
            .entry((name.to_lowercase(), name))
            .or_insert((false, false, false));
        entry.0 |= mono;
        entry.1 |= bold;
        entry.2 |= italic;
    }
    let mut list: Vec<Family> = families
        .into_iter()
        .filter(|(_, (mono, _, _))| *mono)
        .map(|((_, name), (_, bold, italic))| Family { name, bold, italic })
        .collect();
    list.dedup_by(|a, b| a.name == b.name);
    list
}

#[cfg(test)]
mod gather_tests {
    use super::*;

    #[test]
    fn faces_gather_into_sorted_monospaced_families() {
        let face = |name: &str, mono, bold, italic| (name.to_owned(), mono, bold, italic);
        let families = gather([
            face("Source Code Pro", true, false, false),
            face("Arial", false, true, true),
            face("cascadia mono", true, false, true),
            face("Source Code Pro", true, true, false),
            face(".Hidden Mono", true, true, true),
            face("", true, false, false),
        ]);
        let family = |name: &str, bold, italic| Family {
            name: name.to_owned(),
            bold,
            italic,
        };
        assert_eq!(
            families,
            [
                family("cascadia mono", false, true),
                family("Source Code Pro", true, false),
            ]
        );
    }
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
