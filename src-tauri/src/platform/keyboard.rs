//! The keyboard layout (TERM-12): what each printable key types, unshifted and shifted.
//!
//! When an Option key acts as Meta, the program should get ESC plus the character the key types
//! on the user's own layout, so ⌥ with the key that types "b" sends ESC b on Dvorak and AZERTY
//! too. Web key events only report the character Option produces, so the platform supplies the
//! layout. Keys are named by their DOM `code`.

use std::collections::BTreeMap;

/// DOM `code` → `[unshifted, shifted]` characters.
pub type LayoutMap = BTreeMap<&'static str, [String; 2]>;

/// Reads the current layout and calls `on_change` with each later change, for the rest of the
/// app's life. Must be called on the main thread; elsewhere, and on other platforms, it returns
/// an empty map and the frontend falls back to US positions.
#[cfg(target_os = "macos")]
pub fn watch(on_change: impl Fn(LayoutMap) + 'static) -> LayoutMap {
    match objc2::MainThreadMarker::new() {
        Some(mtm) => imp::watch(mtm, on_change),
        None => LayoutMap::new(),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn watch(_on_change: impl Fn(LayoutMap) + 'static) -> LayoutMap {
    LayoutMap::new()
}

/// DOM key codes and the macOS virtual key codes of the same physical keys (ANSI positions;
/// ISO keyboards add `IntlBackslash`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[rustfmt::skip]
const KEYS: &[(&str, u16)] = &[
    ("KeyA", 0x00), ("KeyS", 0x01), ("KeyD", 0x02), ("KeyF", 0x03), ("KeyH", 0x04),
    ("KeyG", 0x05), ("KeyZ", 0x06), ("KeyX", 0x07), ("KeyC", 0x08), ("KeyV", 0x09),
    ("IntlBackslash", 0x0a), ("KeyB", 0x0b), ("KeyQ", 0x0c), ("KeyW", 0x0d), ("KeyE", 0x0e),
    ("KeyR", 0x0f), ("KeyY", 0x10), ("KeyT", 0x11), ("Digit1", 0x12), ("Digit2", 0x13),
    ("Digit3", 0x14), ("Digit4", 0x15), ("Digit6", 0x16), ("Digit5", 0x17), ("Equal", 0x18),
    ("Digit9", 0x19), ("Digit7", 0x1a), ("Minus", 0x1b), ("Digit8", 0x1c), ("Digit0", 0x1d),
    ("BracketRight", 0x1e), ("KeyO", 0x1f), ("KeyU", 0x20), ("BracketLeft", 0x21),
    ("KeyI", 0x22), ("KeyP", 0x23), ("KeyL", 0x25), ("KeyJ", 0x26), ("Quote", 0x27),
    ("KeyK", 0x28), ("Semicolon", 0x29), ("Backslash", 0x2a), ("Comma", 0x2b),
    ("Slash", 0x2c), ("KeyN", 0x2d), ("KeyM", 0x2e), ("Period", 0x2f), ("Backquote", 0x32),
];

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_foundation::{
        ns_string, NSDistributedNotificationCenter, NSNotification, NSOperationQueue,
    };

    use super::{LayoutMap, KEYS};

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;
        fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const c_void,
            virtual_key_code: u16,
            key_action: u16,
            modifier_key_state: u32,
            keyboard_type: u32,
            key_translate_options: u32,
            dead_key_state: *mut u32,
            max_string_length: usize,
            actual_string_length: *mut usize,
            unicode_string: *mut u16,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(cf: *const c_void);
    }

    const KEY_ACTION_DOWN: u16 = 0;
    /// `shiftKey >> 8`, as `UCKeyTranslate` wants modifiers.
    const SHIFT: u32 = 0x0200 >> 8;
    /// Report a dead key's own character instead of waiting for the next key.
    const NO_DEAD_KEYS: u32 = 1;

    /// Text input source APIs are main-thread only, hence the marker.
    pub fn read(_mtm: MainThreadMarker) -> LayoutMap {
        let mut map = LayoutMap::new();
        // SAFETY: the input source is a +1 reference released below; the layout data belongs to
        // it and is only read while it is alive. Buffers are sized as passed.
        unsafe {
            let source = TISCopyCurrentKeyboardLayoutInputSource();
            if source.is_null() {
                return map;
            }
            let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
            if !data.is_null() {
                let layout = CFDataGetBytePtr(data).cast::<c_void>();
                let keyboard_type = u32::from(LMGetKbdType());
                let translate = |key: u16, modifiers: u32| {
                    let mut dead_keys = 0u32;
                    let mut buffer = [0u16; 4];
                    let mut length = 0usize;
                    let status = UCKeyTranslate(
                        layout,
                        key,
                        KEY_ACTION_DOWN,
                        modifiers,
                        keyboard_type,
                        NO_DEAD_KEYS,
                        &mut dead_keys,
                        buffer.len(),
                        &mut length,
                        buffer.as_mut_ptr(),
                    );
                    (status == 0)
                        .then(|| String::from_utf16_lossy(&buffer[..length.min(buffer.len())]))
                        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
                };
                for &(code, key) in KEYS {
                    if let (Some(plain), Some(shifted)) = (translate(key, 0), translate(key, SHIFT))
                    {
                        map.insert(code, [plain, shifted]);
                    }
                }
            }
            CFRelease(source);
        }
        map
    }

    pub fn watch(mtm: MainThreadMarker, on_change: impl Fn(LayoutMap) + 'static) -> LayoutMap {
        let current = read(mtm);
        let last = RefCell::new(current.clone());
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            let now = read(mtm);
            if *last.borrow() != now {
                *last.borrow_mut() = now.clone();
                on_change(now);
            }
        });
        // SAFETY: the observer runs on the main queue, the thread this block was made on, so its
        // non-`Send` captures stay on one thread.
        unsafe {
            let observer = NSDistributedNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(ns_string!(
                        "com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged"
                    )),
                    None,
                    Some(&NSOperationQueue::mainQueue()),
                    &block,
                );
            // The observer stays registered until the app quits.
            std::mem::forget(observer);
        }
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_code_is_listed_once() {
        let mut codes: Vec<&str> = KEYS.iter().map(|(code, _)| *code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), KEYS.len());
        // Letters, digits and the punctuation keys of a US keyboard, plus the ISO key.
        assert_eq!(KEYS.len(), 26 + 10 + 11 + 1);
    }
}
